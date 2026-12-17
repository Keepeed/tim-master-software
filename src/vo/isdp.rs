//! The user's manual routine on the ISDP, step by step:
//!
//! 1. VO Change Mgmt → Change Approval → select all → Export (the VOs with the user).
//! 2. Change Query → History Approvers = the user → Search → 100 records/page → Export
//!    (the VOs that passed through the user), and Change Query by the VO Change numbers
//!    the robot already follows, to refresh their status.
//! 3. The site opens its export list: wait until each export says Succeed, download it,
//!    then delete those exports from the list (only the ones the robot created).
//!
//! Every click is a real mouse event; every wait is confirmed by the site's own network
//! response. Buttons that change VOs are on a deny list and never clicked.

use crate::vo::browser::{host_of, trace, Browser};
use crate::vo::config::{BrowserKind, EXPORT_LIST_URL};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Buttons the robot must never press: they act on VOs.
const NEVER: &[&str] = &[
    "Approve", "Reject", "Transfer", "Save", "Cancel", "Withdraw", "Manually Close VO",
    "Batch Maintain VO Changes for Approval", "Huawei Change Material Attachments", "Budget", "PR Approval",
];

const SEARCH_API: &str = "SubconVoItemController/Search";
/// More "passed through me" VOs than this means the query lost its filter.
const MAX_HISTORY: i64 = 2000;
const EXPORT_API: &str = "SubconVoItemController/exportVo";

#[derive(Debug)]
pub enum IsdpErr {
    /// The ISDP sent us to the login page and it did not come back by itself.
    Login(String),
    Other(String),
}

impl std::fmt::Display for IsdpErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IsdpErr::Login(s) | IsdpErr::Other(s) => f.write_str(s),
        }
    }
}

impl From<String> for IsdpErr {
    fn from(s: String) -> Self {
        IsdpErr::Other(s)
    }
}

/// One export the site accepted.
#[derive(Clone, Debug)]
pub struct Export {
    pub id: String,
    pub file: String,
    pub what: String,
}

/// Downloaded exports, plus a note when the clean-up on the site did not work.
#[derive(Default)]
pub struct Collected {
    pub files: Vec<(Export, PathBuf)>,
    pub warning: Option<String>,
    /// The robot's exports that are still in the site's list (to delete next time).
    pub undeleted: Vec<String>,
}

pub struct Isdp {
    pub b: Browser,
    url: String,
    export_list_url: String,
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn is_login_page(href: &str) -> bool {
    let h = host_of(href);
    h.contains("uniportal") || h.starts_with("login") || href.contains("/login")
}

impl Isdp {
    /// Launches the robot's browser and opens VO Change Mgmt, signed in.
    pub fn start(kind: BrowserKind, headless: bool, url: &str) -> Result<Self, IsdpErr> {
        let b = Browser::launch(kind, headless)?;
        let mut s = Isdp { b, url: url.to_string(), export_list_url: EXPORT_LIST_URL.to_string() };
        match s.open_portal() {
            Ok(()) => Ok(s),
            Err(e) => {
                s.b.close();
                Err(e)
            }
        }
    }

