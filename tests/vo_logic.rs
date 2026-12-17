//! Regressão da lógica do Controle de VOs dentro do TMS (`tms_tool::vo::*`).
//!
//! Fixa o comportamento do app original (VOControl) que o porte não pode mudar: classificação
//! das etapas, estados de SLA, regras do histórico (só entram VOs que passaram pelo usuário),
//! números da aba Análises, leitura do export, padrões e caminhos das configurações.
//!
//! Tudo aqui usa dados sintéticos e uma pasta temporária no lugar de `%APPDATA%` e
//! `%LOCALAPPDATA%` (nunca as pastas reais). Os dois testes do fim comparam com dados reais
//! SE eles existirem (pastas fora do git); sem eles, só avisam e passam:
//!
//! - `VOCONTROL_TEST_FIXTURES` (padrão `tests/fixtures/vo`): `config.json` e `historico.json`
//!   (cópias das de `%APPDATA%\VOControl`) e `exports\*.xlsx` (exports do ISDP);
//! - `VOCONTROL_TEST_GOLDEN` (padrão `tests/golden/vo`): `historico.txt` e `exports.txt`, o
//!   resumo gerado por estes mesmos testes compilados contra o código original;
//! - `VOCONTROL_TEST_WRITE_GOLDEN=1` grava o golden em vez de comparar.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use tms_tool::vo::backup::config as bcfg;
use tms_tool::vo::config::{self as vcfg, BrowserKind};
use tms_tool::vo::insight::{self, FLOW, LEVELS, OPEN_STEPS, Outcome, Passage, Period, Stage};
use tms_tool::vo::store::{self, Me, Op, SlaState, Source, Store, Vo};
use tms_tool::vo::xlsx;

const H: i64 = 3600;
const DAY: i64 = 86_400;
/// Base fixa dos dados sintéticos: 2026-05-28 (quinta) 05:46:40 UTC.
const B: i64 = 1_780_000_000;
/// Usuário sintético (nome + matrícula, como o ISDP escreve).
const ME: &str = "Fulano de Tal 12345678";
const ANDRE: &str = "Andre Luis Simioni 00819335";
const MARCOS: &str = "Marcos Paulo da Silva 00746974";
const XY: &str = "X Y 1";

// ───────────────────────── apoio ─────────────────────────

struct Iso {
    roaming: PathBuf,
    local: PathBuf,
}

/// `APPDATA` e `LOCALAPPDATA` numa pasta temporária, uma vez por processo de teste.
/// Todo teste que pode tocar em caminho chama isto antes.
fn iso() -> &'static Iso {
    static ISO: OnceLock<Iso> = OnceLock::new();
    ISO.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("tms_vo_logic_{}", std::process::id()));
        let roaming = root.join("roaming");
        let local = root.join("local");
        std::fs::create_dir_all(&roaming).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        // SAFETY: feito uma vez, dentro do OnceLock, antes de qualquer leitura dessas variáveis
        // (os testes que usam caminhos esperam aqui).
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var("APPDATA", &roaming);
            std::env::set_var("LOCALAPPDATA", &local);
        }
        Iso { roaming, local }
    })
}

/// Serializa os testes que gravam/leem os arquivos de configuração e histórico.
fn files() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn me() -> Me {
    Me::new(ME)
}

fn row(pairs: &[(&str, &str)]) -> xlsx::Row {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn vo(no: &str, level: &str, status: &str) -> Vo {
    Vo { no: no.into(), level: level.into(), status: status.into(), ..Default::default() }
}

fn op(at: i64, name: &str, who: &str, result: &str) -> Op {
    Op { at, op: name.into(), operator: who.into(), result: result.into(), comment: String::new() }
}

/// "Operation Log" do ISDP: (operação, quem, "AAAA-MM-DD hh:mm:ss", resultado, comentário).
fn oplog(entries: &[(&str, &str, &str, &str, &str)]) -> String {
    entries
        .iter()
        .map(|(o, who, t, r, c)| {
            format!("Operation:{o},Operator:{who},Operation Time:{t},Operation Result:{r},Approve Comment:{c},Operation Detail:;")
        })
        .collect::<Vec<_>>()
        .join("#")
}

/// Dias desde 1970-01-01 (algoritmo de Howard Hinnant), para conferir horários sem o fuso local.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "2026-12-10 21:10:39" lido como se fosse UTC.
fn naive(s: &str) -> i64 {
    let (date, time) = s.split_once(' ').unwrap();
    let d: Vec<i64> = date.split('-').map(|x| x.parse().unwrap()).collect();
    let t: Vec<i64> = time.split(':').map(|x| x.parse().unwrap()).collect();
    days_from_civil(d[0], d[1], d[2]) * DAY + t[0] * H + t[1] * 60 + t[2]
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn sla_cfg() -> insight::Sla {
    insight::Sla { me_h: 24, stage_h: 48, total_d: 20 }
}

// ───────────────────────── configuração do Controle de VOs ─────────────────────────

#[test]
fn config_vo_padroes() {
    let c = vcfg::Config::default();
    assert_eq!(c.portal_url, vcfg::PORTAL_URL);
    assert!(vcfg::PORTAL_URL.contains("projectNumber=56A0NSV") && vcfg::PORTAL_URL.contains("VOChangeMgmt"));
    assert_eq!(c.browser, BrowserKind::Chrome);
    assert!(!c.visible_browser);
    assert!(c.autostart);
    assert!(!c.paused);
    assert_eq!(c.interval_min, 60);
    assert_eq!((c.sla_me_h, c.sla_stage_h, c.sla_total_d), (24, 48, 20));
    assert!(c.delete_exports);
    assert!(c.notify);
    assert!(c.me_name.is_empty() && c.me_w3.is_empty());

    assert_eq!(vcfg::INTERVALS.to_vec(), vec![15, 30, 60, 120, 240]);
    assert_eq!(vcfg::SLA_ME_HOURS.to_vec(), vec![4, 8, 12, 24, 48, 72]);
    assert_eq!(vcfg::SLA_STAGE_HOURS.to_vec(), vec![24, 48, 72, 96, 120, 168]);
    assert_eq!(vcfg::SLA_TOTAL_DAYS.to_vec(), vec![10, 15, 20, 25, 30, 45]);
}

#[test]
fn config_vo_json_parcial_e_formato_gravado() {
    // Campo ausente fica com o padrão (arquivos de versões antigas continuam valendo).
    let c: vcfg::Config = serde_json::from_str(r#"{"interval_min": 15, "browser": "Edge", "me_name": "Fulano 1"}"#).unwrap();
    assert_eq!(c.interval_min, 15);
    assert_eq!(c.browser, BrowserKind::Edge);
    assert_eq!(c.me_name, "Fulano 1");
    assert_eq!(c.sla_total_d, 20);
    assert!(c.autostart && c.notify && c.delete_exports);
    assert_eq!(c.portal_url, vcfg::PORTAL_URL);

    // O formato que o app grava hoje (chaves e valores do config.json do usuário).
    let real = r#"{
      "portal_url": "https://isdp-br.huawei.com/x",
      "browser": "Edge", "visible_browser": false, "autostart": true, "paused": false,
      "interval_min": 15, "sla_me_h": 24, "sla_stage_h": 48, "sla_total_d": 20,
      "delete_exports": true, "notify": true, "me_name": "Fulano de Tal 12345678", "me_w3": "f00000001"
    }"#;
    let c: vcfg::Config = serde_json::from_str(real).unwrap();
    assert_eq!(c.portal(), "https://isdp-br.huawei.com/x");
    assert_eq!(c.me_w3, "f00000001");
    // Ida e volta sem perder nada.
    let back: vcfg::Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&c).unwrap());
    let keys: Vec<String> = serde_json::to_value(&c).unwrap().as_object().unwrap().keys().cloned().collect();
    for k in [
        "portal_url", "browser", "visible_browser", "autostart", "paused", "interval_min", "sla_me_h", "sla_stage_h",
        "sla_total_d", "delete_exports", "notify", "me_name", "me_w3",
    ] {
        assert!(keys.iter().any(|x| x == k), "config.json perdeu a chave {k}");
    }
}

#[test]
fn config_vo_portal_vazio_usa_o_padrao() {
    let mut c = vcfg::Config { portal_url: "   ".into(), ..Default::default() };
    assert_eq!(c.portal(), vcfg::PORTAL_URL);
    c.portal_url = "  https://exemplo/x  ".into();
    assert_eq!(c.portal(), "https://exemplo/x");
}

#[test]
fn config_vo_rotulos() {
    assert_eq!(vcfg::interval_label(15), "15 min");
    assert_eq!(vcfg::interval_label(60), "1 h");
    assert_eq!(vcfg::interval_label(90), "90 min");
    assert_eq!(vcfg::interval_label(240), "4 h");
    assert_eq!(vcfg::hours_label(24), "24 h");
    assert_eq!(vcfg::hours_label(36), "36 h");
    assert_eq!(vcfg::hours_label(48), "2 dias");
    assert_eq!(vcfg::hours_label(72), "3 dias");
    assert_eq!(vcfg::hours_label(168), "7 dias");
}

#[test]
fn config_vo_caminhos() {
    let i = iso();
    let roam = i.roaming.join("VOControl");
    let local = i.local.join("VOControl");
    assert_eq!(vcfg::config_dir(), roam);
    assert!(roam.is_dir(), "config_dir cria a pasta");
    assert_eq!(vcfg::config_path(), roam.join("config.json"));
    assert_eq!(vcfg::history_path(), roam.join("historico.json"));
    assert_eq!(vcfg::data_dir(), local);
    assert_eq!(vcfg::downloads_dir(), local.join("downloads"));
    assert!(local.join("downloads").is_dir());
    assert_eq!(vcfg::diag_dir(), local.join("diagnostico"));
    assert_eq!(vcfg::browser_profile_dir(BrowserKind::Edge), local.join("browser-profile-edge"));
    assert_eq!(vcfg::browser_profile_dir(BrowserKind::Chrome), local.join("browser-profile-chrome"));
    // A sessão do ISDP (DPAPI) fica ao lado do perfil.
    assert_eq!(vcfg::session_path(BrowserKind::Edge), local.join("browser-profile-edge.session"));
    assert_eq!(vcfg::session_path(BrowserKind::Chrome), local.join("browser-profile-chrome.session"));
}

