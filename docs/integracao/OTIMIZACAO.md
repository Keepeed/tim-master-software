# Otimização (backend): porte, contrato e medições

Agente de otimização (backend). Arquivos meus: `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/cli.rs`,
`src/bin/**`, `src/vo/mod.rs`, `src/vo/diag.rs` e os outros de `src/vo/` e `src/vo/backup/` (menos `app.rs`,
`charts.rs`, `theme.rs` e `backup/ui.rs`, da interface).

Estado: `cargo build` e `cargo test` verdes (lib 63 + golden 6 + pr 14 + vo_logic 39 testes; os 9 de `vo::`
incluídos). `cargo build --release` verde com o perfil novo.

## O que foi portado

- `src/vo/` e `src/vo/backup/` para edition 2024 / windows 0.101 / tungstenite 0.28:
  - `windows`: `VARIANT` mudou para `Win32::System::Variant` e virou a struct crua (sem `as_raw`);
    `LocalFree(Some(..))`, `IsWindow(Some(..))`, `SetTimer(None, ..)`; `BSTR` sem `Display`.
  - `tungstenite` 0.24 → 0.28 (a mesma do `chromiumoxide`, nenhum crate novo): `Message::Text` é `Utf8Bytes`.
  - Edition 2024: `remove_var`/`set_var` são `unsafe` → o `main` remove `__COMPAT_LAYER` como primeira coisa
    (antes de qualquer thread) e os diagnósticos não usam mais `set_var("VOCONTROL_TRACE")` (agora
    `browser::set_trace` / `uploader::set_trace`, com a variável de ambiente lida uma vez só). `if let` encadeado
    no lugar de `if let` aninhado na bandeja. Não havia `static mut` nem `extern` sem `unsafe`.
  - `crate::{sys, xlsx}` que tinha escapado da troca de caminhos no `engine.rs`.
- Bandeja: `tray-icon` 0.19 → **0.28** (usa o mesmo `windows-sys` 0.61 do eframe/winit; roda no laço de mensagens
  do winit, sem thread própria). Título "TIM Master Software", menu Abrir / Verificar VOs agora / Fazer backup agora /
  Pausar verificações / Pausar backups / Sair. Ícone = logo da TIM com ponto de status. "Sair" liga
  `vo::QUIT_REQUESTED`, mostra a janela e pede repaint (antes era `process::exit(0)` direto, sem confirmação).
  `tray::uninstall()` (no `vo::shutdown`) tira o ícone e o timer.
- Uma instância (`Local\TIMMasterSoftware.SingleInstance`; a segunda execução traz a janela) e convivência com o
  `VOControl.exe` antigo (robô de VOs "em espera" enquanto ele segura `Local\VOControl.SingleInstance`), igual ao
  backup com o Backup Robot.
- Autostart `tms_tool.exe --hidden` (Run `TIMMasterSoftware`); o Run `VOControl` só é apagado quando este app
  pega a trava do robô de VOs. Nada de registro no `--preview` nem nos testes (`vo::is_preview()` corta
  `set_autostart`, `register_aumid` e as remoções de Run).
- `main`/`cli`: `--preview` e `--hidden` → `gui::run(base_dir, preview, hidden)`; diagnósticos do `main` antigo
  como subcomandos `tms_tool vo parse|check-test|cleanup-exports|numbers-test|snapshot-test|upload-test`
  (código em `src/vo/diag.rs`). `src/vo/main_original.rs` apagado.
- Caminhos de dados iguais aos de antes (`%APPDATA%\VOControl`, `%LOCALAPPDATA%\VOControl`, `%APPDATA%\BackupRobot`,
  `%LOCALAPPDATA%\BackupRobot`). Arquivo novo só um: `%LOCALAPPDATA%\VOControl\tms_tool.hwnd` (hwnd para a 2ª execução).

## Contrato: o que há além do `CONTRATO.md`