    fn open_portal(&mut self) -> Result<(), IsdpErr> {
        let url = self.url.clone();
        self.b.navigate(&url)?;
        let want = host_of(&url);
        let start = Instant::now();
        let mut last_href = String::new();
        let mut last_change = Instant::now();
        let mut off_since: Option<Instant> = None;
        let mut back_from_sso = false;
        let mut renav = 0;
        let mut ready_since: Option<Instant> = None;
        while start.elapsed() < Duration::from_secs(120) {
            self.b.pause(500)?;
            self.b.cdp.events.clear();
            let href = self.b.href();
            if href != last_href {
                trace(&format!("url: {}", &href[..href.len().min(140)]));
                last_href = href.clone();
                last_change = Instant::now();
            }
            if is_login_page(&href) {
                // The SSO bounces through the login page and signs in by itself when the session is alive.
                let since = *off_since.get_or_insert_with(Instant::now);
                if last_change.elapsed() > Duration::from_secs(12) || since.elapsed() > Duration::from_secs(45) {
                    return Err(IsdpErr::Login("A sessão do ISDP expirou. Faça login de novo.".into()));
                }
                continue;
            }
            if host_of(&href) != want {
                continue;
            }
            if off_since.take().is_some() && !back_from_sso {
                // Back from the login page: the route in the URL is often lost. Go to it again.
                back_from_sso = true;
                self.b.navigate(&url)?;
                continue;
            }
            if self.b.js_bool("return !!__tab('Change Approval') && !!__tab('Change Query');") {
                if ready_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(1500) {
                    trace("portal pronto");
                    // Release announcements pop up over the page a moment after it loads.
                    self.b.clear_notices(Duration::from_secs(5));
                    return Ok(());
                }
            } else {
                ready_since = None;
                if start.elapsed() > Duration::from_secs(30) && renav < 2 && !href.contains("VOChangeMgmt") {
                    renav += 1;
                    self.b.navigate(&url)?;
                }
            }
        }
        let shot = self.b.capture_debug("portal");
        Err(IsdpErr::Other(format!("A página VO Change Mgmt não carregou em 2 minutos.{shot}")))
    }

    /// The signed-in user, read from the portal: ("Name 50055554", "w3 account").
    pub fn user(&mut self) -> Option<(String, String)> {
        let v = self
            .b
            .js(
                "const f = document.querySelector('#subVOIframe'); if (!f || !f.src) return null; \
                 const p = new URLSearchParams(f.src.split('?').slice(1).join('&')); \
                 return [p.get('UserAccount') || '', p.get('w3Acount') || p.get('w3Account') || ''];",
            )
            .ok()?;
        let name = v.get(0)?.as_str()?.trim().to_string();
        let w3 = v.get(1)?.as_str()?.trim().to_string();
        (!name.is_empty() && !w3.is_empty()).then_some((name, w3))
    }

    // ---------- page building blocks ----------

    fn click_button(&mut self, pane: &str, label: &str) -> Result<(), String> {
        if NEVER.iter().any(|n| n.eq_ignore_ascii_case(label)) {
            return Err(format!("Bloqueado: o robô nunca clica em \"{label}\"."));
        }
        self.b.click(&format!("__btn(__pane({}), {})", q(pane), q(label)), &format!("o botão {label} ({pane})"))
    }

    /// Opens a tab of VO Change Mgmt and waits for its list to load. A notice that
    /// pops up over the page can swallow the click: it is closed and the tab tried again.
    fn tab(&mut self, name: &str) -> Result<(), String> {
        let ready = format!("const p = __pane({}); return !!p && (__total(p) >= 0 || __rows(p).length > 0);", q(name));
        for attempt in 0..2 {
            self.b.dismiss_notices();
            let active = self.b.js_bool(&format!("const t = __tab({}); return !!t && t.classList.contains('is-active');", q(name)));
            self.b.mark();
            if !active {
                self.b.click(&format!("__tab({})", q(name)), &format!("a aba {name}"))?;
            }
            let wait = Duration::from_secs(if attempt == 0 { 25 } else { 40 });
            match self.b.wait_js(&ready, wait, &format!("a lista da aba {name}")) {
                Ok(()) => return self.b.settle(SEARCH_API, Duration::from_millis(1200), Duration::from_secs(40)),
                Err(e) if attempt == 1 => return Err(e),
                Err(_) => trace(&format!("a lista da aba {name} não carregou; tentando de novo")),
            }
        }
        Err(format!("Tempo esgotado esperando a lista da aba {name}."))
    }

    /// True when the ISDP answers "No permission to access from internet" (off the
    /// company network / VPN) in the VO Change frame.
    pub fn off_network(&mut self) -> bool {
        self.b.js_bool(
            "const f = document.querySelector('#subVOIframe'); let t = ''; \
             try { t = f && f.contentDocument && f.contentDocument.body ? f.contentDocument.body.innerText : ''; } catch (e) {} \
             return /access from internet/i.test(t) || /access from internet/i.test(document.body.innerText);",
        )
    }

