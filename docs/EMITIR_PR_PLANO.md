# Emitir PR no TIM Master Software: plano e estado da integração

Objetivo: trazer para cá as funções da ferramenta Python de emissão de PR
(o "automation-tool") e renomear o app para **TIM Master Software**
(a sigla TMS continua; o crate e os nomes dos .exe ficam `tms_tool`).

## Estado em 14/12/2026: implementado; falta a execução real no ISDP/WSD
- [x] `src/pr/`: `dus`, `base` (export do Rollout), `report` (PR Report + BOM), `template`, `history`,
  `xlsx` (edição do XML dentro do zip), `scripts`/`web` (navegador), `rollout` (ISDP), `wsd`, `mod` (6 etapas).
- [x] CLI: `pr run | check | bom | template | import-history`.
- [x] Interface: "TIM Master Software", abas "Agendamento de MOS" | "Emissão de PR" (`gui/pr_tab.rs`),
  confirmação antes de emitir, quadro das 6 etapas e janela de resultado (abrir pasta/Template/PR Report).
  Opções da aba salvas em `TMS_tool_state.json` (campos `tab` e `pr`).
- [x] Testes: 46 unitários (inclui o layout da janela inteira sem tela, com Segoe), 6 golden do MOS
  e 14 de integração em `tests/pr.rs` sobre arquivos reais. Template idêntico ao do Python
  (`tools/gen_pr_golden.py` e a execução real de 29/10). BOM: 56 já novos, 13 corrigidos, 5 fora do BOQ,
  com `vbaProject.bin` preservado (conferido também abrindo no Excel).
- [x] Etapa 4 = tratamento do PR Report com a lógica da macro `ProcessarWSD` (seção abaixo), conferida
  célula a célula contra a própria macro rodando no Excel (`tools/gen_macro_golden.py`).
- [x] Modo arquivo de ponta a ponta pela CLI (duas execuções no mesmo dia → `AAAAMMDD` e `.1`,
  importação dos dois históricos do Python sem duplicar).
- [ ] **Não testado no site**: export do ISDP (`rollout.rs`) e download do WSD (`wsd.rs`). Os seletores
  vieram do Python e precisam de uma execução real com poucas DUs, com o usuário acompanhando.
- [ ] Build release: fechar o `tms_tool.exe` aberto antes do `cargo build --release`.

Correções encontradas nos testes (além das do Python):
- `theme.rs`: degradê e borda dos cartões na mesma forma faziam o epaint desenhar a borda na malha com
  textura (borda escurecida na release; o build debug parava num `debug_assert`). Agora são duas formas.
- `state.rs`: o arquivo de estado com BOM (editado no Notepad/PowerShell) era ignorado.
- Export do Rollout tem `=SUBTOTAL` na linha 2 da coluna A; não vira DU (teste `subtotal_do_export_nao_vira_du`).

Revisão gráfica (14/12, testes `gui::app::tests` desenham a janela inteira sem tela, com Segoe, no
tamanho mínimo, padrão, grande e em 125%, procurando textos sobrepostos, botões cortados, textos
atravessando a coluna da esquerda e fundo de painel cobrindo borda de cartão):
- janela baixa: os botões Emitir PR / Export E2E / Adicionar Supplier sumiam atrás do log. O log
  agora cede espaço (`CENTRAL_MIN_H`) e a área de rolagem dele aceita encolher (com o mínimo
  padrão de 64 px o egui deixava a área central cobrir o topo do cartão do log em 125%);
- "Fluxo da emissão": em janela estreita os nomes das etapas se sobrepunham; agora ficam alternados
  em duas alturas (a origem de cada etapa vai na dica do quadro);
- MOS Plan: rótulos das datas sobrepostos e a mensagem "Informe DUs…" invadindo o cartão vizinho.
  O número de barras segue a largura (o resto vira "+N datas") e a mensagem quebra linha;
- barras de rolagem só apareciam com o mouse em cima (coluna da esquerda e blocos pareciam
  cortados): agora finas e sempre visíveis quando há mais conteúdo;