#[test]
fn config_vo_carrega_e_grava() {
    iso();
    let _g = files();
    let p = vcfg::config_path();
    let _ = std::fs::remove_file(&p);
    // Sem arquivo: padrão.
    assert_eq!(vcfg::Config::load().interval_min, 60);
    let c = vcfg::Config { interval_min: 15, browser: BrowserKind::Edge, me_name: ME.into(), ..Default::default() };
    c.save();
    assert!(p.is_file());
    assert!(!p.with_extension("tmp").exists(), "gravação atômica deixou o .tmp");
    let back = vcfg::Config::load();
    assert_eq!((back.interval_min, back.browser, back.me_name.as_str()), (15, BrowserKind::Edge, ME));
    // Arquivo estragado: padrão, sem pânico.
    std::fs::write(&p, b"{ isto nao e json").unwrap();
    assert_eq!(vcfg::Config::load().interval_min, 60);
    let _ = std::fs::remove_file(&p);

    // write_atomic: grava por um .tmp e renomeia.
    let f = vcfg::config_dir().join("atomico.json");
    assert!(vcfg::write_atomic(&f, b"123"));
    assert_eq!(std::fs::read(&f).unwrap(), b"123");
    assert!(!f.with_extension("tmp").exists());
    let _ = std::fs::remove_file(&f);
}

#[test]
fn historico_carrega_e_grava_com_copia_de_seguranca() {
    iso();
    let _g = files();
    let p = vcfg::history_path();
    let bak = p.with_extension("bak.json");
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(&bak);
    assert!(Store::try_load().is_none());
    assert!(Store::load().vos.is_empty());

    let mut st = Store::default();
    st.vos.insert("1".into(), Vo { no: "1".into(), was_with_me: true, ..Default::default() });
    st.last_check = B;
    assert!(st.save());
    assert!(p.is_file());
    assert!(!bak.exists(), "primeira gravação não tem o que copiar");
    st.vos.insert("2".into(), Vo { no: "2".into(), with_me: true, ..Default::default() });
    assert!(st.save());
    assert!(bak.is_file(), "a gravação guarda a versão anterior em historico.bak.json");
    let back = Store::try_load().unwrap();
    assert_eq!(back.vos.len(), 2);
    assert_eq!(back.last_check, B);
    let old: Store = serde_json::from_slice(&std::fs::read(&bak).unwrap()).unwrap();
    assert_eq!(old.vos.len(), 1);

    std::fs::write(&p, b"{ \"vos\": corrompido").unwrap();
    assert!(Store::try_load().is_none());
    assert!(Store::load().vos.is_empty());
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(&bak);
}

#[test]
fn historico_json_antigo_completa_com_padroes() {
    // Campos novos ausentes (ex.: excluded, stale_exports) não podem quebrar a leitura.
    let st: Store = serde_json::from_str(r#"{"vos": {"9": {"no": "9", "status": "COMPLETED"}}, "last_check": 5}"#).unwrap();
    assert_eq!(st.vos["9"].status, "COMPLETED");
    assert!(st.excluded.is_empty() && st.stale_exports.is_empty());
    assert_eq!(st.op_offset, None);
    assert!(!st.backfilled);
    let v = &st.vos["9"];
    assert!(v.ops.is_empty() && v.changes.is_empty() && !v.with_me && !v.late_alerted);
}

// ───────────────────────── configuração do backup ─────────────────────────

#[test]
fn backup_config_padroes() {
    let c = bcfg::Config::default();
    assert_eq!(c.default_url, bcfg::DEFAULT_URL);
    assert!(bcfg::DEFAULT_URL.starts_with("https://onebox.huawei.com/"));
    assert_eq!(c.browser, bcfg::BrowserKind::Edge);
    assert!(!c.visible_browser);
    assert!(c.autostart);
    assert!(c.skip_unchanged);
    assert!(!c.paused);
    assert_eq!(c.upload_timeout_s, 600);
    assert!(c.upload_selector.is_empty());
    assert!(c.files.is_empty());
    assert_eq!(bcfg::INTERVALS.to_vec(), vec![5, 10, 15, 30, 60, 120, 240]);
    assert_eq!(bcfg::BUILTIN_SELECTORS[0], "#fileUpload");
    assert!(bcfg::BUILTIN_SELECTORS.contains(&"text:Upload") && bcfg::BUILTIN_SELECTORS.contains(&"text:Carregar"));
}

#[test]
fn backup_config_formato_do_backup_robot() {
    // O formato do config.json do Backup Robot antigo (o merge continua lendo o mesmo arquivo).
    let real = r#"{
      "default_url": "https://onebox.huawei.com/#teamspaceFile/1/7/24200770",
      "browser": "Edge", "visible_browser": false, "autostart": true, "skip_unchanged": true,
      "paused": false, "upload_timeout_s": 600, "upload_selector": "",
      "files": [{"id": 1, "path": "C:\\Planilhas\\Resumo.xlsm", "interval_min": 60, "url": null, "enabled": true}]
    }"#;
    let c: bcfg::Config = serde_json::from_str(real).unwrap();
    assert_eq!(c.files.len(), 1);
    assert_eq!(c.files[0].interval_min, 60);
    assert_eq!(c.files[0].url, None);
    assert_eq!(c.url_for(&c.files[0]), "https://onebox.huawei.com/#teamspaceFile/1/7/24200770");

    // Campos opcionais ausentes: timeout 600, sem seletor; arquivo sem url/enabled = padrão e ativo.
    let old = r#"{"default_url": " https://onebox/x ", "browser": "Chrome", "visible_browser": true, "autostart": false,
        "skip_unchanged": false, "paused": true,
        "files": [{"id": 4, "path": "C:\\a.xlsx", "interval_min": 15}, {"id": 9, "path": "C:\\b.xlsx", "interval_min": 5, "url": " https://onebox/y ", "enabled": false}]}"#;
    let c: bcfg::Config = serde_json::from_str(old).unwrap();
    assert_eq!(c.upload_timeout_s, 600);
    assert!(c.upload_selector.is_empty());
    assert!(c.files[0].enabled && c.files[0].url.is_none());
    assert!(!c.files[1].enabled);
    assert_eq!(c.url_for(&c.files[0]), "https://onebox/x");
    assert_eq!(c.url_for(&c.files[1]), "https://onebox/y");
    assert_eq!(c.next_id(), 10);
    assert_eq!(bcfg::Config::default().next_id(), 1);
}

#[test]
fn backup_seletores_do_upload() {
    let mut c = bcfg::Config::default();
    assert_eq!(c.upload_candidates(), strings(bcfg::BUILTIN_SELECTORS));
    c.upload_selector = "  #meuBotao  ".into();
    let v = c.upload_candidates();
    assert_eq!(v[0], "#meuBotao");
    assert_eq!(v.len(), bcfg::BUILTIN_SELECTORS.len() + 1);
    // Repetido de um embutido: vai para a frente, sem duplicar.
    c.upload_selector = "text:Upload".into();
    let v = c.upload_candidates();
    assert_eq!(v[0], "text:Upload");
    assert_eq!(v.len(), bcfg::BUILTIN_SELECTORS.len());
    assert_eq!(v.iter().filter(|s| *s == "text:Upload").count(), 1);
}

#[test]
fn backup_caminhos_e_rotulos() {
    let i = iso();
    let roam = i.roaming.join("BackupRobot");
    let local = i.local.join("BackupRobot");
    assert_eq!(bcfg::config_dir(), roam);
    assert_eq!(bcfg::config_path(), roam.join("config.json"));
    assert_eq!(bcfg::data_dir(), local);
    assert_eq!(bcfg::staging_dir(), local.join("staging"));
    assert_eq!(bcfg::staging_for(7), local.join("staging").join("7"));
    assert!(local.join("staging").join("7").is_dir());
    assert_eq!(bcfg::browser_profile_dir(), local.join("browser-profile"));
    assert_eq!(bcfg::file_name(Path::new(r"C:\Pasta\Resumo VOs.xlsm")), "Resumo VOs.xlsm");
    assert_eq!(bcfg::interval_label(5), "5 min");
    assert_eq!(bcfg::interval_label(120), "2 h");
}

#[test]
fn backup_config_carrega_e_grava() {
    iso();
    let _g = files();
    let p = bcfg::config_path();
    let _ = std::fs::remove_file(&p);
    assert_eq!(bcfg::Config::load().upload_timeout_s, 600);
    let mut c = bcfg::Config::default();
    c.files.push(bcfg::FileEntry { id: 3, path: PathBuf::from(r"C:\x\y.xlsx"), interval_min: 30, url: None, enabled: true });
    c.paused = true;
    c.save();
    assert!(p.is_file());
    assert!(!p.with_extension("json.tmp").exists());
    let back = bcfg::Config::load();
    assert!(back.paused);
    assert_eq!(back.files.len(), 1);
    assert_eq!(back.files[0].path, PathBuf::from(r"C:\x\y.xlsx"));
    std::fs::write(&p, b"nada").unwrap();
    assert!(bcfg::Config::load().files.is_empty());
    let _ = std::fs::remove_file(&p);
}

// ───────────────────────── pessoas, log e rótulos ─────────────────────────

#[test]
fn usuario_por_nome_ou_matricula() {
    let me = Me::new("  Fulano de Tal 12345678 ");
    assert_eq!(me.name, ME);
    assert_eq!(me.number(), "12345678");
    assert!(me.is("fulano de tal 12345678"));
    assert!(me.is("Outro Nome Qualquer 12345678"), "mesma matrícula");
    assert!(!me.is("Fulano de Tal 87654321"));
    assert!(!me.is("   "));
    assert!(!Me::new("").is(ME));
    assert!(me.in_list("Ana Souza 1; Fulano de Tal 12345678"));
    assert!(me.in_list("Ana Souza 1,Fulano de Tal 12345678"));
    assert!(!me.in_list("Ana Souza 1, Rui Lima 2"));
    assert!(!me.in_list(""));
    let sem = Me::new("Sem Matricula");
    assert_eq!(sem.number(), "");
    assert!(sem.is("sem matricula"));
    assert!(!sem.is("Outra Pessoa"));
}

