# Integração: Controle de VOs + Backup dentro do TIM Master Software

Objetivo: um único programa (`tms_tool.exe`) com as abas do TMS (Agendamento de MOS, Emissão de PR)
e as do Controle de VOs (Painel, Análises, Backup do OneBox e os ajustes delas), com um visual só.

- Repositório: esta pasta, branch `integracao-controle-vos`. **Ninguém faz commit, push, PR ou
  troca de branch**: o coordenador faz o commit no fim.
- Código original do Controle de VOs (só leitura, é o app que o usuário usa hoje):
  `C:\Users\g50055554\Desktop\TIM\Johnny TIM\TIM - GBB\VOChange` (`src/`, `src/backup/`).
- O código dele já foi copiado para `src/vo/` (e `src/vo/backup/`). Os caminhos `crate::x` viraram
  `crate::vo::x`. Logos antigos em `assets/vo/`. `src/vo/main_original.rs` é o `main.rs` antigo, só
  como referência (os diagnósticos dele viram subcomandos da CLI; depois ele é apagado).
- Ainda nada disso compila: o código veio de eframe 0.29 / windows 0.58 / edition 2021 e o TMS é
  eframe 0.38 / windows 0.101 / edition 2024 (API nova: `fn ui(&mut self, ui, frame)`,
  `egui::Panel::top`, `Frame::new()`, `CornerRadius`, `Margin` em i8, `StrokeKind` etc.). Use o
  código do TMS (`src/gui/`) como exemplo da API nova.

## Quem mexe em quê

| Agente | Arquivos dele |
|---|---|
| Layout | `src/gui/**`, `src/vo/app.rs`, `src/vo/charts.rs`, `src/vo/theme.rs`, `src/vo/backup/ui.rs`, `assets/**` |
| Otimização (backend) | `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/cli.rs`, `src/bin/**`, `src/vo/mod.rs` (novo), todos os outros de `src/vo/` e `src/vo/backup/` |
| Verificação | `tests/**` (arquivos novos), `docs/integracao/VERIFICACAO.md`, scripts no scratchpad |

Não edite arquivo de outro agente. Se precisar de algo dele, escreva no seu relatório
(`docs/integracao/LAYOUT.md`, `OTIMIZACAO.md` ou `VERIFICACAO.md`) com o que precisa e por quê.
Erros de compilação em arquivos de outro agente durante o porte são esperados: filtre pelos seus.
Os três usam a mesma pasta `target/`; o cargo espera a vez sozinho ("Blocking waiting for file lock").

## Contrato entre backend e interface

O backend expõe em `src/vo/mod.rs` (todos os módulos de `vo` são `pub`):

```rust
pub struct Runtime {
    pub cfg: config::Config,
    pub shared: Arc<Mutex<engine::Shared>>,
    pub tx: Sender<engine::Cmd>,
    pub backup_cfg: backup::config::Config,
    pub backup_shared: Arc<Mutex<backup::engine::Shared>>,
    pub backup_tx: Sender<backup::engine::Cmd>,
    pub preview: bool,
}
/// Carrega as configs e inicia os dois robôs (no preview, só carrega o histórico, como o main antigo).
pub fn start(preview: bool) -> Runtime;
/// Com a janela criada: guarda o ctx nos Shared, o hwnd, instala a bandeja e aplica o autostart (nada disso no preview).
pub fn attach_window(rt: &Runtime, ctx: &egui::Context, hwnd: isize);
/// Ao sair: fecha os navegadores dos dois robôs.
pub fn shutdown();
/// A bandeja pediu "Sair": ela mostra a janela e pede repaint; a interface encerra
/// (ou mostra a confirmação, se houver execução de MOS/PR) e zera o pedido.
pub static QUIT_REQUESTED: AtomicBool;
```

Os tipos de `engine`, `store`, `insight`, `config`, `backup::engine` e `backup::config` mantêm os
nomes e campos de hoje (a interface depende deles). Mudança neles: anote no relatório.

`src/main.rs`/`src/cli.rs` (backend) chamam `gui::run(base_dir, preview, hidden)` (interface).
`gui::run` cria o `vo::Runtime` com `vo::start(preview)`, pega o hwnd na criação da janela e chama
`vo::attach_window`; no fim, `vo::shutdown()`.

## Comportamento combinado

- Uma instância só. Se o `VOControl.exe` antigo estiver aberto, o robô de VOs espera (mesmo esquema do
  backup com o Backup Robot: estado "em espera" com aviso para fechar o antigo pela bandeja → Sair).
- Fechar a janela (X) esconde na bandeja; os robôs continuam. Bandeja → Sair encerra; se uma execução
  de MOS ou PR estiver rodando, mostra a janela com a confirmação de fechar que o TMS já tem.
- `--hidden` (autostart) abre só na bandeja. O autostart passa a apontar para o `tms_tool.exe`.
- Dados continuam onde estão: `%APPDATA%\VOControl`, `%LOCALAPPDATA%\VOControl`,
  `%APPDATA%\BackupRobot`, `%LOCALAPPDATA%\BackupRobot` e a pasta base do TMS.
- `--preview`: só a interface (sem robôs, bandeja, autostart, registro ou trava de instância), com o
  histórico real, para prints. Env `VOCONTROL_PREVIEW_PAGE` (painel|analises|backup|ajustes|mos|pr),
  `VOCONTROL_PREVIEW_VO`, `VOCONTROL_PREVIEW_BLOCKED`.
- Textos da interface em português do Brasil, no tom dos dois apps.

## Regras de segurança (valem para os três)

- Nada em sistema real: não rode verificação de VOs, login, export, upload ao OneBox, E2E, WSD, ISDP,
  emissão de PR nem e-mail/Outlook. O robô de VOs nunca clica em Approve/Reject/Transfer/Save/Cancel/
  Withdraw/Manually Close.
- Rode o app só com `--preview` ou em testes, e com `APPDATA`, `LOCALAPPDATA` e `TMS_BASE_DIR`
  apontando para cópias no scratchpad. Não grave no registro (Run, AppCompat) nem nas pastas reais.
- Não encerre processos que você não abriu: o usuário está usando o `VOControl.exe` e navegadores.
- Nada de serviços externos com dados do usuário (baixar crates do crates.io pode).
- Compilar: `export PATH="$HOME/.cargo/bin:$LOCALAPPDATA/winlibs/mingw64/bin:$PATH"` (toolchain gnu).
- Tela do usuário: 1920×1280 a 150% (o egui vê ~1280×805). Prints:
  `C:\Users\g50055554\AppData\Local\Temp\claude\s\935351867143\scratchpad\shot.ps1 -Exe <exe> -Out <png> -Wait N`
  (abre com `--preview`, tira o print e fecha).