    fn total(&mut self, pane: &str) -> i64 {
        self.b
            .js(&format!("const p = __pane({}); const t = __total(p); return t >= 0 ? t : __rows(p).length;", q(pane)))
            .ok()
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    }

    /// Presses Search and waits for the list. A click that only closes an open
    /// dropdown starts no query, so it is repeated (up to three tries).
    fn search(&mut self, pane: &str) -> Result<(), String> {
        for _ in 0..3 {
            self.b.mark();
            self.click_button(pane, "Search")?;
            if self.b.wait_response_within(SEARCH_API, Duration::from_secs(12), Duration::from_secs(90))?.is_some() {
                return self.b.settle(SEARCH_API, Duration::from_millis(1000), Duration::from_secs(30));
            }
            trace("Search não disparou a consulta; tentando de novo");
            self.b.pause(800)?;
        }
        Err(format!("O botão Search de {pane} não respondeu."))
    }

    fn reset(&mut self, pane: &str) -> Result<(), String> {
        self.b.mark();
        self.click_button(pane, "Reset")?;
        self.b.settle(SEARCH_API, Duration::from_millis(1200), Duration::from_secs(30))
    }

    /// Records/Page → 100 (the export takes the page on screen).
    fn page_size_100(&mut self, pane: &str) -> Result<(), String> {
        let is_100 = format!(
            "const p = __pane({}); const i = p && p.querySelector('.pager-pagesize input'); return !!i && i.value.trim() === '100';",
            q(pane)
        );
        if self.b.js_bool(&is_100) {
            return Ok(());
        }
        self.b.click(&format!("__pane({}).querySelector('.pager-pagesize')", q(pane)), "Records/Page")?;
        let opt = "[...document.querySelectorAll('.hae-poplist li.list-item')].find(l => __vis(l) && l.innerText.trim() === '100')";
        self.b.wait_js(&format!("return !!({opt});"), Duration::from_secs(8), "a opção 100 de Records/Page")?;
        self.b.mark();
        self.b.click(opt, "a opção 100")?;
        self.b.wait_js(&is_100, Duration::from_secs(10), "Records/Page = 100")?;
        self.b.settle(SEARCH_API, Duration::from_millis(1200), Duration::from_secs(60))
    }

    /// Goes to page `n` of the list (pager "go to" box).
    fn goto_page(&mut self, pane: &str, n: u32) -> Result<(), String> {
        self.b.click(&format!("__pane({}).querySelector('.pager-goto input, input.pager-goto')", q(pane)), "o campo de página")?;
        self.b.clear_field()?;
        self.b.type_keys(&n.to_string())?;
        self.b.mark();
        self.click_button(pane, "GO")?;
        self.b.wait_response(SEARCH_API, Duration::from_secs(60))?;
        self.b.settle(SEARCH_API, Duration::from_millis(1000), Duration::from_secs(30))
    }

    fn select_all(&mut self, pane: &str) -> Result<(), String> {
        let count = format!(
            "const r = __rows(__pane({})); return [r.length, r.filter(x => x.classList.contains('row-selected')).length];",
            q(pane)
        );
        let th = format!("__pane({}).querySelector('th.select-all[field=_multiSelect]')", q(pane));
        for _ in 0..2 {
            let (rows, sel) = self.counts(&count);
            if rows > 0 && rows == sel {
                return Ok(());
            }
            if sel > 0 && sel < rows {
                // Partly selected: one click clears, the next selects all.
                self.b.click(&th, "selecionar tudo")?;
                self.b.pause(500)?;
            }
            self.b.click(&th, "selecionar tudo")?;
            self.b.pause(700)?;
        }
        let (rows, sel) = self.counts(&count);
        if rows == sel {
            Ok(())
        } else {
            Err(format!("Selecionar tudo marcou {sel} de {rows} linhas."))
        }
    }

    fn counts(&mut self, js: &str) -> (i64, i64) {
        let v = self.b.js(js).unwrap_or_default();
        (v[0].as_i64().unwrap_or(0), v[1].as_i64().unwrap_or(0))
    }

