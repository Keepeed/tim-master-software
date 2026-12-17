# Layout: Controle de VOs e Backup dentro do TIM Master Software

Estado: **pronto para revisão**. O crate compila (`cargo build --bin tms_tool`, debug); capturas abaixo.

Arquivos deste agente: `src/gui/**`, `src/vo/app.rs`, `src/vo/charts.rs`, `src/vo/theme.rs`,
`src/vo/backup/ui.rs`, `assets/**`.

## Navegação

Uma barra superior só, a do TMS (logo TIM │ MASTER SOFTWARE … logo Huawei), com quatro abas:

**Agendamento de MOS · Emissão de PR · Controle de VOs · Backup**

- MOS e PR continuam exatamente como eram (três colunas: configuração | aba | log).
- Controle de VOs e Backup usam a largura inteira. Logo abaixo da barra superior fica uma
  **barra secundária** (32 px + 14 de espaço) igual nas duas abas:
  - à esquerda, as páginas da aba num controle segmentado:
    - Controle de VOs: **Painel | Análises | Ajustes**;
    - Backup: **Painel do backup | Ajustes**;
  - à direita, a **situação do robô** (ícone + texto; clicar abre os Ajustes, onde está a
    atividade) e a **ação principal** (VOs: "Verificar agora" / "Verificando…" / "Entrar no ISDP";
    Backup: "Fazer backup agora" / "Enviando…" / "Entrar no OneBox"). Assim a situação e a ação
    ficam sempre à vista em qualquer página das duas abas.
- **Ajustes** é a mesma página nas duas abas: três colunas (Controle de VOs | Backup no OneBox |
  Atividade dos dois robôs, juntas e em ordem de hora). Antes eram dois cards e dois logs em lugares
  diferentes; agora tudo que é configuração dos robôs fica num lugar só.
- Avisos nas abas da barra superior (com dica ao passar o mouse):
  - Controle de VOs: número de VOs abertas com você (pílula azul) e ícone de atenção quando a
    sessão do ISDP expirou, a última verificação falhou (vermelho) ou o VOControl antigo ainda está
    aberto (amarelo);
  - Backup: ícone de atenção quando o Backup Robot antigo está aberto (amarelo) ou há erro
    (sessão, planilha sumida, envio que falhou: vermelho);
  - MOS / PR: o ponto azul de "executando" do TMS, como antes.
- Rodapé: à esquerda o estado da execução de MOS/PR (como antes; numa aba de VOs ele diz qual
  execução está rodando); à direita "TIM Master Software v… · Criado por Gabriel Vicente Bonatto | g50055554".

## Visual único

As telas de VOs usam os tokens, fontes e componentes do TMS (Modelo G, `src/gui/theme.rs`):
cards `BG_CARD` com borda `BORDER_CARD` e raio 8, campos 32 px, Inter 400/500/600/700,
JetBrains Mono para números/códigos, rótulos de seção em maiúsculas espaçadas, botões
Default/Primary/Danger, log em `BG_LOG`. O `src/vo/theme.rs` virou só apelidos dos tokens do TMS
(`ACCENT_DEEP`, `ACCENT`, `ACCENT_INK`, `PENDING`, `OK`, `ERR`, que o backend usava) e as três cores das séries.

Componentes novos em `src/gui/theme.rs` (usados por VOs e disponíveis para o resto):
`segmented` (+ `Segment`, `SEGMENTED_H`), `switch`, `icon`, `icon_text_button`, `link`, `tag_icon`,
`card_frame`, `card_ui`, `modal_frame/title/body/button` (antes privados em `gui/app.rs`),
tokens `SELECTED_BG`, `ROW_HOVER`, `ACCENT_DEEP`, `BORDER_HOVER` (agora público).

Densidade: nada do Controle de VOs foi tirado (quadro do fluxo com atrasos e carga por etapa,
filtros com contagem, busca, marcação múltipla e exclusão, detalhe da VO com etapas, resultado,
dados e histórico do ISDP, todas as análises, planilhas do backup com menu, destino próprio,
remoção, banner de "em espera"). Linhas da tabela com 40 px e cabeçalho em faixa, como no TMS.