| Item | Para quê |
|---|---|
| `vo::hwnd_of(cc) -> isize` | hwnd da janela do eframe (a interface não precisa do `raw-window-handle`). Já usado no `gui::run`. |
| `vo::is_preview() -> bool` | true no `--preview`, para o processo todo desde `vo::start`. |
| `vo::single_instance_or_focus()` | chamado pelo `main` antes do `gui::run` (não pela interface). |
| `engine::Shared::blocked: bool` (novo) | o `VOControl.exe` antigo está aberto: as verificações esperam. Enquanto isso o histórico mostrado é o do disco (só leitura), recarregado quando o app antigo grava; `CheckNow`/`Login`/`Exclude` só deixam um aviso no log. `VOCONTROL_PREVIEW_BLOCKED` liga os dois `blocked` no preview. |
| `engine::Shared::log_rev` e `backup::engine::Shared::log_rev: u64` (novos) | sobem a cada linha nova ou limpeza do log: a interface pode montar a lista da Atividade só quando mudam (ver sugestões). |
| `Shared::clear_log()` (nos dois) | o "Limpar" da Atividade; mantém o `log_rev` certo. `s.log.clear()` direto ainda funciona, mas não avisa quem guarda cache. |
| `engine::preview(&cfg, &shared)` | o preview do `main` antigo; chamado por `vo::start(true)`. |
| `sys::APP_NAME = "TIM Master Software"` | bandeja e remetente dos avisos do Windows (AUMID novo `Gabriel.TIMMasterSoftware`). `sys::APP_TITLE` continua "Controle de VOs". |
| `tray::render(size, look)` | agora desenha o logo da TIM com o ponto de status. |
| `backup::uploader::find_browser` | continua existindo, mas usa o `browser::find_browser` do robô de VOs (código duplicado removido, junto com o segundo job object e o `host_of` repetido). |

Regras para a interface (o `gui::run` atual já segue):

- Não chamar `tray::install` nem `sys::set_autostart` na criação: o `vo::attach_window` faz (fora do preview).
  `sys::set_autostart(x)` no toggle "Iniciar com o Windows" está certo (no preview não grava).
- `vo::shutdown()` na thread da janela (tira o ícone da bandeja).

## Medições

Como foi medido: "antes" = TMS do `HEAD` (`f5d7821`, sem o Controle de VOs), `cargo build --release` com o perfil
padrão; "depois" = esta branch com o perfil novo, `tms_tool.exe --preview`. Os dois com `APPDATA`/`LOCALAPPDATA`/
`TMS_BASE_DIR` do scratchpad (o "depois" com cópia de `config.json` + `historico.json` reais, 320 KB). Script:
`scratchpad\otimizacao\measure.ps1` (abre o exe, mede até a janela ficar visível, espera 5 s, mede 30 s de CPU com a
janela visível e parada, esconde com `SW_HIDE` como a bandeja faz, mede mais 30 s; fecha só o processo que abriu).
Máquina compartilhada com os builds dos outros agentes: CPU e tempos variam; os números são de ordem de grandeza.

| Métrica | Antes: TMS (HEAD) | Antes: `VOControl.exe` | Depois: TMS + VOs + backup |
|---|---|---|---|
| Tamanho do `.exe` de release | 62,9 MB (perfil padrão) | 6,4 MB (`lto="fat"`, `panic="abort"`) | **33,4 MB** (`tms_tool.exe`; `tms_tool_cli.exe` 20,6 MB) |
| Programas para o usuário ter tudo | 2 (69,3 MB juntos) | | **1** |
| Janela visível após abrir (mediana de 6, quente) | 95 ms | não medido¹ | **94 ms** |
| 1ª abertura (frio, exe recém-copiado) | 0,5 s | | 0,5–1,2 s |
| Memória privada, janela visível | 113,6 MB | ~13 MB de WS² | 115,1 MB (+1,5 MB: histórico de VOs) |
| Working set | 167 MB | 12,9 MB² | 160 MB |
| Threads (preview / normal) | 17 | | 17 / 17 + 2 (`vo-engine`, `backup`) |
| CPU parado, janela visível (30 s) | 0–1,8 % de 1 núcleo | | 0,2 % (Painel de VOs) · 2 % (Backup) · 0–4 % (MOS)³ |
| CPU parado, janela escondida (30 s) | 0,00 % | | 0,00–0,39 %⁴ |
| Build release do zero (máquina disputada) | 8 min 35 s | | 9 min 41 s (thin LTO) |
| Rebuild release depois de mexer no crate | 1 min 58 s | | 3 min 08 s (o thin LTO refaz a otimização entre crates a cada link) |
| Crates no `Cargo.lock` | 538 | | 542 (+4) |
| Nomes com versão duplicada | 39 | | 39 (+0) |