    /// Presses Export and reads the site's answer (task id and file name).
    fn export(&mut self, pane: &str, what: &str) -> Result<Export, String> {
        self.b.mark();
        self.click_button(pane, "Export")?;
        let body = self.b.wait_response(EXPORT_API, Duration::from_secs(120))?;
        let v: Value = serde_json::from_str(&body).map_err(|_| "O ISDP respondeu ao Export num formato inesperado.".to_string())?;
        let id = match &v["sdcpTaskId"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => String::new(),
        };
        if v["result"].as_str() != Some("1000") || id.is_empty() {
            let why = v["failedReasonEng"].as_str().or(v["failedReasonCHS"].as_str()).unwrap_or("sem detalhe");
            return Err(format!("O ISDP recusou o Export de {what}: {why}"));
        }
        trace(&format!("export {what}: tarefa {id} {}", v["fileName"].as_str().unwrap_or("")));
        // The site opens its export list in a new window; we use our own tab instead.
        self.b.pause(1200)?;
        if let Some(u) = self.b.close_popups() {
            if u.contains("listexport") {
                self.export_list_url = u;
            }
        }
        Ok(Export { id, file: v["fileName"].as_str().unwrap_or("").to_string(), what: what.to_string() })
    }

    // ---------- the three reads ----------

    /// Change Approval: the VOs with the user. None when the queue is empty.
    pub fn export_approval(&mut self) -> Result<Option<Export>, String> {
        let pane = "Change Approval";
        self.tab(pane)?;
        self.search(pane)?;
        let mut total = self.total(pane);
        trace(&format!("Change Approval: {total} VOs"));
        if total == 0 {
            return Ok(None);
        }
        let rows = self.b.js(&format!("return __rows(__pane({})).length;", q(pane))).ok().and_then(|v| v.as_i64()).unwrap_or(0);
        if total > rows {
            self.page_size_100(pane)?;
            total = self.total(pane);
        }
        if total > 100 {
            trace("mais de 100 VOs com o usuário: só as 100 primeiras entram nesta verificação");
        }
        self.select_all(pane)?;
        self.export(pane, "Change Approval").map(Some)
    }

    /// Fills Change Query → History Approvers with the user, picking them from the suggestions.
    fn fill_history_approver(&mut self, name: &str, w3: &str) -> Result<(), String> {
        let pane = "Change Query";
        let field = format!("__field(__pane({}), 'History Approvers')", q(pane));
        self.b.click(&field, "o campo History Approvers")?;
        self.b.clear_field()?;
        self.b.type_keys(w3)?;
        let digits: String = name.rsplit(' ').next().unwrap_or("").to_string();
        let filled = format!(
            "const i = {field}; if (!i) return false; const v = i.value.trim(); return v === {} || ({} !== '' && v.endsWith({}) && v.length > {});",
            q(name),
            q(&digits),
            q(&digits),
            digits.len()
        );
        let mut ok = self.b.wait_js(&filled, Duration::from_secs(6), "a sugestão do usuário").is_ok();
        if !ok {
            // More than one match: pick the user's entry in the suggestion list.
            let item = format!(
                "[...document.querySelectorAll('li, .item, [class*=option]')].find(e => __vis(e) && e.children.length < 4 && e.innerText.trim().includes({}))",
                q(if digits.is_empty() { name } else { &digits })
            );
            if self.b.click(&item, "a sugestão do usuário").is_ok() {
                ok = self.b.wait_js(&filled, Duration::from_secs(5), "History Approvers preenchido").is_ok();
            }
        }
        if !ok {
            return Err(format!("Não consegui preencher History Approvers com {name}."));
        }
        // Let the picker finish its lookups, then leave the field so its list closes.
        self.b.settle("suggest", Duration::from_millis(600), Duration::from_secs(8))?;
        self.b.tab_out()?;
        self.b.pause(600)?;
        if !self.b.js_bool(&filled) {
            return Err(format!("History Approvers perdeu o valor {name} ao sair do campo."));
        }
        Ok(())
    }