#[test]
fn log_de_operacoes_com_virgulas_no_comentario() {
    let log = "Operation:Level-2Approval,Operator:Andre Luis Simioni 00819335,Operation Time:2026-12-11 04:02:32,Operation Result:agree,Approve Comment:ok,Operation Detail:;#Operation:Level-1Approval,Operator:Fulano de Tal 12345678,Operation Time:2026-12-11 00:54:08,Operation Result:Agreed,Approve Comment:Cabos curtos, revisita, necessaria.,Operation Detail:;#Operation:Submit,Operator:CarlosEduardo,Operation Time:2026-12-10 21:10:39,Operation Result:submit,Approve Comment:ok,Operation Detail:;";
    let ops = store::parse_ops(log);
    assert_eq!(ops.len(), 3);
    // Em ordem de tempo, com o horário de parede (ainda sem fuso).
    assert_eq!(ops[0].1.op, "Submit");
    assert_eq!(ops[0].0, naive("2026-12-10 21:10:39"));
    assert_eq!(ops[1].1.operator, ME);
    assert_eq!(ops[1].1.comment, "Cabos curtos, revisita, necessaria.");
    assert_eq!(ops[1].1.result, "Agreed");
    assert_eq!(ops[2].1.result, "agree");
    assert_eq!(ops[2].0, naive("2026-12-11 04:02:32"));
    assert!(ops.iter().all(|(_, o)| o.at == 0), "parse_ops não converte para UTC");

    // Pedaços sem "Operation:" ou com data inválida ficam de fora.
    let log = "lixo;#Operation:Submit,Operator:A,Operation Time:data ruim,Operation Result:submit;#Operation:Submit,Operator:B,Operation Time:2026-01-02,Operation Result:submit,Approve Comment:,Operation Detail:;";
    let ops = store::parse_ops(log);
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].1.operator, "B");
    assert_eq!(ops[0].0, naive("2026-01-02 00:00:00"));
    assert!(store::parse_ops("").is_empty());
}

#[test]
fn pessoas_e_rotulos() {
    assert_eq!(store::split_people(" A 1 ; B 2,, C 3 "), strings(&["A 1", "B 2", "C 3"]));
    assert!(store::split_people("").is_empty());
    assert_eq!(store::person_name("Marcos Paulo da Silva 00746974"), "Marcos Paulo da Silva");
    assert_eq!(store::person_name("CarlosEduardo"), "CarlosEduardo");
    assert_eq!(store::person_name("Ana Souza"), "Ana Souza");
    assert_eq!(insight::short_person("Andre Luis Simioni 00819335"), "Andre Simioni");
    assert_eq!(insight::short_person("Ana Souza 1"), "Ana Souza");
    assert_eq!(insight::short_person("Fulano"), "Fulano");
    assert_eq!(insight::short_person(""), "");

    assert_eq!(store::status_label(""), "Sem status");
    assert_eq!(store::status_label("WAITING_VO_APPROVE"), "Em aprovação");
    assert_eq!(store::status_label("completed"), "Concluída");
    assert_eq!(store::status_label("CANCELLED"), "Cancelada");
    assert_eq!(store::status_label("CANCELED"), "Cancelada");
    assert_eq!(store::status_label("PR_AUTO_ISSUE_FAILED"), "Falha ao emitir PR");
    assert_eq!(store::status_label("WAITING_PR_APPROVE"), "Waiting Pr Approve");
    assert_eq!(store::level_label("Change Request Approval3"), "Aprovação nível 3");
    assert_eq!(store::level_label("Change Request Approval 2"), "Aprovação nível 2");
    assert_eq!(store::level_label("Change Request Submission"), "Submissão");
    assert_eq!(store::level_label("PO Generation"), "Geração de PO");
    assert_eq!(store::level_label("PR Issue"), "Emissão de PR");
    assert_eq!(store::level_label("Outra Coisa"), "Outra Coisa");

    for s in ["COMPLETED", "Completed", "CANCELLED", "CANCELED", "CLOSED", "VO_CLOSE"] {
        assert!(store::is_final_status(s), "{s} é final");
    }
    for s in ["WAITING_VO_APPROVE", "PR_AUTO_ISSUE_FAILED", "", "DRAFT"] {
        assert!(!store::is_final_status(s), "{s} não é final");
    }
}

#[test]
fn quem_esta_com_a_vo_e_busca() {
    let me = me();
    let mut v = vo("262047", "Change Request Approval1", "WAITING_VO_APPROVE");
    v.role = "PCM".into();
    v.handler = "Ana Souza 1,Fulano de Tal 12345678,Rui Lima 2".into();
    assert_eq!(v.handler_short(&me), "PCM · Você e mais 2");
    v.handler = "Fulano de Tal 12345678".into();
    assert_eq!(v.handler_short(&me), "PCM · Você");
    v.handler = "Ana Souza 1, Rui Lima 2; Bia Reis 3, Caio Melo 4".into();
    assert_eq!(v.handler_short(&me), "PCM · Ana Souza, Rui Lima +2");
    v.role.clear();
    v.handler = "Ana Souza 1".into();
    assert_eq!(v.handler_short(&me), "Ana Souza");
    v.handler.clear();
    assert_eq!(v.handler_short(&me), "");

    v.site_id = "SR-ABC12".into();
    v.subcon = "ACME TELECOM LTDA".into();
    v.pr_no = "PR-77".into();
    v.du_id = "20260101000001".into();
    assert!(v.matches(""));
    assert!(v.matches("2620"));
    assert!(v.matches("abc12"));
    assert!(v.matches("Acme"));
    assert!(v.matches("pr-77"));
    assert!(v.matches("000001"));
    assert!(!v.matches("zzz"));
}

#[test]
fn sua_ultima_resposta() {
    let me = me();
    let mut v = vo("1", "Change Request Approval2", "WAITING_VO_APPROVE");
    v.submitted_on = B;
    v.ops = vec![
        op(B + H, "Submit", "Sub", "submit"),
        op(B + 5 * H, "Level-1Approval", ME, "Agreed"),
        op(B + 9 * H, "Level-2Approval", ANDRE, "agree"),
    ];
    let (o, took) = v.my_response(&me).unwrap();
    assert_eq!((o.op.as_str(), o.result.as_str(), o.at), ("Level-1Approval", "Agreed", B + 5 * H));
    assert_eq!(took, 4 * H);
    // A primeira operação é a sua: conta desde o envio.
    v.ops = vec![op(B + 3 * H, "Level-1Approval", ME, "Agreed")];
    assert_eq!(v.my_response(&me).unwrap().1, 3 * H);
    v.submitted_on = 0;
    assert_eq!(v.my_response(&me).unwrap().1, -1);
    v.ops = vec![op(B, "Submit", "Sub", "submit")];
    assert!(v.my_response(&me).is_none());
}

// ───────────────────────── etapas do fluxo ─────────────────────────

#[test]
fn etapas_pela_situacao_no_isdp() {
    let st = |level: &str, status: &str| Stage::of(&vo("1", level, status));
    assert_eq!(st("Change Request Approval1", "WAITING_VO_APPROVE"), Stage::Level(1));
    assert_eq!(st("Change Request Approval 4", "WAITING_VO_APPROVE"), Stage::Level(4));
    assert_eq!(st("Change Request Approval9", "WAITING_VO_APPROVE"), Stage::Level(6), "acima de 6 fica no 6");
    assert_eq!(st("Change Request Approval", "WAITING_VO_APPROVE"), Stage::Level(1), "sem número = nível 1");
    assert_eq!(st("PR Issue", "WAITING_PR"), Stage::Pr);
    assert_eq!(st("PO Generation", "WAITING_PO"), Stage::Po);
    assert_eq!(st("", "PR_AUTO_ISSUE_FAILED"), Stage::Pr, "status PR_* conta como emissão de PR");
    assert_eq!(st("Change Request Submission", "DRAFT"), Stage::Submission);
    assert_eq!(st("", "WAITING_SUBMIT"), Stage::Submission);
    assert_eq!(st("PO Generation", "COMPLETED"), Stage::Done);
    assert_eq!(st("Change Request Approval2", "CANCELLED"), Stage::Closed);
    assert_eq!(st("Change Request Approval2", "CLOSED"), Stage::Closed);

    // Contagem: só o que passou da subcontratada e não terminou.
    let open = vo("1", "Change Request Approval2", "WAITING_VO_APPROVE");
    assert!(!open.is_final() && !open.in_submission() && open.counts());
    let sub = vo("1", "Change Request Submission", "DRAFT");
    assert!(sub.in_submission() && !sub.counts());
    let pr = vo("1", "PR Issue", "WAITING");
    assert!(pr.counts());
    let fail = vo("1", "", "PR_AUTO_ISSUE_FAILED");
    assert!(fail.counts());
    let done = vo("1", "PO Generation", "COMPLETED");
    assert!(done.is_final() && !done.in_submission() && !done.counts());

    assert_eq!(FLOW.len(), 9);
    assert_eq!(OPEN_STEPS, 8);
    assert_eq!(LEVELS, 6);
    assert_eq!(Stage::Level(1).pos(), Some(0));
    assert_eq!(Stage::Level(6).pos(), Some(5));
    assert_eq!(Stage::Pr.pos(), Some(6));
    assert_eq!(Stage::Po.pos(), Some(7));
    assert_eq!(Stage::Done.pos(), Some(8));
    assert_eq!(Stage::Submission.pos(), None);
    assert_eq!(Stage::Closed.pos(), None);

    let names: Vec<&str> = FLOW.iter().map(|s| s.name()).collect();
    assert_eq!(names, ["Nível 1", "Nível 2", "Nível 3", "Nível 4", "Nível 5", "Nível 6", "Emissão de PR", "Geração de PO", "Concluídas"]);
    let short: Vec<&str> = FLOW.iter().map(|s| s.short()).collect();
    assert_eq!(short, ["N1", "N2", "N3", "N4", "N5", "N6", "PR", "PO", "Concluída"]);
    assert_eq!((Stage::Submission.name(), Stage::Closed.name(), Stage::Closed.short()), ("Submissão", "Canceladas", "Cancelada"));

    assert_eq!(insight::level_of_op("Level-3Approval"), Some(3));
    assert_eq!(insight::level_of_op(" Level-6Approval "), Some(6));
    assert_eq!(insight::level_of_op("Level-7Approval"), None);
    assert_eq!(insight::level_of_op("Level-0Approval"), None);
    assert_eq!(insight::level_of_op("Submit"), None);

    assert_eq!(Outcome::of(&done), Outcome::Done);
    assert_eq!(Outcome::of(&vo("1", "x", "CANCELLED")), Outcome::Cancelled);
    assert_eq!(Outcome::of(&open), Outcome::Open);
    assert_eq!(Outcome::of(&sub), Outcome::Open);
    assert_eq!(insight::OUTCOMES.map(|o| o.label()), ["Concluídas", "Em andamento", "Canceladas"]);
    assert_eq!(insight::OUTCOMES.map(|o| o.idx()), [0, 1, 2]);
}