- campos de caminho: "largura − 40" passava 2 px e o egui alargava a coluna inteira (por isso o
  cartão Emissão de PR estava 8 px desalinhado). Novo `theme::path_field` (botão à direita, campo
  com o resto) nos dois cartões, com o caminho inteiro na dica.

## Visual "Modelo G · Profissional" (15/12/2026)
A interface segue a especificação `TIM_Master_Software_Modelo_G` (tela "Emissão de PR"; a aba de MOS
usa o mesmo esqueleto). Tokens de cor, fontes e componentes ficam em `gui/theme.rs`:
- barra superior de 52 px (logo TIM │ MASTER SOFTWARE em Open Sans 800, abas com sublinhado azul, logo
  Huawei), rodapé de 28 px com o estado da execução e três colunas 340 | flex | 380 com 16 px de espaço.
  Em janela estreita as laterais encolhem primeiro (até 300 | 300) para o fluxo de 6 etapas caber;
- fontes embutidas no .exe (`assets/fonts`, SIL OFL): Inter, JetBrains Mono e Open Sans ExtraBold.
  Os símbolos do log (✓ → ⏳) vêm do `seguisym.ttf` do Windows e depois das fontes do egui;
- logos novos em `assets/` (recortados, texto branco);
- PR: cada bloco tem a caixa "Importar DUs" (Importar ou Ctrl+Enter) e a tabela com lixeira. Só DUs de
  14 dígitos entram; repetidas e rejeitadas vão para o log. DU colada e não importada impede a emissão.
  O estado salvo continua com `du_text` (as DUs da tabela, uma por linha);
- "Base do Rollout" / "PR Report": campo vazio = baixar do ISDP / do WSD (no lugar dos botões de rádio);
- o cartão Status saiu: pasta/Chrome/BOQ/arquivos mostram "não encontrado" no próprio rótulo, e
  "Validar Planilhas" escreve o resto no log;
- "Limpar" (suppliers e DUs) pede confirmação; o "Limpar" do log apaga só o log;
- cores além do modelo: erro `#F85149` (sugerida no modelo) e aviso `#D29922`.

## Macro ProcessarWSD (MACRO_BOQ, Module1) na etapa 4
O que a macro faz no export do WSD (aba "PR Item"), recebendo o PR Report aberto:
1. lê os BOM Codes da 1ª aba da própria MACRO_BOQ (`Sheets(1)` = "Sumary", coluna C);
2. OC (coluna A) com **algum** Activity Code (coluna C) fora dessa lista, exceto `10001`, é excluída
   inteira (todas as linhas da OC; código vazio também reprova);
3. coluna A fica com os 7 últimos caracteres (tira o prefixo `FB2026` da busca);
4. Service Product Code (coluna J) `9222155` → `9999900`.

Como ficou no `report::treat` (etapa 4, também `tms_tool_cli pr bom [--dry-run] [--no-boq]`):
- primeiro a troca OLD→NEW (a macro não troca: excluiria OCs com código antigo que tem novo); um
  código que já é New CODE fica como está, como no Python (ex.: um código pode ser New CODE do Unified MBB
  e OLD do Unified FBB);
- depois as regras da macro, numa só regravação da aba (macros, comentário e demais abas intactos;
  a exclusão recusa a aba se houver mesclagem, filtro, validação, hyperlink, tabela ou fórmula);
- DUs do plano cuja OC saiu do PR Report ficam fora do Template e do histórico, com aviso; se nenhuma
  sobrar, a emissão para;
- diferenças intencionais: o prefixo é tirado pelo nome (a regra dos 7 caracteres cortaria uma OC de
  8 dígitos; quando ela é usada sem o prefixo, sai um aviso); espaços e tabulações em volta dos
  códigos são ignorados (o `Trim` do VBA só tira espaços); não depende da ordem das abas do BOQ;
- sem BOQ: só as colunas A e J; nenhuma OC é excluída.