    /// Change Query filtered by History Approvers = the user, 100 per page.
    /// Returns the export of page `page` and the total number of VOs.
    pub fn export_history(&mut self, name: &str, w3: &str, page: u32) -> Result<(Option<Export>, i64), String> {
        let pane = "Change Query";
        self.tab(pane)?;
        if page <= 1 {
            self.reset(pane)?;
            self.fill_history_approver(name, w3)?;
            self.search(pane)?;
            self.page_size_100(pane)?;
        } else {
            self.goto_page(pane, page)?;
        }
        let total = self.total(pane);
        trace(&format!("Change Query (History Approvers): {total} VOs, pagina {page}"));
        if total == 0 {
            return Ok((None, 0));
        }
        // The Export takes the whole result: never export a query that lost its filter.
        if total > MAX_HISTORY {
            return Err(format!("A consulta voltou com {total} VOs, sem o filtro History Approvers. Nada foi exportado."));
        }
        let e = self.export(pane, &format!("VOs que passaram por você (pág. {page})"))?;
        Ok((Some(e), total))
    }

    /// Change Query by VO Change No. (comma separated), 100 per page.
    pub fn export_numbers(&mut self, nos: &[String]) -> Result<Option<Export>, String> {
        let pane = "Change Query";
        self.tab(pane)?;
        self.reset(pane)?;
        let list = nos.join(",");
        let field = format!("__pane({}).querySelector('#voItemId input')", q(pane));
        self.b.click(&field, "o campo VO Change No.")?;
        self.b.clear_field()?;
        // Typed like a person, then left with Tab: the filter reads the field on its key and blur events.
        self.b.type_keys(&list)?;
        self.b.tab_out()?;
        self.b.pause(400)?;
        self.b.wait_js(&format!("const i = {field}; return !!i && i.value.trim() === {};", q(&list)), Duration::from_secs(5), "o campo VO Change No. preenchido")?;
        self.search(pane)?;
        self.page_size_100(pane)?;
        let total = self.total(pane);
        trace(&format!("Change Query (por numero): {total} de {} VOs", nos.len()));
        if total == 0 {
            return Ok(None);
        }
        // The Export takes the whole result: if the numbers did not filter it (it would be
        // the whole project), stop here. Every row on screen must be one of the numbers asked.
        let want = serde_json::to_string(nos).unwrap_or_default();
        let only_ours = self.b.js_bool(&format!(
            "const want = {want}; const rows = __rows(__pane({})); \
             return rows.length > 0 && rows.every(r => want.some(n => r.innerText.includes(n)));",
            q(pane)
        ));
        if total > (nos.len() as i64) * 3 || !only_ours {
            return Err(format!(
                "A busca por número voltou com {total} VOs para {} números pedidos: o filtro não foi aplicado. Nada foi exportado.",
                nos.len()
            ));
        }
        // With no row ticked, this Export ignores the VO Change No. filter and takes the
        // whole project: tick the rows found, as in Change Approval.
        self.select_all(pane)?;
        self.export(pane, &format!("{} VOs acompanhadas", nos.len())).map(Some)
    }

    // ---------- export list: wait, download, delete ----------

    const ROW_STATUS: &'static str = r#"
      const heads = [...document.querySelectorAll('thead th, .aui-grid-header__column')].map(th => th.innerText.trim().toLowerCase());
      const si = heads.findIndex(h => /^export\s*status$/.test(h));
      const out = {};
      for (const tr of document.querySelectorAll('tr.aui-grid-body__row')) {
        const a = tr.querySelector('a[href*="excelId="]'); if (!a) continue;
        const id = (a.getAttribute('href').match(/excelId=(\d+)/) || [])[1];
        if (!IDS.includes(id)) continue;
        const tds = [...tr.querySelectorAll('td')].map(t => t.innerText.trim());
        let st = si >= 0 && tds[si] ? tds[si] : '';
        if (!/^(succe|fail|run|process|wait|export|queu|pend|in progress|doing)/i.test(st))
          st = tds.find(t => /^(succe|fail|run|process|wait|export|queu|pend|in progress|doing)/i.test(t)) || st;
        out[id] = st;
      }
      return out;"#;