1. O `VOControl.exe` antigo grava o AUMID no registro até no `--preview`, e a regra é não gravar no registro; ficou só
   o tamanho. A instância que o usuário tinha aberta (observada sem mexer, às 10:58) estava com 12,9 MB de working set
   e 469 s de CPU desde as 09:23 (média de 8 % de um núcleo, com as verificações no meio); ela foi fechada durante a
   sessão (não por mim), então não deu para medir 30 s parada.
2. Working set de janela escondida é aparado pelo Windows; não dá para comparar com o de uma janela visível.
3. Variação entre execuções e páginas: a página de MOS do TMS já tinha 0–1,8 % antes; no Painel de VOs fica em 0,2 %.
4. Escondido ainda há ~1 acordada/s (o `request_repaint_after(1 s)` da interface continua pedindo frame); antes era 0.
   Ver sugestão 5. Fora do preview a bandeja soma 1 timer/s (barato: dois `try_lock` e uma comparação de texto).

Ganho do perfil: `strip` sozinho tira ~20 MB (62,9 → 42,4 MB com `strip --strip-all` no exe antigo); o thin LTO tira
mais ~9 MB mesmo com o código novo das VOs. O `.text` restante (~30 MB) é sobretudo `chromiumoxide_cdp` + serde,
naga/wgpu, egui e fontes (atribuição por `nm`).

## Mudanças de desempenho feitas (backend)

- **Perfil de release** (`Cargo.toml`): `lto = "thin"` + `strip = "symbols"`, sem `panic = "abort"` (o TMS usa
  `catch_unwind`), `opt-level` 3 e `codegen-units` padrão (16). Ver custo de build na tabela.
- **Nada roda no `--preview`**: `vo::start(true)` não cria as threads dos robôs; os receptores dos canais caem, então
  qualquer comando da interface vira no-op. Teste `vo::tests::preview_starts_no_robot` prova isso (o `send` falha).
- **Robô de VOs publica a lista só quando ela muda** (`Engine::vos_dirty`): antes, toda volta do laço (no mínimo a
  cada 5 min, e a cada `Reload`/`SetPaused`) copiava o histórico inteiro (~320 KB em JSON, centenas de `Vo`) e trocava
  o `Arc`, o que fazia a interface recalcular `insight::compute` sem nada ter mudado.
- **Rastro sem custo quando desligado**: `browser::trace` e o do uploader liam a variável de ambiente a cada chamada
  (e o `engine::log` formatava a mensagem antes); agora é um `AtomicBool` + leitura única do ambiente.
- **Bandeja**: mesmo custo da antiga, de propósito: timer de 1 s (o tooltip mostra a etapa da verificação), só
  `try_lock` (nunca espera um robô na thread da janela) e só mexe no ícone/tooltip/menu quando mudam. O logo é
  decodificado uma vez (`OnceLock`) e o ícone só é refeito quando o estado muda.
- **Threads**: fora do preview são só 2 a mais que o TMS (`vo-engine` e `backup`, paradas em `recv_timeout`); a bandeja
  não cria thread. No preview, nenhuma.
- **Dependências**: só 4 crates novos no `Cargo.lock` (`tray-icon`, `muda`, `keyboard-types`, `crossbeam-channel`);
  `tungstenite`, `calamine`, `image`, `data-encoding`, `raw-window-handle` e `windows` já estavam na árvore do TMS.
  Nenhuma duplicata nova (39 nomes duplicados antes e depois; o `tray-icon` 0.19 do app antigo traria o
  `windows-sys` 0.59 de volta). `cargo tree -d`: as duplicatas que sobram vêm do eframe/wgpu/chromiumoxide
  (`windows` 0.62 × 0.101, `base64` 0.22 × 0.23 etc.), fora do nosso controle sem trocar versões.

## Sugestões para a interface (arquivos do layout; não mexi)

1. **Atividade segura as duas travas dos robôs enquanto desenha** (`vo/app.rs`, bloco com
   `self.shared.lock()` + `self.backup.shared.lock()` antes de `log_lines`, e `backup/ui.rs` no "Atividade do backup").
   Enquanto o frame faz layout de até 600 linhas, o robô espera em cada `log`/`phase` e a bandeja pula a volta.
   Sugestão: guardar em `VoUi` um cache `(log_rev_vo, log_rev_backup) → Vec<linha>` e só refazer quando um dos
   `log_rev` mudar; com a trava, só ler os dois `log_rev` (e copiar as linhas quando mudarem). "Limpar" →
   `s.clear_log()`.