No PR Report real de 29/10: uma OC sai (6 linhas, com um código que não está no BOQ), 74 → 68
linhas, 10 trocas OLD→NEW nas linhas que ficam (13 no arquivo todo), 4 linhas com 10001, 9 trocas na
coluna J; a DU dessa OC sai do Template.

Correção junto: com `FB2026`, a coluna A vinha "FB2026" + OC (ex.: "FB20261000004") e a conferência da etapa 3 lia a OC
"20261000004" (todas as OCs pareceriam ausentes do PR Report).

## Ambiente
- O cargo está em `%USERPROFILE%\.cargo\bin` (fora do PATH do bash): `export PATH="$HOME/.cargo/bin:$PATH"`.
- Se o `tms_tool.exe` estiver aberto, `cargo build --release` falha com "Access is denied". Usar debug ou fechar o app.
- Python com pandas 3.0.5 e openpyxl 3.1.5: o `python` do PATH. Serve para gerar o golden de paridade.

## Decisões já tomadas pelo usuário
- BOQ: usar `Documents\TIM\Item BOQ\MACRO_BOQ_Brazil 2026-2029 MBB FBB frame biddingV1 with new bom codeV1.xlsm`.
- Pasta de saída das PRs: fora da pasta do .exe, em local ainda **não informado**. A tela deve exigir a escolha, sem caminho padrão.

## Desenho proposto
Módulo novo `src/pr/`:
- `dus.rs`: DUs (14 dígitos, sem duplicatas) e OCs (só dígitos, 6 ou mais).
  - O mesmo supplier em dois blocos tem as DUs **somadas** (no Python, as do bloco anterior eram descartadas).
  - Uma DU em dois suppliers é **erro na validação** (no Python, ficava o último supplier sem aviso).
- `rollout.rs`: export do ISDP (`isdp-br.huawei.com`).
  - Reaproveita `isdp::ensure_project` e `isdp::search`, que hoje são privados e passam a `pub(crate)`.
  - Fluxo da tela: `#btnExportExcel_` → Export → "Export Query" (nova aba) → Search até o link .xlsx/.xlsm aparecer na linha 1 → download.
  - Proteção contra export antigo: conferir se o arquivo baixado contém as DUs pedidas. Se não contiver, descartar aquele nome e esperar outro.
  - Busca das DUs (15/12, erro relatado pelo usuário: a busca saía com menos DUs): o texto é colado de uma vez
    (Input.insertText, como o `fill` do Python) em vez de digitado tecla por tecla, e o Enter só é dado depois
    de conferir que todas as DUs estão no campo. Campo com `maxlength` menor que o texto: preenchido direto
    (setter). Se ainda faltar DU, a emissão para com erro. Vale também para o passo ISDP do MOS.
- `wsd.rs`: novo `Target` para `mbbbr.huawei.com`, seguindo o `get_base_wsd.py` da ferramenta Python.
  - Idioma em inglês → funil da coluna col_6 → textarea "Multiple sites are separated" → Fuzzy
    (`data-auto-id="FUZZY"`, pedido de 15/12; antes era Exact) → Confirm. A busca Fuzzy pode trazer
    sites parecidos: a etapa 3 avisa quando algum Site Name do PR Item não é exatamente um termo buscado.
    Antes do Confirm, confere que todas as OCs continuam no filtro (preenche de novo uma vez se faltar).
  - Depois: checkbox col_3 → Download Report → PR Report → espera "PAUSE" sumir → linha `rowIndex-0` com SUCCESS → `.operate_download_abled`.
  - Linha do download (15/12, o programa ficava esperando sem clicar): `tr.vxe-body--row.rowIndex-0` com a célula
    `span.vxe-cell--label` igual ao usuário W3, e não a primeira `rowIndex-0` da página (a tabela de sites também tem uma).
    As cópias da linha (colunas fixas da vxe-table) são juntadas pelo `rowid` e o clique vai no ícone visível; se o
    download não começa em 20 s, clica no item "Download" em volta e depois no ícone de novo. Linha com horário de
    antes do pedido (mais de 5 min) é relatório anterior: espera o novo.
  - Prefixo FB2026 só na busca. A docstring do Python diz que o prefixo é removido do arquivo, mas isso não estava implementado.