    /// The first rows of the export list, for the trace: "id name status".
    fn list_summary(&mut self) -> String {
        self.b
            .js(
                "return [...document.querySelectorAll('tr.aui-grid-body__row')].slice(0, 12).map(tr => { \
                   const a = tr.querySelector('a[href*=\"excelId=\"]'); const id = a ? (a.getAttribute('href').match(/excelId=(\\d+)/) || [])[1] : '?'; \
                   const st = [...tr.querySelectorAll('td')].map(t => t.innerText.trim()).find(t => /^(succe|fail|run|process|wait|queu|pend)/i.test(t)) || ''; \
                   return id + ' ' + st; }).join(' | ');",
            )
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default()
    }

    fn statuses(&mut self, ids: &[String]) -> std::collections::HashMap<String, String> {
        let js = Self::ROW_STATUS.replace("IDS", &serde_json::to_string(ids).unwrap_or_default());
        self.b
            .js(&js)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .map(|o| o.into_iter().map(|(k, v)| (k, v.as_str().unwrap_or("").to_string())).collect())
            .unwrap_or_default()
    }

    fn refresh_list(&mut self) -> Result<(), String> {
        self.b.mark();
        self.b.click("[...document.querySelectorAll('button')].find(b => __vis(b) && b.innerText.trim() === 'Search')", "o botão Search da lista de exports")?;
        let _ = self.b.wait_response("exportTask/", Duration::from_secs(30));
        self.b.pause(800)
    }

    /// Opens the export list, waits for each export to finish, downloads it into `dir`
    /// and (when `delete`) removes those exports from the list. Returns the files, in order.
    pub fn collect(&mut self, exports: &[Export], dir: &Path, delete: bool) -> Result<Collected, String> {
        if exports.is_empty() {
            return Ok(Collected::default());
        }
        let url = self.export_list_url.clone();
        let tab = self.b.open_tab(&url)?;
        let r = self.collect_in_tab(exports, dir, delete);
        if r.is_err() {
            let shot = self.b.capture_debug("exports");
            self.b.close_tab(&tab);
            return r.map_err(|e| format!("{e}{shot}"));
        }
        self.b.close_tab(&tab);
        r
    }

    /// Deletes from the export list the robot's exports a previous check could not
    /// delete. Returns the ones still there.
    pub fn delete_leftovers(&mut self, ids: &[String]) -> Vec<String> {
        let url = self.export_list_url.clone();
        let Ok(tab) = self.b.open_tab(&url) else { return ids.to_vec() };
        let r = self.wait_list().map(|_| {
            let st = self.statuses(ids);
            let present: Vec<String> = ids.iter().filter(|i| st.contains_key(*i)).cloned().collect();
            if present.is_empty() {
                return Vec::new();
            }
            match self.delete_rows(&present) {
                Ok(()) => Vec::new(),
                Err(e) => {
                    trace(&format!("exports antigos do robô: {e}"));
                    present
                }
            }
        });
        self.b.close_tab(&tab);
        r.unwrap_or_else(|_| ids.to_vec())
    }

    /// Waits for the export list to load (or reports the login page).
    fn wait_list(&mut self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            let href = self.b.href();
            if is_login_page(&href) && start.elapsed() > Duration::from_secs(20) {
                return Err("A lista de exports pediu login.".into());
            }
            if self.b.js_bool("return !!document.querySelector('tr.aui-grid-body__row a[href*=\"excelId=\"]') || !!document.querySelector('.aui-grid__empty-block');") {
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                return Err("A lista de exports do ISDP não carregou.".into());
            }
            self.b.pause(500)?;
        }
        self.b.pause(800)
    }