### Ícones

Um jeito só em tudo: a **fonte de ícones do Windows** (Segoe Fluent Icons, `SegoeIcons.ttf`; na
falta dela, Segoe MDL2 Assets, `segmdl2.ttf`), carregada de `%WINDIR%\Fonts` na família `icons`.
`theme::Icon` lista os glifos usados (pasta, lixeira, fechar, check, atenção, erro, info, bandeira,
pausar, retomar, baixar, enviar, abrir, copiar, documento, mais, sincronizar, relógio, link, seta,
busca). Se a fonte não existir, cada ícone cai num caractere Unicode equivalente. Os ícones
desenhados à mão do TMS (pasta, lixeira, fechar) passaram para os glifos, para ficar igual.

### Cores de situação

Situação usa sempre as cores fixas do TMS (`SUCCESS` #3FB950, `WARNING` #D29922, `ERROR` #F85149,
`ACCENT` para "trabalhando") **e sempre com ícone + texto**, nunca só a cor (o validador mostra que
verde × amarelo se confundem para daltônicos, ΔE 5,1 protan, então a cor nunca carrega o
significado sozinha).

### Paleta dos gráficos (Análises)

Três séries: Concluídas `#00A888`, Abertas `#2F81F7` (o `ACCENT` do TMS), Canceladas `#E76624`.
Validada contra a superfície dos cards do TMS (`BG_CARD` #0F1626):

```
node validate_palette.js "#00A888,#2F81F7,#E76624" --mode dark --surface "#0F1626" --pairs all
```

Resultado: **ALL CHECKS PASS** (saída 0). Luminosidade das três dentro da faixa 0,48–0,70; croma ≥ 0,10;
pior par para daltonismo (todos os pares) #E76624 × #00A888, ΔE 12,8 (deutan); pior par em visão
normal #2F81F7 × #00A888, ΔE 22,5; contraste com o card ≥ 3:1 nas três. (A cor antiga das
abertas, #1E9BFF, também passava — ΔE 19,5 —, mas trocar pelo azul do TMS deixa um azul só no app.)

O conjunto de situação (#3FB950, #D29922, #F85149) como paleta de séries **não passa** (#D29922
fora da faixa de luminosidade; #D29922 × #3FB950 ΔE 5,1 protan) — por isso ele não é usado como
série de gráfico, só para situação, com ícone + texto.

## Desempenho

- `insight::compute(Period::All)` e os números do painel ficam em cache (`Derived`), com chave
  (ponteiro do `Arc` das VOs publicado pelo robô, geração das VOs excluídas na hora, SLAs, minuto).
  Só recalcula quando o robô publica uma lista nova, um SLA muda, uma VO é excluída ou vira o minuto.
- A lista filtrada da tabela também (`ListCache`: + filtro e busca), e as Análises de 30/90 dias
  (`period_cache`).
- Nada de clonar o vetor de VOs por quadro: a interface guarda o mesmo `Arc` do robô.
- A tabela desenha só as linhas visíveis (`show_rows`).
- Repaint: 1 s nas abas de VOs/Backup (contagens regressivas); os robôs pedem repaint quando mudam algo.

## Janela, bandeja e prévia (`gui::run(base_dir, preview, hidden)`)

- `vo::start(preview)` antes da janela; na criação, `vo::hwnd_of(cc)`, barra de título nas cores da
  barra do app (`vo::sys::caption_colors`), `vo::attach_window`; `vo::shutdown()` depois que o
  `run_native` volta. DX12 do TMS mantido.
- `hidden` (já decidido pelo `main`): a janela nasce invisível; a bandeja mostra.
- X: esconde na bandeja (os robôs continuam) e grava o estado da tela. No `--preview` o X fecha.
- Bandeja → Sair (`vo::QUIT_REQUESTED`): fecha; se houver execução de MOS/PR, mostra antes a
  confirmação do TMS ("Sair mesmo assim" / "Continuar executando").
- `--preview`: MOS/PR/Testar Login não executam (aviso "Prévia: nada é executado nesta janela"),
  nada é gravado (estado do TMS, credenciais, config de VOs e do backup, autostart), nenhum comando
  vai aos robôs e os botões de ação dos robôs ficam desligados.
- Páginas da prévia: `VOCONTROL_PREVIEW_PAGE` = `mos`, `pr`, `painel`, `analises`, `ajustes`,
  `backup`, `backup-ajustes`; `VOCONTROL_PREVIEW_VO` abre uma VO; `VOCONTROL_PREVIEW_CONFIRM`
  (lista com vírgulas) abre a confirmação de exclusão; `VOCONTROL_PREVIEW_SCROLL` (px) desce as
  áreas que rolam; `VOCONTROL_PREVIEW_BLOCKED` liga os dois "em espera".

## Capturas

`tms_tool.exe --preview` (debug), janela maximizada na tela do usuário (1920×1280 a 150%, o egui vê
~1280×805), com `APPDATA`, `LOCALAPPDATA` e `TMS_BASE_DIR` em
`C:\Users\g50055554\AppData\Local\Temp\claude\s\935351867143\scratchpad\prev\` (cópias dos dados reais).
Script: `...\scratchpad\layout\shots.ps1` (usa o `shot.ps1`). Pasta das capturas:
`C:\Users\g50055554\AppData\Local\Temp\claude\s\935351867143\scratchpad\layout\shots\`

| Arquivo | Página |
|---|---|
| `painel.png` | Controle de VOs → Painel (filtro "Com você") |
| `painel_vo.png` | Painel com o detalhe de uma VO aberta (`VOCONTROL_PREVIEW_VO=262311`) |
| `analises.png`, `analises_baixo.png` | Análises, topo e rolada até o fim (`VOCONTROL_PREVIEW_SCROLL=5000`) |
| `ajustes.png`, `backup_ajustes.png` | Ajustes pelas duas abas |
| `backup.png` | Backup → Painel do backup |
| `bloqueado.png` | `VOCONTROL_PREVIEW_BLOCKED=1`: avisos nas abas, banner e situação "Em espera" |
| `mos.png`, `pr.png` | Agendamento de MOS e Emissão de PR (sem mudança de layout) |

Referência do app original (VOControl.exe --preview): `...\scratchpad\layout\orig\` (`painel`, `analises`,
`backup`, `ajustes`, `painel_vo`).

Corrigido nesta rodada de capturas: linha "quem" do quadro do fluxo sobre a barra de carga (nó com
86 px e a barra abaixo do nome); título do card de situação do backup longe do ícone; ícone de pausar
(na Segoe Fluent é só contorno e parecia duas caixas vazias: pausar e retomar agora são desenhados
cheios); colisão de id dos dois seletores Edge/Chrome nos Ajustes (aviso vermelho do egui em debug).
Os balões de dica que aparecem em algumas capturas são do ponteiro do mouse parado sobre a janela.

Observação: no build debug a primeira imagem às vezes demora mais de 5 s (as capturas com espera
de 5 s podem sair pretas; com 10 s saem certas).

## Pendências e pedidos a outros agentes

- **Testes de layout (`src/gui/app.rs`, módulo `tests`)**: continuam cobrindo MOS/PR (o `TmsApp`
  dos testes não tem as telas de VOs: `vo: None`, as abas Controle de VOs/Backup nem aparecem).
  Não rodei `cargo test` nesta rodada (pedido de não recompilar à toa); falta um teste igual para
  as páginas de VOs com dados sintéticos.
- **Verificação**: conferir manualmente fora do preview, em máquina de teste, o X → bandeja,
  "Sair" da bandeja com e sem execução de MOS/PR, e `--hidden`.
- **`assets/vo/`** (logos antigos do VOControl): nada em `src/` usa mais; pode ser apagado.
- Avisos de compilação restantes nos meus arquivos: nenhum.