// ───────────────────────── SLA ─────────────────────────

#[test]
fn sla_da_etapa() {
    let mut v = vo("1", "Change Request Approval2", "WAITING_VO_APPROVE");
    v.stage_since = B;
    // Com outras pessoas: 48 h; perto do limite a partir de 75%.
    let s = v.sla(B + 36 * H - 1, 24, 48);
    assert_eq!((s.state, s.limit, s.elapsed), (SlaState::Ok, 48 * H, 36 * H - 1));
    assert_eq!(v.sla(B + 36 * H, 24, 48).state, SlaState::Near);
    assert_eq!(v.sla(B + 48 * H - 1, 24, 48).state, SlaState::Near);
    assert_eq!(v.sla(B + 48 * H, 24, 48).state, SlaState::Late);
    assert!((v.sla(B + 24 * H, 24, 48).frac - 0.5).abs() < 1e-6);
    // Com você: 24 h.
    v.with_me = true;
    assert_eq!(v.sla(B + 18 * H - 1, 24, 48).state, SlaState::Ok);
    assert_eq!(v.sla(B + 18 * H, 24, 48).state, SlaState::Near);
    assert_eq!(v.sla(B + 24 * H, 24, 48).limit, 24 * H);
    assert_eq!(v.sla(B + 24 * H, 24, 48).state, SlaState::Late);
    // Zero hora conta como 1 h; antes do início, tempo zero.
    assert_eq!(v.sla(B + H, 0, 0).limit, H);
    assert_eq!(v.sla(B - 100, 24, 48).elapsed, 0);

    // Finalizada: sem prazo, duração do envio ao fim.
    let mut f = vo("2", "PO Generation", "COMPLETED");
    f.submitted_on = B;
    f.done_at = B + 5 * DAY;
    let s = f.sla(B + 50 * DAY, 24, 48);
    assert_eq!((s.state, s.limit, s.elapsed), (SlaState::Done, 0, 5 * DAY));
    assert_eq!(s.frac, 1.0);
    let mut g = vo("3", "x", "CANCELLED");
    g.first_seen = B;
    assert_eq!(g.sla(B + 2 * DAY, 24, 48).elapsed, 2 * DAY, "sem envio nem fim: desde que entrou no controle até agora");
}

#[test]
fn inicio_da_etapa_e_primeira_submissao() {
    let mut v = Vo::default();
    assert_eq!(v.stage_start(), 0);
    v.first_seen = B;
    assert_eq!(v.stage_start(), B);
    v.submitted_on = B + 10;
    assert_eq!(v.stage_start(), B + 10);
    v.stage_since = B + 20;
    assert_eq!(v.stage_start(), B + 20);

    let mut v = vo("1", "Change Request Approval1", "WAITING_VO_APPROVE");
    v.first_seen = B + 9 * DAY;
    assert_eq!(v.started(), B + 9 * DAY);
    v.submitted_on = B + 3 * DAY;
    assert_eq!(v.started(), B + 3 * DAY);
    v.ops = vec![
        op(0, "Submit", "Sub", "submit"),
        op(B + 3 * DAY, "Submit", "Sub", "submit"),
        op(B + DAY, "submit", "Sub", "submit"),
        op(B, "Level-1Approval", ME, "Agreed"),
    ];
    assert_eq!(v.started(), B + DAY, "o primeiro Submit do log vale (o ISDP adianta o VO Submitted On ao reenviar)");
}

#[test]
fn sla_total_desde_a_primeira_submissao() {
    let mut v = vo("1", "Change Request Approval1", "WAITING_VO_APPROVE");
    v.ops = vec![op(B, "Submit", "Sub", "submit")];
    let t = v.total(B + 15 * DAY - 1, 20);
    assert_eq!((t.state, t.limit, t.elapsed), (SlaState::Ok, 20 * DAY, 15 * DAY - 1));
    assert_eq!(v.total(B + 15 * DAY, 20).state, SlaState::Near);
    assert_eq!(v.total(B + 20 * DAY, 20).state, SlaState::Late);
    assert_eq!(v.total(B + DAY, 0).limit, DAY, "zero dia conta como 1");
    // Finalizada: Done, mas a fração continua lá ("dentro" ou "acima" do SLA total).
    v.status = "COMPLETED".into();
    v.done_at = B + 25 * DAY;
    let t = v.total(B + 100 * DAY, 20);
    assert_eq!((t.state, t.elapsed), (SlaState::Done, 25 * DAY));
    assert!(t.frac > 1.0);
    v.done_at = B + 10 * DAY;
    assert!(v.total(B + 100 * DAY, 20).frac <= 1.0);
}

#[test]
fn sla_pior_entre_etapa_e_total() {
    let now = B + 30 * DAY;
    let mut v = vo("1", "Change Request Approval2", "WAITING_VO_APPROVE");
    v.ops = vec![op(now - 25 * DAY, "Submit", "Sub", "submit")];
    v.stage_since = now - H;
    assert_eq!(insight::sla_state(&v, now, sla_cfg()), SlaState::Late, "etapa ok, total estourado");
    v.ops = vec![op(now - 2 * DAY, "Submit", "Sub", "submit")];
    v.stage_since = now - 40 * H;
    assert_eq!(insight::sla_state(&v, now, sla_cfg()), SlaState::Near, "etapa perto, total ok");
    v.stage_since = now - H;
    assert_eq!(insight::sla_state(&v, now, sla_cfg()), SlaState::Ok);
}

// ───────────────────────── histórico: regras de entrada ─────────────────────────

fn approval_row(no: &str, handler: &str) -> xlsx::Row {
    row(&[
        ("VO Change No.", no),
        ("Site ID", "SITE-A"),
        ("Current Status", "WAITING_VO_APPROVE"),
        ("Current Approval Level", "Change Request Approval1"),
        ("Current Approval Role", "PCM"),
        ("Current Approval Handler", handler),
    ])
}

#[test]
fn fila_de_aprovacao_sempre_entra() {
    let mut st = Store::default();
    let r = approval_row("100", "Ana Souza 1,Fulano de Tal 12345678");
    let r2 = approval_row("101", "Ana Souza 1");
    let m = st.merge(&[r.clone(), r2], Source::Approval, B, &me());
    assert_eq!(m.added, strings(&["100", "101"]));
    assert_eq!(m.arrived, strings(&["100", "101"]));
    assert!(m.changed.is_empty());
    assert_eq!(m.skipped, 0);
    assert_eq!(m.seen, HashSet::from(["100".to_string(), "101".to_string()]));
    let v = &st.vos["101"];
    assert!(v.with_me && v.was_with_me, "a fila do Change Approval é a do usuário");
    let v = &st.vos["100"];
    assert!(v.with_me && v.was_with_me);
    assert_eq!((v.first_seen, v.updated, v.stage_since), (B, B, B));
    assert_eq!((v.site_id.as_str(), v.role.as_str(), v.level.as_str()), ("SITE-A", "PCM", "Change Request Approval1"));
    assert_eq!(v.changes.len(), 1);
    assert_eq!(v.changes[0].at, B);

    // Mesma linha depois: não chega de novo nem muda.
    let m = st.merge(&[r], Source::Approval, B + H, &me());
    assert!(m.added.is_empty() && m.arrived.is_empty() && m.changed.is_empty());
    let v = &st.vos["100"];
    assert_eq!(v.changes.len(), 1);
    assert_eq!((v.first_seen, v.updated), (B, B + H));

    // Linha sem número é ignorada.
    let m = st.merge(&[row(&[("VO Change No.", "  "), ("Site ID", "X")])], Source::Approval, B, &me());
    assert!(m.added.is_empty() && m.seen.is_empty());
    assert_eq!(st.vos.len(), 2);
}

#[test]
fn historico_so_entra_vo_que_passou_pelo_usuario() {
    let mut st = Store::default();
    let mine_in_log = oplog(&[("Level-1Approval", ME, "2026-12-10 10:00:00", "Agreed", "ok")]);
    let by_number = oplog(&[("Level-1Approval", "F. Tal 12345678", "2026-12-10 10:00:00", "Agreed", "ok")]);
    let others = oplog(&[("Level-1Approval", "Ana Souza 1", "2026-12-10 10:00:00", "Agreed", "ok")]);
    let rows = vec![
        row(&[("VO Change No.", "200"), ("Current Status", "WAITING_VO_APPROVE"), ("Current Approval Handler", "Rui Lima 2;Fulano de Tal 12345678")]),
        row(&[("VO Change No.", "201"), ("Current Status", "COMPLETED"), ("Current Approval Handler", "Ana Souza 1"), ("Operation Log", &mine_in_log)]),
        row(&[("VO Change No.", "202"), ("Current Status", "COMPLETED"), ("Current Approval Handler", "Ana Souza 1"), ("Operation Log", &others)]),
        row(&[("VO Change No.", "203"), ("Current Status", "COMPLETED"), ("Operation Log", &by_number)]),
        row(&[("VO Change No.", "204"), ("Current Status", "COMPLETED")]),
    ];
    let m = st.merge(&rows, Source::History, B, &me());
    assert_eq!(m.added, strings(&["200", "201", "203"]));
    assert_eq!(m.skipped, 2);
    assert!(!st.vos.contains_key("202") && !st.vos.contains_key("204"));
    assert!(m.arrived.is_empty(), "histórico não avisa chegada");
    for no in ["200", "201", "203"] {
        assert!(st.vos[no].was_with_me, "{no}");
        assert!(!st.vos[no].with_me, "{no}: o histórico não põe na fila");
    }
}