2. **`BackupTab::status()` chama `path.exists()` para cada planilha a cada chamada**, e o `badges()` da barra de cima
   chama `status()` em todo frame (16 fps enquanto há spinner). Planilha em OneDrive/rede pode travar o frame.
   Sugestão: calcular `missing` no máximo 1×/s (ou quando a config muda) e guardar.
3. **Spinner a 60 ms** (`request_repaint_after(60ms)` em `vo/app.rs`): durante uma verificação (minutos) a janela
   visível redesenha ~16×/s. 100–120 ms já parece contínuo para um spinner pequeno e corta o custo pela metade.
4. `BackupTab::view()` clona o `HashMap` de arquivos a cada frame (pequeno; dá para comparar e só clonar quando mudar,
   como já é feito com o `Arc` das VOs).
5. **Janela escondida ainda acorda ~1×/s** (medido: 0,2–0,4 % de um núcleo escondida, contra 0 % do TMS antigo). O
   `request_repaint_after(1 s)` do `VoUi::show` (e o que mais pedir frame periódico) continua valendo depois do
   `sys::hide_window`. Sugestão: guardar um `hidden: bool` ao esconder pelo X e não pedir repaint periódico enquanto
   estiver escondida (a bandeja já chama `ctx.request_repaint()` ao mostrar, e os robôs também a cada mudança), ou
   esconder com `ViewportCommand::Visible(false)` para o eframe saber que a janela está invisível.

## Propostas (não feitas nesta passada)

- **Um navegador/login só**: hoje há três perfis e três logins SSO da Huawei (Chrome do TMS em
  `<base>\_browser_profile`, robô de VOs em `%LOCALAPPDATA%\VOControl\browser-profile-*` com cookies DPAPI, backup em
  `%LOCALAPPDATA%\BackupRobot\browser-profile`). Dá para reaproveitar os cookies SSO do robô de VOs (já guardados com
  DPAPI) para semear os outros dois e pedir 2FA uma vez só, ou rodar um Chrome com vários contextos. Precisa cuidar de
  execução simultânea (MOS/PR × verificação) e de trava de perfil: mexe em login, por isso só proposta.
- **Um cliente CDP só**: o robô de VOs e o backup usam um cliente CDP síncrono próprio (`vo/cdp.rs` + tungstenite);
  o TMS usa `chromiumoxide` (async). Portar os robôs para o `chromiumoxide` tira código duplicado, mas muda automação
  que funciona; não vale o risco agora.
- **Bandeja nativa** (`Shell_NotifyIconW` + `TrackPopupMenu` com o `windows` que já temos): tira `tray-icon`, `muda`,
  `keyboard-types` e `crossbeam-channel` (~200 linhas nossas).
- **`.cargo/config.toml`** com `[env] RUST_MIN_STACK = "268435456"` para o build não depender de variável na sessão.
- **Tamanho**: o `.text` é dominado por `chromiumoxide_cdp` + serde (milhares de tipos CDP), naga/wgpu, egui e as
  fontes. Testar `lto = "fat"` + `codegen-units = 1` (mais lento para compilar) ou `opt-level = "s"` só para
  `chromiumoxide_cdp` (`[profile.release.package.chromiumoxide_cdp]`), que não é caminho quente.
- **Diagnósticos `vo check-test` etc. com o app aberto**: como no app antigo, eles não pegam a trava do robô de VOs
  (de propósito, para dar para testar com `APPDATA` de rascunho enquanto o app real roda). Se quiser blindar, dá para
  exigir a trava e recusar com aviso quando o app estiver aberto.

## Compilação

Com o C: cheio, o build usa `CARGO_TARGET_DIR=D:/build-cache/tim-master-software/target` e
`RUST_MIN_STACK=268435456` (o rustc estoura a pilha no `chromiumoxide_cdp`/`windows`). No bash, o PATH do winlibs
precisa ser POSIX (`/c/Users/g50055554/AppData/Local/winlibs/mingw64/bin`): com `$LOCALAPPDATA` na forma `C:\...` o
`:` do drive quebra o PATH e o cargo não acha o `dlltool`.