    fn collect_in_tab(&mut self, exports: &[Export], dir: &Path, delete: bool) -> Result<Collected, String> {
        let ids: Vec<String> = exports.iter().map(|e| e.id.clone()).collect();
        self.wait_list()?;
        // Wait for every export to say Succeed (the list does not refresh by itself).
        let start = Instant::now();
        loop {
            let st = self.statuses(&ids);
            trace(&format!("status dos exports: {st:?}"));
            if let Some((id, s)) = st.iter().find(|(_, s)| s.to_lowercase().starts_with("fail")) {
                let what = exports.iter().find(|e| &e.id == id).map(|e| e.what.clone()).unwrap_or_default();
                return Err(format!("O export de {what} falhou no ISDP ({s})."));
            }
            if ids.iter().all(|i| st.get(i).is_some_and(|s| s.to_lowercase().starts_with("succe"))) {
                break;
            }
            if start.elapsed() > Duration::from_secs(300) {
                let missing: Vec<&String> = ids.iter().filter(|i| !st.contains_key(*i)).collect();
                return Err(if missing.is_empty() {
                    "Os exports não terminaram em 5 minutos.".into()
                } else {
                    format!("Os exports {missing:?} não apareceram na lista.")
                });
            }
            self.b.pause(2500)?;
            self.refresh_list()?;
        }

        // Download each one (the link in its row).
        self.b.allow_downloads(dir)?;
        let mut out = Vec::new();
        for e in exports {
            let part = format!("excelId={}&", e.id);
            self.b.mark();
            self.b.click(&format!("document.querySelector('tr.aui-grid-body__row a[href*={}]')", q(&part)), &format!("o link do export {}", e.id))?;
            let saved = self.b.wait_download(dir, &format!("excelId={}", e.id), Duration::from_secs(120))?;
            let file = dir.join(format!("{}.xlsx", e.id));
            let _ = std::fs::remove_file(&file);
            std::fs::rename(&saved, &file).map_err(|err| format!("Não consegui guardar o download ({err})."))?;
            trace(&format!("baixado {} ({}) -> {}", e.id, e.file, file.display()));
            out.push((e.clone(), file));
        }

        let mut warning = None;
        let mut undeleted = Vec::new();
        if delete {
            trace(&format!("lista de exports: {}", self.list_summary()));
            let mut r = self.delete_rows(&ids);
            if let Err(err) = &r {
                // Once more on a fresh list, with only what is still there.
                trace(&format!("limpeza dos exports, 1ª tentativa: {err}"));
                let _ = self.refresh_list();
                let st = self.statuses(&ids);
                let left: Vec<String> = ids.iter().filter(|i| st.contains_key(*i)).cloned().collect();
                r = if left.is_empty() { Ok(()) } else { self.delete_rows(&left) };
            }
            if let Err(err) = r {
                trace(&format!("limpeza dos exports: {err}"));
                let st = self.statuses(&ids);
                undeleted = ids.iter().filter(|i| st.contains_key(*i)).cloned().collect();
                warning = Some(format!("Os exports foram lidos, mas não consegui apagá-los da lista do ISDP: {err}"));
            }
        }
        Ok(Collected { files: out, warning, undeleted })
    }