#[test]
fn consulta_por_numero_so_atualiza_vo_conhecida() {
    let mut st = Store::default();
    let q = |no: &str, level: &str, handler: &str, log: &str| {
        row(&[
            ("VO Change No.", no),
            ("Current Status", "WAITING_VO_APPROVE"),
            ("Current Approval Level", level),
            ("Current Approval Handler", handler),
            ("Operation Log", log),
        ])
    };
    // Desconhecida: nunca entra, mesmo com o usuário no log.
    let mine = oplog(&[("Level-1Approval", ME, "2026-12-10 10:00:00", "Agreed", "")]);
    let m = st.merge(&[q("300", "Change Request Approval2", ME, &mine)], Source::Query, B, &me());
    assert_eq!(m.skipped, 1);
    assert!(st.vos.is_empty());

    // Conhecida (veio da fila) e mudou de nível: atualiza, sai da fila.
    st.merge(&[approval_row("301", ME)], Source::Approval, B, &me());
    st.vos.get_mut("301").unwrap().late_alerted = true;
    let m = st.merge(&[q("301", "Change Request Approval2", ANDRE, "")], Source::Query, B + H, &me());
    assert_eq!(m.changed, strings(&["301"]));
    assert!(m.seen.contains("301"));
    let v = &st.vos["301"];
    assert!(!v.with_me, "o usuário não está mais entre os responsáveis");
    assert!(v.was_with_me);
    assert_eq!(v.level, "Change Request Approval2");
    assert_eq!(v.changes.len(), 2);
    assert_eq!(v.changes[1].at, B + H);
    assert!(!v.late_alerted, "mudou de nível: o aviso de atraso pode voltar");
    assert_eq!(v.stage_since, B + H, "sem log: a etapa começa quando o robô viu a mudança");

    // Conhecida mas nunca com o usuário: passa a ter "passou por você" se o log mostrar o usuário.
    st.vos.insert("302".into(), vo("302", "Change Request Approval2", "WAITING_VO_APPROVE"));
    st.merge(&[q("302", "Change Request Approval2", ANDRE, &oplog(&[("Submit", "Sub", "2026-12-10 09:00:00", "submit", "")]))], Source::Query, B, &me());
    assert!(!st.vos["302"].was_with_me);
    st.merge(&[q("302", "Change Request Approval2", ANDRE, &mine)], Source::Query, B, &me());
    assert!(st.vos["302"].was_with_me);
}

#[test]
fn excluidas_nao_voltam_salvo_pela_fila() {
    let mut st = Store::default();
    st.merge(&[approval_row("400", ME)], Source::Approval, B, &me());
    assert_eq!(st.exclude(&strings(&["400", "401"])), 1, "só a que existia conta");
    assert!(!st.vos.contains_key("400"));
    assert!(st.excluded.contains("400") && st.excluded.contains("401"));

    let hist = row(&[("VO Change No.", "400"), ("Current Status", "COMPLETED"), ("Current Approval Handler", ME)]);
    let m = st.merge(&[hist], Source::History, B + H, &me());
    assert_eq!(m.skipped, 1);
    assert!(m.added.is_empty() && !st.vos.contains_key("400"));
    let m = st.merge(&[row(&[("VO Change No.", "401"), ("Current Status", "COMPLETED")])], Source::Query, B, &me());
    assert_eq!(m.skipped, 1);

    // De volta na fila do usuário: reaparece e sai da lista de excluídas.
    let m = st.merge(&[approval_row("400", ME)], Source::Approval, B + 2 * H, &me());
    assert_eq!(m.added, strings(&["400"]));
    assert_eq!(m.arrived, strings(&["400"]));
    assert!(!st.excluded.contains("400"));
    assert!(st.excluded.contains("401"));
    assert!(st.vos["400"].with_me);
}

#[test]
fn campos_descritivos_so_mudam_com_valor() {
    let mut st = Store::default();
    let full = row(&[
        ("VO Change No.", "500"),
        ("VO Change Name", " 56A0NSV_A00001 "),
        ("DU ID", "20260101000001"),
        ("DU Name", "DU-1"),
        ("Site ID", "SR-ABC12"),
        ("Subcon Name", "ACME"),
        ("Item Code", "88000001"),
        ("Item Name", "Cabo"),
        ("Qty (After Change)", "3"),
        ("Quantity", "99"),
        ("Unit", "m"),
        ("Change Type", "Add"),
        ("Change Reason", "Extra"),
        ("Change Description", "Mais cabo"),
        ("VO Submitted By", "Sub"),
        ("PR No.(New)", "PR-NEW"),
        ("PR No.", "PR-OLD"),
        ("PO No.(New)", ""),
        ("PO No.", "PO-OLD"),
        ("Current Status", "WAITING_VO_APPROVE"),
        ("Current Approval Level", "Change Request Approval1"),
        ("Current Approval Handler", ME),
    ]);
    st.merge(&[full], Source::Approval, B, &me());
    let v = &st.vos["500"];
    assert_eq!(v.name, "56A0NSV_A00001", "valores aparados");
    assert_eq!((v.du_id.as_str(), v.du_name.as_str(), v.site_id.as_str(), v.subcon.as_str()), ("20260101000001", "DU-1", "SR-ABC12", "ACME"));
    assert_eq!((v.item_code.as_str(), v.item.as_str(), v.unit.as_str()), ("88000001", "Cabo", "m"));
    assert_eq!(v.qty, "3", "Qty (After Change) antes de Quantity");
    assert_eq!((v.change_type.as_str(), v.reason.as_str(), v.description.as_str(), v.submitted_by.as_str()), ("Add", "Extra", "Mais cabo", "Sub"));
    assert_eq!(v.pr_no, "PR-NEW", "PR No.(New) antes de PR No.");
    assert_eq!(v.po_no, "PO-OLD", "PO No.(New) vazio cai para PO No.");

    // Export sem a coluna, ou com ela vazia: mantém. Com valor: troca.
    let partial = row(&[
        ("VO Change No.", "500"),
        ("Site ID", ""),
        ("Item Name", "Cabo novo"),
        ("Current Status", "WAITING_VO_APPROVE"),
        ("Current Approval Level", "Change Request Approval1"),
        ("Current Approval Handler", ME),
    ]);
    st.merge(&[partial], Source::Query, B + H, &me());
    let v = &st.vos["500"];
    assert_eq!(v.site_id, "SR-ABC12");
    assert_eq!(v.subcon, "ACME");
    assert_eq!(v.item, "Cabo novo");
    assert_eq!(v.qty, "3");

    let fallback = row(&[("VO Change No.", "501"), ("Quantity", "7"), ("PR No.", "PR-1"), ("PO No.", "PO-1"), ("Current Status", "WAITING_VO_APPROVE")]);
    st.merge(&[fallback], Source::Approval, B, &me());
    let v = &st.vos["501"];
    assert_eq!((v.qty.as_str(), v.pr_no.as_str(), v.po_no.as_str()), ("7", "PR-1", "PO-1"));
}

#[test]
fn log_de_operacoes_e_fuso_do_isdp() {
    // O ISDP escreve o log no horário da China e o "VO Submitted On" no do usuário: o merge
    // aprende a diferença pelo Submit e deixa os dois no mesmo instante, em qualquer fuso.
    let sub = "2026-12-10 10:10:39";
    let log = oplog(&[
        ("Level-1Approval", ME, "2026-12-11 11:54:08", "Agreed", "ok"),
        ("Submit", "Sub", "2026-12-10 21:10:39", "submit", "ok"),
        ("Level-2Approval", ANDRE, "2026-12-11 15:02:32", "agree", "ok"),
    ]);
    let r = row(&[
        ("VO Change No.", "600"),
        ("VO Submitted On", sub),
        ("Operation Log", &log),
        ("Current Status", "WAITING_VO_APPROVE"),
        ("Current Approval Level", "Change Request Approval3"),
        ("Current Approval Handler", "Marcos 3"),
    ]);
    let mut st = Store::default();
    st.merge(&[r.clone()], Source::History, B, &me());
    let v = &st.vos["600"];
    assert_eq!(v.ops.len(), 3);
    assert_eq!(v.ops[0].op, "Submit", "ordenado por tempo");
    assert_eq!(v.ops[0].at, v.submitted_on, "Submit alinhado ao VO Submitted On");
    let local = naive(sub) - v.submitted_on; // fuso desta máquina, como o app vê
    assert_eq!(st.op_offset, Some(local + 11 * H));
    assert_eq!(v.ops[1].at - v.ops[0].at, naive("2026-12-11 11:54:08") - naive("2026-12-10 21:10:39"));
    assert_eq!(v.stage_since, v.ops[2].at, "a etapa atual começou na última operação");
    assert_eq!(v.done_at, 0);

    // Log mais curto ou vazio num export posterior não apaga o que já se sabe; mais longo troca.
    let short = row(&[("VO Change No.", "600"), ("Operation Log", &oplog(&[("Submit", "Sub", "2026-12-10 21:10:39", "submit", "")])), ("Current Status", "WAITING_VO_APPROVE"), ("Current Approval Level", "Change Request Approval3"), ("Current Approval Handler", "Marcos 3")]);
    st.merge(&[short], Source::Query, B + H, &me());
    assert_eq!(st.vos["600"].ops.len(), 3);
    let longer = format!("{log}#{}", oplog(&[("Level-3Approval", MARCOS, "2026-12-12 09:00:00", "agree", "")]));
    let r4 = row(&[("VO Change No.", "600"), ("Operation Log", &longer), ("Current Status", "WAITING_VO_APPROVE"), ("Current Approval Level", "Change Request Approval4"), ("Current Approval Handler", "Outro 4")]);
    st.merge(&[r4], Source::Query, B + 2 * H, &me());
    let v = &st.vos["600"];
    assert_eq!(v.ops.len(), 4);
    assert_eq!(v.stage_since, v.ops[3].at);

    // Sem "VO Submitted On" para aprender: China (UTC+8), qualquer que seja o fuso local.
    let mut st = Store::default();
    let r = row(&[("VO Change No.", "601"), ("Operation Log", &oplog(&[("Submit", "Sub", "2026-12-10 21:10:39", "submit", "")])), ("Current Status", "WAITING_VO_APPROVE"), ("Current Approval Handler", ME)]);
    st.merge(&[r], Source::Approval, B, &me());
    assert_eq!(st.op_offset, None);
    assert_eq!(st.vos["601"].ops[0].at, naive("2026-12-10 21:10:39") - 8 * H);
}

#[test]
fn finalizada_e_reaberta() {
    let mut st = Store::default();
    let log = oplog(&[("Submit", "Sub", "2026-12-10 09:00:00", "submit", ""), ("Completed", "System", "2026-12-12 09:00:00", "", "")]);
    let done = |no: &str, status: &str, log: &str| {
        row(&[("VO Change No.", no), ("Current Status", status), ("Current Approval Level", "PO Generation"), ("Current Approval Handler", ME), ("Operation Log", log)])
    };
    st.merge(&[done("700", "COMPLETED", &log), done("701", "CANCELLED", "")], Source::History, B, &me());
    let v = &st.vos["700"];
    assert_eq!(v.done_at, v.ops.last().unwrap().at, "fim = última operação do log");
    assert_eq!(Stage::of(v), Stage::Done);
    assert_eq!(st.vos["701"].done_at, B, "sem log: fim = quando o robô viu");
    assert_eq!(Stage::of(&st.vos["701"]), Stage::Closed);

    // Reaberta (o ISDP volta o status): deixa de ter fim.
    st.merge(&[done("700", "WAITING_VO_APPROVE", &log)], Source::History, B + H, &me());
    assert_eq!(st.vos["700"].done_at, 0);
    assert!(!st.vos["700"].is_final());
}