- `bom.rs`: lê a aba "Summary" do BOQ (C = New CODE, D = OLD BOM CODE) e a coluna C da aba "PR Item" do PR Report.
  - Corrige trocando o valor direto no XML de dentro do zip (crate `zip`) e copiando todo o resto byte a byte. Assim `vbaProject.bin` e os estilos são preservados.
  - Células com fórmula não são alteradas; só geram aviso.
- `template.rs`: `Template WSD.xlsx` com rust_xlsxwriter, mesmo layout do Python.
  - WARNING em H1:L1, "ALWAYS ISSUE A PR DU BY DU" em H2, cabeçalho vermelho na linha 4, dados a partir da linha 5.
  - Colunas: Requestor, UF, DU, Site Name, Contract, Supplier, OC, Remark.
- `history.rs`: `historico_submissoes.xlsx` na raiz da pasta de saída (linhas novas acrescentadas no XML, sem regravar o arquivo).
  - Comando para importar os históricos antigos do Python (a pasta `PR PO WSD` da ferramenta e a do `dist`).
- `mod.rs`: orquestração em etapas `[k/6]` (Rollout → OCs → WSD → BOM → Template → Histórico).
  - Pasta `AAAAMMDD[.n]` igual à do Python, com `Resumo.txt` (DUs sem correspondência, BOM corrigidos ou não encontrados).
  - **Modo manual**: usar um export do Rollout ou um PR Report já baixados, para trabalhar sem o site e para testar offline.

Interface (`gui/app.rs`):
- Título "TIM Master Software" e seletor de abas no cabeçalho: "Agendamento de MOS" | "Emissão de PR".
- Login W3, Chrome, headless e log ficam compartilhados entre as abas. Só uma execução por vez, porque as duas usam o mesmo perfil do Chrome.
- `parse_step` passa a aceitar `[k/n]` para qualquer n.
- Aba PR:
  - Pasta de saída obrigatória, BOQ e requester (padrão = usuário W3).
  - Projeto WL (56A0NSV) ou MW (56A0R8B) e opção FB2026.
  - Blocos de supplier (lista = Supplier_Full do Contatos_MOS; reserva = lista do Python) com validação ao vivo.
  - Cartão de resultado com os botões "Abrir pasta" e "Abrir Template".

CLI: subcomandos `pr run`, `pr template`, `pr bom` e `pr import-history`, para testar cada parte sozinha.

## Ordem de implementação
1. `pr/dus.rs`, `template.rs`, `history.rs`, `bom.rs`, com testes unitários e golden contra o Python. Sem navegador.
2. Modo manual completo pela CLI, testado com arquivos reais.
3. `rollout.rs` (ISDP) e `wsd.rs`. Os seletores precisam ser validados no site real com o `probe`.
4. Aba na interface e renomeação.
5. Teste final: `cargo test`, `cargo clippy` e uma execução real com poucas DUs (pedir confirmação ao usuário antes, porque age nos sites com a conta dele).

## Dados para testes (locais, não versionar: dados de negócio)
- Exports do Rollout (abas PlanFileName, Site Rollout Plan, Enum, Subcontractor) baixados do ISDP.
- PR Report real (.xlsm com macros) de uma execução do Python.
- Template gerado pelo Python, para comparar: o mesmo diretório, `Template WSD.xlsx`.
- Copiados para `tests/fixtures/pr/` (ignorado pelo .gitignore), junto com `boq.xlsm`, os dois históricos e o
  `expected.json` (OCs, DUs e códigos desses arquivos que os testes conferem).
- `python -I -X utf8 tools/gen_pr_golden.py <pasta do automation-tool>` gera `template_case.json` e `template_python_case.xlsx`.