    /// Ticks exactly the robot's exports, checks nothing else is ticked, and deletes them.
    fn delete_rows(&mut self, ids: &[String]) -> Result<(), String> {
        for id in ids {
            let cb = format!(
                "(() => {{ const a = document.querySelector('tr.aui-grid-body__row a[href*=\"excelId={id}&\"]'); \
                 return a && a.closest('tr').querySelector('label.aui-grid-checkbox, .aui-select-cell'); }})()"
            );
            let checked = self.b.js_bool(&format!(
                "const a = document.querySelector('tr.aui-grid-body__row a[href*=\"excelId={id}&\"]'); \
                 const c = a && a.closest('tr').querySelector('input[type=checkbox]'); return !!c && c.checked;"
            ));
            if !checked {
                self.b.click(&cb, &format!("a caixa do export {id}"))?;
                self.b.pause(300)?;
            }
        }
        let ticked: Vec<String> = self
            .b
            .js(
                // Date group headers ("Creation Date: ...") tick themselves when all their rows are
                // ticked; they hold no export of their own, so only rows with an export link count.
                "return [...document.querySelectorAll('tr.aui-grid-body__row')].filter(tr => tr.querySelector('a[href*=\"excelId=\"]')).filter(tr => { const c = tr.querySelector('input[type=checkbox]'); return c && c.checked; }) \
                 .map(tr => { const a = tr.querySelector('a[href*=\"excelId=\"]'); return a ? (a.getAttribute('href').match(/excelId=(\\d+)/) || [])[1] : '?'; });",
            )?
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        let mut want = ids.to_vec();
        want.sort();
        let mut got = ticked.clone();
        got.sort();
        if want != got {
            return Err(format!("seleção inesperada {got:?}; nada foi apagado."));
        }
        self.b.click("[...document.querySelectorAll('button')].find(b => __vis(b) && b.innerText.trim() === 'Delete')", "o botão Delete")?;
        let ok = "(() => { const m = [...document.querySelectorAll('.aui-grid-modal__box')].filter(__vis).pop(); \
                  return m && [...m.querySelectorAll('button')].find(b => /^(OK|Confirm|Yes|确定)$/i.test(b.innerText.trim())); })()";
        self.b.wait_js(&format!("return !!{ok};"), Duration::from_secs(8), "a confirmação do Delete")?;
        // Let the dialog finish opening, or the click lands while it still moves.
        self.b.pause(600)?;
        self.b.mark();
        self.b.click(ok, "OK")?;
        if self.b.wait_response_within("exportTask/d", Duration::from_secs(6), Duration::from_secs(30))?.is_none() {
            if !self.b.js_bool(&format!("return !!{ok};")) {
                return Err("o ISDP não confirmou a exclusão.".into());
            }
            trace("OK não disparou a exclusão; tentando de novo");
            self.b.mark();
            self.b.click(ok, "OK")?;
            self.b.wait_response("exportTask/d", Duration::from_secs(30))?;
        }
        self.b.pause(1500)?;
        let mut left = self.statuses(ids);
        if !left.is_empty() {
            self.refresh_list()?;
            left = self.statuses(ids);
        }
        if !left.is_empty() {
            return Err(format!("ainda aparecem na lista: {:?}", left.keys().collect::<Vec<_>>()));
        }
        trace(&format!("exports apagados da lista: {ids:?}"));
        Ok(())
    }

    pub fn finish(mut self) {
        self.b.save_session();
        self.b.close();
    }
}

/// Opens a visible window on the robot's profile so the user can sign in (with the second factor).
/// Closes it by itself once VO Change Mgmt shows up. Ok(true) = signed in, Ok(false) = cancelled.
pub fn login(kind: BrowserKind, url: &str, cancel: &AtomicBool) -> Result<bool, String> {
    let mut b = Browser::launch(kind, false)?;
    b.navigate(url)?;
    b.bring_to_front();
    let want = host_of(url);
    let start = Instant::now();
    let mut ok_since: Option<Instant> = None;
    let mut last_nav = Instant::now();
    loop {
        if cancel.swap(false, Ordering::SeqCst) {
            b.close();
            return Ok(false);
        }
        if !b.alive() || b.pause(500).is_err() {
            crate::vo::sys::kill_browser();
            return Ok(false);
        }
        b.cdp.events.clear();
        let href = b.href();
        if host_of(&href) == want && b.js_bool("return !!__tab('Change Approval');") {
            if ok_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2) {
                b.save_session();
                b.close();
                return Ok(true);
            }
        } else {
            ok_since = None;
            // After the SSO the portal may land on its home page: send it to VO Change Mgmt.
            if host_of(&href) == want && !href.contains("VOChangeMgmt") && last_nav.elapsed() > Duration::from_secs(20) {
                last_nav = Instant::now();
                let _ = b.navigate(url);
            }
        }
        if start.elapsed() > Duration::from_secs(15 * 60) {
            b.close();
            return Err("Tempo para login esgotado (15 min).".into());
        }
    }
}