#[test]
fn aviso_de_atraso_volta_so_com_nova_etapa() {
    let mut st = Store::default();
    let r = |level: &str, handler: &str| {
        row(&[("VO Change No.", "800"), ("Current Status", "WAITING_VO_APPROVE"), ("Current Approval Level", level), ("Current Approval Handler", handler)])
    };
    st.merge(&[r("Change Request Approval2", ANDRE)], Source::History, B, &me());
    assert!(st.vos.contains_key("800") == false, "sem o usuário: fora");
    st.merge(&[r("Change Request Approval2", ME)], Source::History, B, &me());
    st.vos.get_mut("800").unwrap().late_alerted = true;
    // Mesmo nível, outro responsável: continua avisado.
    let m = st.merge(&[r("Change Request Approval2", "Ana Souza 1;Fulano de Tal 12345678")], Source::History, B + H, &me());
    assert_eq!(m.changed, strings(&["800"]));
    assert!(st.vos["800"].late_alerted);
    // Chegou na fila do usuário: o aviso pode vir de novo.
    st.merge(&[r("Change Request Approval2", ME)], Source::Approval, B + 2 * H, &me());
    assert!(!st.vos["800"].late_alerted);
    assert!(st.vos["800"].with_me);
    st.vos.get_mut("800").unwrap().late_alerted = true;
    st.merge(&[r("Change Request Approval3", ANDRE)], Source::History, B + 3 * H, &me());
    assert!(!st.vos["800"].late_alerted, "novo nível");
}

#[test]
fn limpeza_fila_e_vos_para_atualizar() {
    let mut st = Store::default();
    let mut a = vo("a", "Change Request Approval1", "WAITING_VO_APPROVE");
    a.with_me = true;
    a.updated = B + 1;
    let mut b = vo("b", "Change Request Approval2", "WAITING_VO_APPROVE");
    b.was_with_me = true;
    b.updated = B + 5;
    let c = vo("c", "Change Request Approval2", "WAITING_VO_APPROVE");
    let mut d = vo("d", "PO Generation", "COMPLETED");
    d.was_with_me = true;
    for v in [a, b, c, d] {
        st.vos.insert(v.no.clone(), v);
    }
    assert_eq!(st.prune_unrelated(), 1, "c nunca passou pelo usuário");
    assert!(!st.vos.contains_key("c"));
    assert_eq!(st.prune_unrelated(), 0);

    // Abertas que nenhum export trouxe: as mais recentes primeiro; finalizadas não.
    assert_eq!(st.stale_open(&HashSet::new()), strings(&["b", "a"]));
    assert_eq!(st.stale_open(&HashSet::from(["b".to_string()])), strings(&["a"]));

    // Leitura completa da fila sem "a": ela saiu da fila do usuário.
    st.close_queue(&HashSet::new());
    assert!(!st.vos["a"].with_me);
    assert!(st.vos["a"].was_with_me == false, "close_queue só mexe em with_me");
}

// ───────────────────────── Análises: números num conjunto pequeno ─────────────────────────

fn at(h: i64) -> i64 {
    B + h * H
}

/// Quatro VOs: A e B concluídas (A sem "PR emitida" no log, B com PR automática),
/// C aberta no nível 2 e atrasada, D cancelada pelo usuário no nível 1.
fn fixture() -> Vec<Vo> {
    let mut a = vo("1", "PO Generation", "COMPLETED");
    a.subcon = "ACME".into();
    a.reason = "Extra".into();
    a.item = "Item X".into();
    a.ops = vec![
        op(at(0), "Submit", "Sub", "submit"),
        op(at(10), "Level-1Approval", ME, "Agreed"),
        op(at(30), "Level-2Approval", ANDRE, "agree"),
        op(at(40), "Level-3Approval", MARCOS, "Reject to Previous Level"),
        op(at(44), "Level-2Approval", ANDRE, "agree"),
        op(at(50), "Level-3Approval", MARCOS, "agree"),
        op(at(51), "Level-4Approval", XY, "agree"),
        op(at(51), "WBS Create", "WBS", "Release Successful"),
        op(at(52), "Level-5Approval", XY, "agree"),
        op(at(52), "Level-6Approval", XY, "agree"),
        op(at(60), "Mannul PR issuing...", "System", ""),
        op(at(70), "Completed", "System", ""),
    ];
    a.done_at = at(70);

    let mut b = vo("2", "PO Generation", "COMPLETED");
    b.subcon = "BETA".into();
    b.reason = "Extra".into();
    b.item = "Item Y".into();
    b.ops = vec![
        op(at(0), "Submit", "Sub", "submit"),
        op(at(4), "Level-1Approval", ME, "Agreed"),
        op(at(10), "Level-2Approval", "Bruno Costa 00111111", "agree"),
        op(at(12), "Level-3Approval", MARCOS, "agree"),
        op(at(13), "Level-4Approval", XY, "agree"),
        op(at(13), "Level-5Approval", XY, "agree"),
        op(at(13), "Level-6Approval", XY, "agree"),
        op(at(18), "Automatic PR issuance succeeded", "System", ""),
        op(at(42), "Completed", "System", ""),
    ];
    b.done_at = at(42);

    let mut c = vo("3", "Change Request Approval2", "WAITING_VO_APPROVE");
    c.subcon = "ACME".into();
    c.role = "PM".into();
    c.handler = ANDRE.into();
    c.reason = "Cabo".into();
    c.item = "Item X".into();
    c.ops = vec![op(at(0), "Submit", "Sub", "submit"), op(at(30), "Level-1Approval", "Outra Pessoa 00222222", "agree")];
    c.stage_since = at(30);

    let mut d = vo("4", "Change Request Approval1", "CANCELLED");
    d.ops = vec![op(at(0), "Submit", "Sub", "submit"), op(at(2), "Level-1Approval", ME, "Reject to Submitter")];

    vec![a, b, c, d]
}

#[test]
fn analises_medianas_por_etapa() {
    let now = at(100);
    let ins = insight::compute(&fixture(), Period::All, now, 0, &me(), sla_cfg());
    assert_eq!(ins.n, 4);
    assert_eq!(ins.counts, [2, 1, 1], "concluídas, em andamento, canceladas");
    assert_eq!(ins.total_median, Some(56 * H), "mediana de 42 h e 70 h");
    assert_eq!(ins.within, (2, 2));
    assert_eq!(ins.my_median, Some(4 * H), "suas decisões: 10 h, 4 h e 2 h");
    assert_eq!(ins.my_n, 3);
    assert_eq!(ins.open_sla, [0, 0, 1], "C está atrasada");

    assert_eq!(ins.steps.len(), OPEN_STEPS);
    let s = &ins.steps;
    // N1: 10, 4, 30 e 2 h → (4 + 10) / 2.
    assert_eq!((s[0].median, s[0].n, s[0].returns), (Some(7 * H), 4, 1));
    assert_eq!((s[0].role.as_str(), s[0].approver.as_str(), s[0].who()), ("PCM", "Fulano de Tal", "PCM".to_string()));
    // N2: 20, 4 e 6 h; papel visto no histórico (C está no nível 2 com PM).
    assert_eq!((s[1].median, s[1].n, s[1].returns), (Some(6 * H), 3, 0));
    assert_eq!((s[1].role.as_str(), s[1].approver.as_str()), ("PM", "Andre Luis Simioni"));
    assert_eq!((s[1].now, s[1].late_now), (1, 1));
    // N3: 10, 6 e 2 h, uma devolução.
    assert_eq!((s[2].median, s[2].n, s[2].returns), (Some(6 * H), 3, 1));
    assert_eq!((s[2].role.as_str(), s[2].approver.as_str()), ("TD", "Marcos Paulo da Silva"));
    // N4..N6: sem papel conhecido, mostra quem aprova.
    assert_eq!((s[3].median, s[3].n), (Some(H), 2));
    assert_eq!((s[3].role.as_str(), s[3].approver.as_str(), s[3].who()), ("", "X Y", "X Y".to_string()));
    assert_eq!((s[4].median, s[4].n), (Some(H / 2), 2));
    assert_eq!((s[5].median, s[5].n), (Some(0), 2));
    // PR: A sem "PR emitida" conta da aprovação ao fim (18 h); B 5 h. PO: só B, 24 h.
    assert_eq!((s[6].median, s[6].n), (Some(23 * H / 2), 2));
    assert_eq!((s[7].median, s[7].n), (Some(24 * H), 1));
    assert!(s[6].role.is_empty() && s[6].approver.is_empty() && s[6].returns == 0);
    for (i, st) in s.iter().enumerate() {
        if i != 1 {
            assert_eq!((st.now, st.late_now), (0, 0), "etapa {i}");
        }
    }

    // Subcontratadas: maior primeiro, empate pelo nome.
    let names: Vec<&str> = ins.suppliers.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["ACME", "(sem subcontratada)", "BETA"]);
    let acme = &ins.suppliers[0];
    assert_eq!((acme.counts, acme.total(), acme.median, acme.within, acme.late_now), ([1, 1, 0], 2, Some(70 * H), (1, 1), 1));
    assert_eq!((ins.suppliers[1].counts, ins.suppliers[1].median), ([0, 0, 1], None));
    assert_eq!((ins.suppliers[2].counts, ins.suppliers[2].median, ins.suppliers[2].late_now), ([1, 0, 0], Some(42 * H), 0));

    assert_eq!(ins.reasons, vec![("Extra".to_string(), 2), ("Cabo".to_string(), 1)]);
    assert_eq!(ins.items, vec![("Item X".to_string(), 2), ("Item Y".to_string(), 1)]);

    // Duração total das concluídas em faixas de 1/4 do SLA (20 d → 5 d).
    let labels: Vec<&str> = ins.hist.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["0–5", "5–10", "10–15", "15–20", "20–25", "25–30", "30+"]);
    assert_eq!(ins.hist.iter().map(|b| b.n).collect::<Vec<_>>(), vec![2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(ins.hist.iter().map(|b| b.over).collect::<Vec<_>>(), vec![false, false, false, false, true, true, true]);

    // 1ª submissão por semana (segunda-feira), no fuso dado (0 = UTC).
    assert!(ins.weekly);
    let labels: Vec<&str> = ins.buckets.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["25/05", "01/06"]);
    assert_eq!(ins.buckets[0].counts, [2, 1, 1]);
    assert_eq!(ins.buckets[1].counts, [0, 0, 0]);
}

#[test]
fn analises_periodo_e_meses() {
    let now = at(100);
    let mut old = vo("9", "Change Request Approval1", "WAITING_VO_APPROVE");
    old.subcon = "VELHA".into();
    old.ops = vec![op(now - 200 * DAY, "Submit", "Sub", "submit")];
    old.stage_since = now - H;
    let mut all = fixture();
    all.push(old);

    assert_eq!(Period::D30.since(now), now - 30 * DAY);
    assert_eq!(Period::D90.since(now), now - 90 * DAY);
    assert_eq!(Period::All.since(now), i64::MIN);

    // Últimos 30 dias: a antiga fica de fora dos números do período...
    let ins = insight::compute(&all, Period::D30, now, 0, &me(), sla_cfg());
    assert_eq!(ins.n, 4);
    assert!(ins.suppliers.iter().all(|s| s.name != "VELHA"));
    // ...mas as abertas agora contam sempre (o fluxo é o fluxo): C atrasada, a antiga com total estourado.
    assert_eq!(ins.open_sla, [0, 0, 2]);
    assert_eq!((ins.steps[0].now, ins.steps[0].late_now), (1, 1));

    // Todo o histórico, mais de 26 semanas: por mês.
    let ins = insight::compute(&all, Period::All, now, 0, &me(), sla_cfg());
    assert_eq!(ins.n, 5);
    assert!(!ins.weekly);
    let labels: Vec<&str> = ins.buckets.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["11/25", "12/25", "01/26", "02/26", "03/26", "04/26", "05/26", "06/26"]);
    assert_eq!(ins.buckets[0].counts, [0, 1, 0]);
    assert_eq!(ins.buckets[6].counts, [2, 1, 1]);

    // Vazio: nada quebra, papéis conhecidos nos três primeiros níveis.
    let ins = insight::compute(&[], Period::All, now, 0, &me(), sla_cfg());
    assert_eq!((ins.n, ins.counts, ins.total_median, ins.my_median), (0, [0, 0, 0], None, None));
    assert!(ins.buckets.is_empty() && ins.suppliers.is_empty() && ins.reasons.is_empty());
    assert_eq!(ins.hist.len(), 7);
    assert_eq!(ins.steps.iter().map(|s| s.role.as_str()).collect::<Vec<_>>(), ["PCM", "PM", "TD", "", "", "", "", ""]);
}

#[test]
fn passagens_pelas_etapas() {
    let f = fixture();
    let p = insight::passages(&f[0]);
    let pa = |at: i64, by: &str| Some(Passage { at, by: by.into() });
    assert_eq!(p[0], pa(at(10), "Fulano de Tal"));
    assert_eq!(p[1], pa(at(44), "Andre Luis Simioni"), "a última aprovação do nível vale");
    assert_eq!(p[2], pa(at(50), "Marcos Paulo da Silva"), "devolução não conta como passagem");
    assert_eq!(p[5], pa(at(52), "X Y"));
    assert_eq!(p[6], pa(at(70), ""), "sem PR emitida no log: a conclusão marca a PR");
    assert_eq!(p[7], pa(at(70), ""));
    assert_eq!(p[8], pa(at(70), ""));

    let p = insight::passages(&f[1]);
    assert_eq!(p[6], pa(at(18), "Automática"));
    assert_eq!((p[7].clone(), p[8].clone()), (pa(at(42), ""), pa(at(42), "")));

    let p = insight::passages(&f[2]);
    assert_eq!(p[0], pa(at(30), "Outra Pessoa"));
    assert!(p[1..].iter().all(|x| x.is_none()));

    let mut m = vo("5", "PO Generation", "WAITING_PO");
    m.ops = vec![op(at(5), "Mannul PR issuance succeeded", "PR Specialist", ""), op(0, "Level-1Approval", ME, "Agreed")];
    let p = insight::passages(&m);
    assert_eq!(p[6], pa(at(5), "Manual"));
    assert!(p[0].is_none(), "operação sem horário é ignorada");
    m.ops = vec![op(at(6), "Manual PR issuance succeeded", "PR Specialist", "")];
    assert_eq!(insight::passages(&m)[6], pa(at(6), "Manual"));

    // Concluída sem "Completed" no log: o fim registrado vale para PO e resultado.
    let mut done = vo("6", "PO Generation", "COMPLETED");
    done.done_at = at(80);
    let p = insight::passages(&done);
    assert_eq!((p[6].clone(), p[7].clone(), p[8].clone()), (None, pa(at(80), ""), pa(at(80), "")));
}

// ───────────────────────── export do ISDP (.xlsx) ─────────────────────────

#[test]
fn leitura_do_export_xlsx() {
    use rust_xlsxwriter::Workbook;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Change+Ticket--To+Be+Approved_sintetico.xlsx");
    let log = oplog(&[("Submit", "Sub", "2026-12-10 21:10:39", "submit", "ok")]);
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let heads = ["VO Change No.", "Site ID", "Qty (After Change)", "", "Current Status", "Current Approval Handler", "Operation Log"];
    for (c, h) in heads.iter().enumerate() {
        ws.write_string(0, c as u16, *h).unwrap();
    }
    ws.write_number(1, 0, 262047.0).unwrap();
    ws.write_string(1, 1, "  SR-ABC12 ").unwrap();
    ws.write_number(1, 2, 2.5).unwrap();
    ws.write_string(1, 3, "coluna sem cabeçalho").unwrap();
    ws.write_string(1, 4, "WAITING_VO_APPROVE").unwrap();
    ws.write_string(1, 5, ME).unwrap();
    ws.write_string(1, 6, &log).unwrap();
    ws.write_string(2, 1, "linha sem número").unwrap();
    ws.write_string(3, 0, "262048").unwrap();
    ws.write_number(3, 2, 3.0).unwrap();
    ws.write_string(3, 4, "COMPLETED").unwrap();
    // Só a primeira planilha é lida.
    let ws2 = wb.add_worksheet();
    ws2.write_string(0, 0, "VO Change No.").unwrap();
    ws2.write_string(1, 0, "999999").unwrap();
    wb.save(&path).unwrap();

    let rows = xlsx::read(&path).unwrap();
    assert_eq!(rows.len(), 2, "linha sem número e a 2ª planilha ficam de fora");
    assert_eq!(rows[0]["VO Change No."], "262047", "número inteiro sem .0");
    assert_eq!(rows[0]["Site ID"], "SR-ABC12", "texto aparado");
    assert_eq!(rows[0]["Qty (After Change)"], "2.5");
    assert!(!rows[0].contains_key(""), "coluna sem cabeçalho descartada");
    assert_eq!(rows[1]["VO Change No."], "262048");
    assert_eq!(rows[1]["Qty (After Change)"], "3");

    let mut st = Store::default();
    let m = st.merge(&rows, Source::Approval, B, &me());
    assert_eq!(m.added, strings(&["262047", "262048"]));
    assert_eq!(st.vos["262047"].ops.len(), 1);
    assert_eq!(st.vos["262047"].qty, "2.5");

    // Arquivo que não é export de VO, e arquivo que não existe: erro em português, sem pânico.
    let other = dir.path().join("outro.xlsx");
    let mut wb = Workbook::new();
    wb.add_worksheet().write_string(0, 0, "Outra Coluna").unwrap();
    wb.save(&other).unwrap();
    let e = xlsx::read(&other).unwrap_err();
    assert!(e.contains("VO Change No."), "{e}");
    let e = xlsx::read(&dir.path().join("nao_existe.xlsx")).unwrap_err();
    assert!(e.starts_with("Não consegui ler o export"), "{e}");
}

// ───────────────────────── CSV (Ajustes → Exportar CSV) ─────────────────────────

#[test]
fn csv_para_o_excel() {
    let now = at(200);
    let mut open = vo("10", "Change Request Approval2", "WAITING_VO_APPROVE");
    open.name = "Nome; com \"aspas\"\ne quebra".into();
    open.role = "PM".into();
    open.handler = format!("{ANDRE},{ME}");
    open.with_me = true;
    open.ops = vec![op(now - 2 * DAY, "Submit", "Sub", "submit")];
    open.stage_since = now - 18 * H;
    let mut done = vo("11", "PO Generation", "COMPLETED");
    done.ops = vec![op(now - 30 * DAY, "Submit", "Sub", "submit"), op(now - 29 * DAY, "Level-1Approval", ME, "Agreed")];
    done.done_at = now - 5 * DAY;
    done.submitted_on = now - 30 * DAY;

    let csv = store::to_csv(&[open, done], now, 24, 48, 20, &me());
    assert!(csv.starts_with('\u{feff}'), "BOM para o Excel abrir em UTF-8");
    assert!(csv.contains("\"Nome; com \"\"aspas\"\" e quebra\""), "aspas, ';' e quebra de linha tratados");
    let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').split("\r\n").collect();
    assert_eq!(lines.len(), 4, "cabeçalho, duas VOs e o fim de linha");
    let head: Vec<&str> = lines[0].split(';').collect();
    assert_eq!(head.len(), 30);
    assert_eq!((head[0], head[7], head[11], head[17], head[21], head[29]), ("VO Change No.", "Status", "Com você", "Situação do SLA", "Situação do SLA total", "Atualizado em"));

    let done_cells: Vec<&str> = lines[2].split(';').collect();
    assert_eq!(done_cells.len(), 30);
    assert_eq!(done_cells[0], "11");
    assert_eq!(done_cells[7], "Concluída");
    assert_eq!(done_cells[8], "Geração de PO");
    assert_eq!(done_cells[11], "Não");
    assert_eq!((done_cells[14], done_cells[15], done_cells[16]), ("", "", ""), "finalizada sem etapa nem SLA");
    assert_eq!(done_cells[17], "Finalizada");
    assert_eq!(done_cells[19], "25,0", "dias com vírgula");
    assert_eq!(done_cells[20], "20");
    assert_eq!(done_cells[21], "Finalizada após o SLA total");
    assert_eq!(done_cells[22], "Level-1Approval (Agreed)");
    assert_eq!(done_cells[24], "24,0", "seu tempo de resposta em horas");

    let open_line = lines[1];
    assert!(open_line.contains(";Sim;"), "com você");
    assert!(open_line.contains(";Em aprovação;Aprovação nível 2;PM;Andre Luis Simioni, Fulano de Tal;"));
    assert!(open_line.contains(";18,0;24;Perto do limite;"), "18 h de 24 h = 75%");
    assert!(open_line.contains(";2,0;20;No prazo;"));
}

// ───────────────────────── dados reais (opcionais, fora do git) ─────────────────────────

fn fixtures_dir() -> PathBuf {
    std::env::var_os("VOCONTROL_TEST_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("vo"))
}

fn golden_dir() -> PathBuf {
    std::env::var_os("VOCONTROL_TEST_GOLDEN")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join("vo"))
}

/// Compara com o golden (ou grava, com VOCONTROL_TEST_WRITE_GOLDEN). Sem golden, só avisa.
fn check_golden(name: &str, got: &str) {
    let path = golden_dir().join(name);
    if std::env::var_os("VOCONTROL_TEST_WRITE_GOLDEN").is_some() {
        std::fs::create_dir_all(golden_dir()).unwrap();
        std::fs::write(&path, got).unwrap();
        eprintln!("golden gravado: {}", path.display());
        return;
    }
    let Ok(want) = std::fs::read_to_string(&path) else {
        eprintln!("AVISO: {} ausente; comparação com o original pulada.", path.display());
        return;
    };
    let want = want.replace("\r\n", "\n");
    if want != got {
        let out = std::env::temp_dir().join("tms_vo_golden_atual");
        let _ = std::fs::create_dir_all(&out);
        let _ = std::fs::write(out.join(name), got);
        let (w, g): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
        let i = w.iter().zip(&g).position(|(a, b)| a != b).unwrap_or(w.len().min(g.len()));
        panic!(
            "{name} difere do original na linha {}:\n  original: {}\n  atual:    {}\n(saída completa em {})",
            i + 1,
            w.get(i).unwrap_or(&"<fim>"),
            g.get(i).unwrap_or(&"<fim>"),
            out.join(name).display()
        );
    }
}

fn ostr(v: Option<i64>) -> String {
    v.map_or("-".into(), |x| x.to_string())
}

fn sla_name(s: SlaState) -> &'static str {
    match s {
        SlaState::Ok => "ok",
        SlaState::Near => "perto",
        SlaState::Late => "atrasada",
        SlaState::Done => "fim",
    }
}

/// O que o painel e as Análises mostram, com `now` = última verificação do histórico.
fn history_summary(st: &mut Store, cfg: &vcfg::Config) -> String {
    let now = st.last_check;
    let off = -3 * H;
    let me = Me::new(&cfg.me_name);
    let (me_h, st_h, total_d) = (cfg.sla_me_h, cfg.sla_stage_h, cfg.sla_total_d);
    let sla = insight::Sla { me_h, stage_h: st_h, total_d };
    let mut out = Vec::new();
    let pruned = st.prune_unrelated();
    out.push(format!("vos={} pruned={pruned} excluded={} now={now} sla={me_h}/{st_h}/{total_d}", st.vos.len(), st.excluded.len()));

    for v in st.vos.values() {
        let s = v.sla(now, me_h, st_h);
        let t = v.total(now, total_d);
        let pass: Vec<String> = insight::passages(v).iter().map(|p| p.as_ref().map_or("-".into(), |p| format!("{}@{}", p.by, p.at))).collect();
        out.push(format!(
            "{} | {:?} | {:?} | counts={} final={} sub={} | me={} was={} | sla={} {}/{} | total={} {} | started={} stage={} done={} | {} | {} | {} | ops={} | {}",
            v.no,
            Stage::of(v),
            Outcome::of(v),
            v.counts(),
            v.is_final(),
            v.in_submission(),
            v.with_me,
            v.was_with_me,
            sla_name(s.state),
            s.elapsed,
            s.limit,
            sla_name(t.state),
            t.elapsed,
            v.started(),
            v.stage_start(),
            v.done_at,
            v.status_label(),
            v.level_label(),
            v.handler_short(&me),
            v.ops.len(),
            pass.join(",")
        ));
        if let Some((o, took)) = v.my_response(&me) {
            out.push(format!("   resposta: {} {} {} {took}", o.op, o.result, o.at));
        }
    }

    // Painel (mesma conta do app original): abas e faixa do fluxo.
    let is_late = |v: &Vo| v.counts() && (v.sla(now, me_h, st_h).state == SlaState::Late || v.total(now, total_d).state == SlaState::Late);
    let (mut with_me, mut open, mut late, mut finals, mut done_30) = (0, 0, 0, 0, 0);
    let mut stages = [(0usize, 0usize); 9];
    let mut over: Vec<(String, i64)> = Vec::new();
    for v in st.vos.values() {
        match Stage::of(v) {
            Stage::Done => {
                finals += 1;
                if v.done_at > 0 && now - v.done_at <= 30 * DAY {
                    done_30 += 1;
                }
            }
            Stage::Closed => finals += 1,
            Stage::Submission => {}
            s => {
                let l = is_late(v);
                if let Some(i) = s.pos() {
                    stages[i].0 += 1;
                    stages[i].1 += l as usize;
                }
                open += 1;
                with_me += v.with_me as usize;
                late += l as usize;
                let t = v.total(now, total_d);
                if t.state == SlaState::Late {
                    over.push((v.no.clone(), t.elapsed / DAY));
                }
            }
        }
    }
    over.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.push(format!("painel: com_voce={with_me} abertas={open} atrasadas={late} finalizadas={finals} concluidas_30d={done_30}"));
    out.push(format!("fluxo: {:?}", stages));
    out.push(format!("acima_do_total: {over:?}"));

    for (name, period) in [("todo", Period::All), ("90d", Period::D90), ("30d", Period::D30)] {
        let ins = insight::compute(&st.vos.values().cloned().collect::<Vec<_>>(), period, now, off, &me, sla);
        out.push(format!("analises[{name}]: n={} counts={:?} total_mediana={} dentro={:?} sua_mediana={} suas={} semanal={} abertas_sla={:?}",
            ins.n, ins.counts, ostr(ins.total_median), ins.within, ostr(ins.my_median), ins.my_n, ins.weekly, ins.open_sla));
        for (i, s) in ins.steps.iter().enumerate() {
            out.push(format!("   etapa {i}: papel={} aprovador={} quem={} mediana={} n={} devol={} agora={} atrasadas={}", s.role, s.approver, s.who(), ostr(s.median), s.n, s.returns, s.now, s.late_now));
        }
        out.push(format!("   semanas/meses: {:?}", ins.buckets.iter().map(|b| format!("{}={:?}", b.label, b.counts)).collect::<Vec<_>>()));
        out.push(format!("   histograma: {:?}", ins.hist.iter().map(|b| format!("{}={}{}", b.label, b.n, if b.over { "!" } else { "" })).collect::<Vec<_>>()));
        for s in &ins.suppliers {
            out.push(format!("   subcon: {} {:?} mediana={} dentro={:?} atrasadas={}", s.name, s.counts, ostr(s.median), s.within, s.late_now));
        }
        out.push(format!("   motivos: {:?}", ins.reasons));
        out.push(format!("   itens: {:?}", ins.items));
    }
    out.join("\n") + "\n"
}

#[test]
fn historico_real_igual_ao_original() {
    let dir = fixtures_dir();
    let (Ok(h), Ok(c)) = (std::fs::read(dir.join("historico.json")), std::fs::read(dir.join("config.json"))) else {
        eprintln!("AVISO: sem {}\\historico.json e config.json; teste com dados reais pulado.", dir.display());
        return;
    };
    let mut st: Store = serde_json::from_slice(&h).expect("historico.json no formato do app");
    let cfg: vcfg::Config = serde_json::from_slice(&c).expect("config.json no formato do app");
    let got = history_summary(&mut st, &cfg);
    check_golden("historico.txt", &got);
}

#[test]
fn exports_reais_iguais_ao_original() {
    let dir = fixtures_dir();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("exports"))
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xlsx"))).collect())
        .unwrap_or_default();
    let Ok(c) = std::fs::read(dir.join("config.json")) else {
        eprintln!("AVISO: sem {}\\config.json; teste com exports reais pulado.", dir.display());
        return;
    };
    if files.is_empty() {
        eprintln!("AVISO: sem {}\\exports\\*.xlsx; teste com exports reais pulado.", dir.display());
        return;
    }
    files.sort();
    let cfg: vcfg::Config = serde_json::from_slice(&c).unwrap();
    let me = Me::new(&cfg.me_name);
    let now = 1_797_000_000;
    let mut st = Store::default();
    let mut out = Vec::new();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        // Mesma regra do diagnóstico --parse: "Approved" no nome = fila de aprovação.
        let src = if name.contains("Approved") { Source::Approval } else { Source::History };
        match xlsx::read(f) {
            Ok(rows) => {
                let m = st.merge(&rows, src, now, &me);
                let mut arrived = m.arrived.clone();
                arrived.sort();
                out.push(format!("{name}: {} linhas, {} novas, {} mudaram, {} de fora, fonte {src:?}, chegaram {arrived:?}", rows.len(), m.added.len(), m.changed.len(), m.skipped));
            }
            Err(e) => out.push(format!("{name}: ERRO {e}")),
        }
    }
    // Horários relativos ao "VO Submitted On" (independem do fuso desta máquina).
    let rel = |t: i64, base: i64| if t == 0 { "0".to_string() } else if base == 0 { format!("abs{t}") } else { (t - base).to_string() };
    let by_no: BTreeMap<&String, &Vo> = st.vos.iter().collect();
    for (no, v) in by_no {
        let base = v.submitted_on;
        let ops: Vec<String> = v.ops.iter().map(|o| format!("{}/{}/{}@{}", o.op, store::person_name(&o.operator), o.result, rel(o.at, base))).collect();
        out.push(format!(
            "{no} | {} | {} | {} | {} | {:?} | me={} was={} | {} | qty={} {} | pr={} po={} | etapa_desde={} fim={} | {}",
            v.site_id,
            v.subcon,
            v.status_label(),
            v.level_label(),
            Stage::of(v),
            v.with_me,
            v.was_with_me,
            v.handler_short(&me),
            v.qty,
            v.unit,
            v.pr_no,
            v.po_no,
            rel(v.stage_since, base),
            rel(v.done_at, base),
            ops.join(" ; ")
        ));
        if let Some((o, took)) = v.my_response(&me) {
            out.push(format!("   resposta: {} {} {took}", o.op, o.result));
        }
    }
    check_golden("exports.txt", &(out.join("\n") + "\n"));
}
