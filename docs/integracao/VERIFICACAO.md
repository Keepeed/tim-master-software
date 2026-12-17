# Verificação da integração (Controle de VOs + Backup dentro do TMS)

Estado: **fase 1 concluída** (inventário, baselines dos originais e testes de regressão) e **fase 2 feita** em 17/12 por volta das 14:20.
Os resultados estão em §6: nenhuma regressão de números ou de lógica; uma falha de interface (ID repetido nos Ajustes).

Legenda de "como verificar":

- **[P]** captura no `--preview`, com `APPDATA`/`LOCALAPPDATA`/`TMS_BASE_DIR` apontando para cópias no scratchpad. As variáveis de ambiente são `VOCONTROL_PREVIEW_PAGE` = `painel|analises|backup|ajustes|mos|pr`, `VOCONTROL_PREVIEW_VO=<nº>`, `VOCONTROL_PREVIEW_BLOCKED=1` e `VOCONTROL_PREVIEW_CONFIRM=1`.
- **[T]** teste automático (`cargo test`). Os testes novos estão em `tests/vo_logic.rs`.
- **[C]** CLI só com arquivos locais em pasta de scratch.
- **[I]** inspeção de código.
- **[M]** manual (usuário). Toca sistema real (ISDP, E2E, WSD, OneBox, Outlook), registro, bandeja ou área de transferência, e não pode ser feito pelos agentes.

## 1. Baselines dos originais

Pasta: `C:\Users\g50055554\AppData\Local\Temp\claude\s\935351867143\scratchpad\verificacao\baseline\`

| O quê | Arquivo |
|---|---|
| Capturas do VOControl original (`--preview`, 1942×1230, tela 150%) | `vo-orig\painel.png`, `analises.png`, `backup.png`, `backup-bloqueado.png` (`VOCONTROL_PREVIEW_BLOCKED=1`), `ajustes.png`, `vo-262311-comvoce.png` e `vo-256164-concluida.png` (`VOCONTROL_PREVIEW_VO`) |
| Capturas do TMS `main` (sem argumentos, `TMS_BASE_DIR` vazio) | **Não capturadas.** O build do `main` caiu duas vezes: disco C: cheio e rustc com STATUS_STACK_BUFFER_OVERRUN / 0xc000026b. O script `shot_tms_orig.ps1` está pronto. As abas MOS/PR foram checadas pelos testes de layout do próprio TMS (§6). |
| `cargo test` do TMS `main` | `tms-main-cargo-test.txt`: lib 54 ok + 2 ignorados; `golden.rs` 6 ok; `pr.rs` 14 ok; exit 0. |
| `cargo test` da lógica de VOs original (testes unitários de `store`/`insight`) | `vo-orig-cargo-test.txt` |
| `VOControl.exe --parse` original nas cópias dos 3 exports | `parse-orig.txt`. Depende da hora: o SLA usa "agora". |
| Golden determinístico, gerado pelos testes novos compilados contra o código **original** | `golden-vo\historico.txt` (histórico real, 359 linhas) e `golden-vo\exports.txt` (3 exports reais, 208 linhas) |
| Entradas (cópias) | `input\historico.json` (150 VOs), `input\vocontrol-config.json`, `input\backuprobot-config.json`, `input\exports\*.xlsx`. `fixtures-vo\` tem as mesmas, no formato que os testes leem. |

Os mesmos fixtures e goldens também foram copiados para `tests/fixtures/vo/` e `tests/golden/vo/` do repositório. As duas pastas estão no `.gitignore`, e são dados do usuário: **nunca commitar**. Com elas presentes, `cargo test --test vo_logic` compara o código portado com o original. Sem elas, os dois testes de dados reais só avisam e passam.

Scripts (scratchpad `verificacao\`):

- `shots_vo_orig.ps1`: capturas do original, isoladas em `iso\`.
- `shot_tms_orig.ps1`: abre o `tms_tool.exe` sem argumentos, com APPDATA/LOCALAPPDATA/`TMS_BASE_DIR` no scratch, e encerra só o processo que abriu.
- `..\shot.ps1`: captura genérica no `--preview`.

O código-fonte do `main` (worktree) e os builds de verificação ficam em `D:\build-cache\verificacao\`:

- `tms-main\`: worktree do `main`;
- `vo-orig\`: cópia do `src` do VOChange;
- `vo-shim\`: compila o código original como crate `tms_tool` para validar os testes novos;
- `target\`.

### 1.1 Números de referência (histórico de 150 VOs, "agora" = última verificação)

Painel:

| | |
|---|---|
| Com você | 1 |
| Abertas | 10 |
| Atrasadas | 8 |
| Finalizadas | 140 |
| Acima do SLA total | nenhuma (sem faixa de aviso) |

Faixa do fluxo:

| Etapa | VOs | Atrasadas | Rótulo |
|---|---|---|---|
| Nível 1 | 1 | 1 | PCM |
| Nível 2 | 9 | 7 | PM |
| Nível 3 | 0 | | TD |
| Nível 4 | 0 | | Marcos Souza |
| Nível 5 | 0 | | Flavio Carneiro |
| Nível 6 | 0 | | Flavio Carneiro |
| Emissão de PR | 0 | | PR Specialist |
| Geração de PO | 0 | | iBuy |
| Concluídas | 77 | | últimos 30 dias |

Na tabela (filtro Com você) há uma linha: 262311, SR-CTLL34, SIMPROTEL, N1 PCM, 2 d 20 h (atrasada), 2 d.

Análises, período "Todo o histórico":

- 150 VOs: 10 em andamento, 89 concluídas (59%), 51 canceladas (34%).
- Da submissão à PO: 6,9 d (mediana de 597192 s).
- Concluídas no SLA: 100% (89 de 89 em até 20 dias).
- Sua resposta: 19 h (mediana de 68331 s), em 179 decisões.
- SLA das abertas: No prazo 2, Perto 0, Atrasadas 8.
- Histograma (dias): 0–5 = 13, 5–10 = 68, 10–15 = 7, 15–20 = 1. "SLA 20 d · 0 acima".

Etapas:

| Etapa | Mediana | Decisões | Devoluções | Abertas | Atrasadas |
|---|---|---|---|---|---|
| N1 PCM | 19 h (67888 s) | 181 | 9 | 1 | 1 |
| N2 PM | 26 h (92090 s) | 137 | 20 | 9 | 7 |

Subcontratadas:

| Subcontratada | VOs | Mediana | No SLA |
|---|---|---|---|
| SIMPROTEL | 61 | 7,3 d | 100% |
| Alliance Services Plus | 49 | 7,4 d | 100% |

Os períodos de 90 e 30 dias estão em `golden-vo\historico.txt`. Nos 30 dias: n = 116, counts [58, 10, 48].

Detalhe da VO 262311 (aberta):

- Stepper em N1.
- AGORA: "Aprovação nível 1 · PCM", "2 d 20 h · passou do SLA de 24 h", "2 d de 20 dias".

Detalhe da VO 256164 (concluída):

- Stepper completo: N1 em 04/11, N2 em 06/11, N3 a Fim em 09/11.
- RESULTADO: "Concluída em 09/11/2026 21:30", "13 d 4 h · dentro dos 20 dias", "Você: Agreed em 04/11/2026 16:08 (levou 5 h 7 min)".

Backup (1 planilha):

- "Backup em dia", próximo em 36:44.
- `OnlyVOsResume_GBB_Ultimate_Version.xlsm`, "A cada 1 h", "Enviada 11/12 14:26".
- Blocos 1/0/0.
- Linha do log: "Prévia: o backup não roda nesta janela."

Backup bloqueado (`VOCONTROL_PREVIEW_BLOCKED=1`):

- Faixa: "O Backup Robot separado ainda está aberto. Feche-o pela bandeja (clique direito no ícone dele → Sair)…".
- Cartão: "Backup em espera" / "Feche o Backup Robot separado".
- Ponto amarelo na aba Backup e "⚠ Backup em espera" no topo.

Ajustes:

- 15 min, Edge, SLA 24 h / 2 dias / 20 dias.
- Notificações, iniciar com o Windows e apagar exports: ligados.

`--parse` com os 3 exports:

- 3 + 5 linhas da fila (3 + 2 novas).
- 100 linhas de "Managed by Me" (100 novas).
- Offset do log: 8 h; offset local: −3 h.

## 2. Testes de regressão escritos

`tests/vo_logic.rs` tem 39 testes e usa só a API pública: `tms_tool::vo::{store, insight, xlsx, config, backup::config}`.

- Os dados são sintéticos. `APPDATA` e `LOCALAPPDATA` apontam para uma pasta temporária, então os testes nunca tocam nas pastas reais.
- Foram validados compilando o código **original** do VOChange como `tms_tool` (`D:\build-cache\verificacao\vo-shim`): **39/39 passam**.
- Também passam os 6 testes unitários originais (`store`/`insight`).

| Grupo | Testes |
|---|---|
| Config VO: padrões, listas, rótulos, JSON parcial, chaves gravadas, portal vazio, caminhos (`VOControl` em APPDATA/LOCALAPPDATA, `.session`), gravação atômica, arquivo estragado | `config_vo_*` (6) |
| Histórico em disco: `historico.bak.json`, `try_load` com arquivo estragado, JSON antigo sem campos novos | `historico_carrega_e_grava_com_copia_de_seguranca`, `historico_json_antigo_completa_com_padroes` |
| Config do backup: padrões, formato do Backup Robot, `url_for`, `next_id`, seletores (o próprio vem primeiro, sem duplicar), caminhos (`BackupRobot`, `staging\<id>`), rótulos, load/save | `backup_*` (5) |
| Pessoas e textos: `Me` por nome/matrícula, `parse_ops` com vírgulas no comentário, rótulos de status/nível, status finais, `handler_short`, busca, `my_response` | 5 testes |
| Etapas: `Stage::of`/`pos`/`name`/`short`, `FLOW`, `level_of_op`, `Outcome` | `etapas_pela_situacao_no_isdp` |
| SLA: limites 75% e 100%, com você 24 h, total desde o **primeiro** Submit, "pior" entre etapa e total, finalizadas | `sla_*` (3), `inicio_da_etapa_e_primeira_submissao` |
| Regras do histórico (merge) | `fila_de_aprovacao_sempre_entra`, `historico_so_entra_vo_que_passou_pelo_usuario`, `consulta_por_numero_so_atualiza_vo_conhecida`, `excluidas_nao_voltam_salvo_pela_fila`, `campos_descritivos_so_mudam_com_valor`, `log_de_operacoes_e_fuso_do_isdp`, `finalizada_e_reaberta`, `aviso_de_atraso_volta_so_com_nova_etapa`, `limpeza_fila_e_vos_para_atualizar` |
| Análises em fixture fixo de 4 VOs | `analises_medianas_por_etapa`, `analises_periodo_e_meses`, `passagens_pelas_etapas` |
| Export `.xlsx` sintético (`rust_xlsxwriter`): números inteiros sem `.0`, coluna sem cabeçalho, linha sem número, só a 1ª planilha, erros em português | `leitura_do_export_xlsx` |
| CSV (BOM, `;`, aspas, 30 colunas, "Sim/Não", vírgula decimal) | `csv_para_o_excel` |
| Dados reais vs. original (golden); pulam com aviso sem os arquivos | `historico_real_igual_ao_original`, `exports_reais_iguais_ao_original` |

O que o grupo de merge cobre:

- a fila sempre entra;
- o History só entra se o usuário estiver nos responsáveis ou no log (por nome ou matrícula);
- a consulta por número só atualiza VOs conhecidas;
- as excluídas só voltam pela fila;
- os campos vazios não apagam valores;
- colunas alternativas são aceitas (`Quantity`, `PR No.`, `PO No.`);
- o log só é trocado por um mais longo;
- o fuso é aprendido pelo Submit (padrão China, +8 h);
- `done_at` é zerado ao reabrir;
- `late_alerted` volta a zero ao mudar de nível ou chegar na fila;
- `prune_unrelated`, `close_queue` e `stale_open` (ordem).

O fixture fixo das Análises fixa:

- as medianas por etapa (mediana par = média dos dois do meio), as devoluções e o papel/aprovador;
- a PR sem "emitida" no log conta até a conclusão;
- as subcontratadas e sua ordem, os motivos e os itens;
- o histograma em faixas de SLA/4, os baldes semanais e mensais;
- o período de 30 dias (as abertas agora contam sempre) e o caso vazio.

Variáveis dos testes de dados reais:

- `VOCONTROL_TEST_FIXTURES` (padrão `tests/fixtures/vo`);
- `VOCONTROL_TEST_GOLDEN` (padrão `tests/golden/vo`);
- `VOCONTROL_TEST_WRITE_GOLDEN=1` regrava o golden.

Numa diferença, o teste mostra a primeira linha diferente e grava a saída atual em `%TEMP%\tms_vo_golden_atual\`.

Dependências: `rust_xlsxwriter` (já em `[dependencies]`) e `tempfile` (já em `[dev-dependencies]`). Não há pedido de mudança no `Cargo.toml`.

## 3. Inventário de funcionalidades

### 3.1 Controle de VOs: janela, navegação e painel

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| V1 | Páginas Painel / Análises / Backup / Ajustes | Troca de página sem perder a seleção. No preview, `VOCONTROL_PREVIEW_PAGE` escolhe a página inicial. | [P] |
| V2 | Linha de status e botão principal | Mostra "✓ Atualizado HH:MM", "Verificando…" ou o erro. O botão é "Verificar agora", ou "Entrar no ISDP" quando falta login. Desabilitado no preview. | [P] [I] |
| V3 | Faixa "acima do SLA total" | Lista as abertas com SLA total estourado, da mais velha para a mais nova. Some quando não há nenhuma (caso da baseline). | [P] [T golden `acima_do_total`] |
| V4 | Faixa do fluxo | 9 cartões em 3 grupos: APROVAÇÕES NO ISDP (N1–N6), COMPRA (Emissão de PR, Geração de PO) e RESULTADO (Concluídas, "últimos 30 dias"). Cada cartão mostra a contagem, a 🏳 com as atrasadas, o papel (PCM/PM/TD) ou quem mais aprova, e a barra vermelha/azul. Tooltip. Clicar filtra a tabela pela etapa. | [P] [T golden `fluxo`] |
| V5 | Filtros com contagem | Com você / Abertas / Atrasadas / Finalizadas, mais o filtro de etapa. "Atrasada" = etapa **ou** total estourado. "Finalizadas" = concluídas + canceladas. | [P] [T golden `painel`] |
| V6 | Busca | Procura em nº, nome, site, DU, subcontratada, item e PR/PO, sem diferenciar maiúsculas. | [T `quem_esta_com_a_vo_e_busca`] [M] |
| V7 | Tabela | Colunas VO, Site (+ subcontratada em cinza), Etapa (chip N1… + papel), Na etapa (vermelho + 🏳 se atrasada) e Desde a submissão (+ barra do SLA total). Ordenação pelo cabeçalho. Em janela estreita, esconde colunas sem cortar texto. | [P] [I] |
| V8 | Seleção múltipla e cópia | Ctrl+clique marca várias. O botão direito abre "Copiar": nº, site, subcontratada, item, PR, PO, linha (com tab) e os nºs marcados. O aviso "Copiado: …" fica 1,8 s. | [M] [I] |
| V9 | Esc | Limpa a seleção, fecha o detalhe e cancela a confirmação aberta. | [M] |
| V10 | Detalhe da VO: cabeçalho e stepper | "VO nº", botão copiar e chip de status. Abaixo, site · subcontratada. O stepper N1…N6, PR, PO, Fim tem a data de cada passagem: vale a última aprovação do nível; devolução não conta; PR automática/manual; conclusão sem PR. | [P `VOCONTROL_PREVIEW_VO`] [T `passagens_pelas_etapas`] |
| V11 | Detalhe: AGORA / RESULTADO | Aberta: etapa · papel; tempo na etapa e SLA ("passou do SLA de 24 h"); total "x de 20 dias". Finalizada: "Concluída em …", duração total "dentro/acima dos N dias", e "Você: <ação> em … (levou …)" em verde/vermelho. | [P] [T `sla_*`, `sua_ultima_resposta`] |
| V12 | Detalhe: DADOS DA VO e HISTÓRICO NO ISDP | Nome, site, DU, subcontratada, item, quantidade, motivo, descrição, PR/PO. Linha do tempo do log com textos traduzidos (ex.: "A PR automática falhou; seguiu para emissão manual"). | [P] [I `describe`] |
| V13 | "Abrir no ISDP" e "Copiar dados da VO" | Abre o portal no navegador padrão; copia um resumo em texto. | [I] [M] (não abrir o ISDP) |
| V14 | Excluir VO | Confirmação (Esc cancela; preview com `VOCONTROL_PREVIEW_CONFIRM`). Remove do histórico e grava em `excluded`. Só volta se cair na fila "Change Approval" do usuário. | [P] [T `excluidas_nao_voltam_salvo_pela_fila`] [M] |
| V15 | Barra da marca | Arrastar move a janela; duplo clique maximiza ou restaura. Abre maximizada se a área de trabalho for menor que 1560×940. | [M] |

### 3.2 Controle de VOs: Análises

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| V16 | Período | "Últimos 30 dias" / "Últimos 90 dias" / "Todo o histórico", contados pela 1ª submissão. As abertas agora contam sempre. | [P] [T `analises_periodo_e_meses`] |
| V17 | Blocos do topo | Total; em andamento; Concluídas n (%); Canceladas n (%) ("Canceladas ou encerradas sem PO."); Da submissão à PO (mediana); Concluídas no SLA % (x de y em até N dias); Sua resposta (mediana · n decisões). Números em §1.1. | [P] [T golden] |
| V18 | Emissão de VOs | Barras empilhadas (concluídas / em andamento / canceladas) por semana (segunda-feira, até 26 semanas) ou por mês. Tooltip "Semana de …: N VOs". | [P] [T] |
| V19 | SLA | "ABERTAS AGORA · N NO FLUXO": No prazo / Perto do limite / Atrasadas, com "Ver as atrasadas no painel". Histograma "DURAÇÃO TOTAL DAS CONCLUÍDAS · DIAS DA 1ª SUBMISSÃO À PO" em 7 faixas de SLA/4; as faixas acima do SLA são marcadas. | [P] [T] |
| V20 | Etapas do fluxo | Por etapa: "Tempo mediano até a decisão" (tracejado = SLA da etapa), decisões, devoluções, "Abertas agora", "Atrasadas agora". Tooltip "Quem mais aprova". Clique leva ao painel filtrado. | [P] [T `analises_medianas_por_etapa`] |
| V21 | Por subcontratada | Total, mediana, % no SLA total e atrasadas agora. Clique leva ao painel; botão direito "Copiar nome da subcontratada". | [P] [T] [M] |
| V22 | Motivo da mudança / Itens mais pedidos | Top 7 com barras. Clique filtra; botão direito copia o texto. | [P] [T] |

### 3.3 Controle de VOs: Ajustes

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| V23 | VERIFICAÇÃO | Intervalo 15/30/60/120/240 ("15 min" … "4 h"), pausar, navegador Edge/Chrome, mostrar o navegador. A mudança vale na hora e grava `config.json`. | [P] [T `config_vo_*`] [M] |
| V24 | SLA | Com você: 4/8/12/24/48/72 h. Por etapa: 24/48/72/96/120/168 h ("2 dias" quando é múltiplo de 24 e ≥ 48). Total: 10/15/20/25/30/45 dias. Muda o painel e as Análises na hora. | [P] [T] |
| V25 | GERAL | Notificações; iniciar com o Windows (`sys::set_autostart`, no-op no preview); apagar exports baixados. | [P] [I] [M] |
| V26 | SESSÃO DO ISDP | Entrar / cancelar o login (navegador visível) e mostrar o usuário detectado. | [M] (sistema real) |
| V27 | Endereço do portal | Vazio usa o padrão (`PORTAL_URL`, projeto 56A0NSV). | [T `config_vo_portal_vazio_usa_o_padrao`] |
| V28 | DADOS | "Exportar CSV" abre um diálogo e grava CSV com BOM, `;` e 30 colunas. Também abre as pastas do histórico e do diagnóstico. | [T `csv_para_o_excel`] [M] (diálogo) |
| V29 | Atividade | Log do robô de VOs e do backup juntos, por hora, com "Limpar". No máximo 300 linhas por robô. | [P] [I] |
| V30 | Formato do `config.json` | Gravação atômica (`.tmp` + rename). Campos ausentes ficam no padrão; arquivo estragado vira o padrão. | [T] |

### 3.4 Robô de VOs (fundo)

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| V31 | Ciclo | 1ª verificação 20 s depois de abrir, depois a cada intervalo. Pausa pelos Ajustes ou pela bandeja. "Verificar agora" adianta. | [I] [M] |
| V32 | Uma verificação | Change Approval (fila), depois History (na 1ª vez, backfill de 5 páginas), depois coleta e apaga os exports, depois consulta por número as abertas que nenhum export trouxe (50 por consulta, até 4), depois limpa os exports velhos. Só leitura no ISDP. | [I] [M] |
| V33 | Regras do histórico | Ver §2 (grupo merge). Só ficam VOs que passaram pelo usuário. | [T] |
| V34 | Fuso do log | O log está no horário da China. O offset é aprendido pelo Submit vs. "VO Submitted On"; o padrão é +8 h. | [T `log_de_operacoes_e_fuso_do_isdp`] |
| V35 | Avisos do Windows | Novas VOs com você; login necessário; falha na verificação (uma vez); atraso por etapa (uma vez por etapa); SLA total estourado (uma vez por VO). Desligável. | [I] [M] |
| V36 | Erros e rede | Nova tentativa em até 15 min. Fora da rede ou VPN: mensagem própria. | [I] [M] |
| V37 | Botões proibidos | O robô nunca clica Approve/Reject/Transfer/Save/Cancel/Withdraw/Manually Close (`isdp::NEVER`). | [I] |
| V38 | Histórico em disco | `historico.json`, com a versão anterior em `historico.bak.json`. `prune_unrelated` roda ao abrir. | [T] |
| V39 | Diagnósticos | Original: `VOControl.exe --parse <xlsx…> [--me]`. No merge: `tms_tool vo parse …`. Os demais (`check-test`, `cleanup-exports`, `numbers-test`, `upload-test`) tocam sistema real e **não** devem ser rodados. `snapshot-test` é local. | [C] (`parse` com cópias) |

### 3.5 Sistema (bandeja, instância, autostart, sessão, caminhos)

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| S1 | Bandeja | Ícone com estado (normal / trabalhando / atenção / pausado); no merge, o logo da TIM com ponto. Tooltip até 120 caracteres: "VOs: …" e "Backup: …". Menu: Abrir / Verificar VOs agora / Fazer backup agora / Pausar verificações / Pausar backups / Sair. Clique esquerdo mostra a janela. | [M] [I] |
| S2 | Fechar = bandeja | O X esconde a janela e os robôs continuam. No preview, fecha de verdade. | [M] [I] |
| S3 | Sair | Original: fecha os navegadores e sai. Merge: liga `QUIT_REQUESTED`, mostra a janela e pede confirmação se MOS/PR estiver rodando; `vo::shutdown()` fecha os navegadores. | [M] [I] |
| S4 | `--hidden` | Inicia só na bandeja, e só se já houver usuário do ISDP na config. A 1ª execução abre a janela. | [I] [M] |
| S5 | Autostart | Original: Run `VOControl` = `"<exe>" --hidden`. Merge: Run `TIMMasterSoftware` e remove `VOControl` ao assumir. Backup Robot: remove o Run `BackupRobot` ao assumir. | [I] [M] (não gravar no registro) |
| S6 | Instância única | Original: mutex `Local\VOControl.SingleInstance`; a 2ª execução traz a janela pelo `window.hwnd`. Merge: `Local\TIMMasterSoftware.SingleInstance` + `tms_tool.hwnd`, só sem subcomando e fora do preview. | [M] [I] |
| S7 | Nome nas notificações (AUMID) | `HKCU\Software\Classes\AppUserModelId\Gabriel.VOControl` com o DisplayName. **O original grava isso também no `--preview`**; no merge deve ser no-op no preview. | [I] |
| S8 | Sessão do ISDP | Cookies `huawei.com` salvos com DPAPI em `<perfil>.session` e restaurados ao abrir o navegador. | [I] [M] |
| S9 | `__COMPAT_LAYER` | Removido do ambiente no começo do `main` e de cada navegador filho (correção do modo de compatibilidade que quebrava o login). | [I] |
| S10 | Navegadores dos robôs | Job "kill on close" (morrem com o app, até num crash); `close_stale(profile)` antes de abrir. | [I] |
| S11 | Caminhos | `%APPDATA%\VOControl\{config.json, historico.json}` e `%LOCALAPPDATA%\VOControl\{downloads, diagnostico, browser-profile-edge/chrome(.session)}`. `%APPDATA%\BackupRobot\config.json` e `%LOCALAPPDATA%\BackupRobot\{staging\<id>, browser-profile, state.json}`. O merge não muda nenhum. | [T `config_vo_caminhos`, `backup_caminhos_e_rotulos`] |

### 3.6 Backup de planilhas

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| B1 | Cartão de status | "Backup em dia" / "Backup em espera" / enviando / erro; contagem "Próximo backup"; barra; "Fazer backup agora"; pausar (⏸). Blocos Planilhas / Na fila / Enviadas. | [P] |
| B2 | Planilhas no backup | Nome, caminho, intervalo ("A cada 1 h"; 5/10/15/30/60/120/240) e situação ("✓ Enviada 11/12 14:26"). "Adicionar planilha" abre um diálogo. Menu ⋯: Fazer backup agora, Mostrar no Explorer, Definir destino próprio, Pausar/Retomar, Remover (com confirmação). | [P] [M] |
| B3 | Atividade do backup | Log com hora e "Limpar". No preview: "Prévia: o backup não roda nesta janela." | [P] |
| B4 | Espera pelo Backup Robot antigo | Tenta `Local\BackupRobot.SingleInstance` a cada 5 s. Enquanto não consegue: faixa amarela, cartão "Backup em espera / Feche o Backup Robot separado", ponto na aba e "⚠ Backup em espera" no topo. Ao assumir: log "O Backup Robot separado foi fechado…" e remove o Run `BackupRobot`. | [P `VOCONTROL_PREVIEW_BLOCKED=1`] [M] |
| B5 | Cópia e envio | Copia a planilha, inclusive um Excel aberto e não salvo. Pula se não mudou (mtime + hash, opção "pular sem mudança"). Agrupa por destino e envia ao OneBox. Em falha, nova tentativa em 5 min, com aviso uma vez. Guarda até 3 pendentes. | [I] [M] (OneBox real) |
| B6 | Ajustes "BACKUP NO ONEBOX" | Pasta padrão (URL), navegador, mostrar navegador, pular sem mudança, tempo limite (600 s) e seletor do botão de upload (o próprio vem antes dos embutidos). | [P] [T `backup_*`] |
| B7 | Formato dos arquivos | `config.json` do Backup Robot lido igual (campos opcionais com padrão; `enabled` padrão true). `state.json` e `staging`. | [T] |

### 3.7 TMS: aba Agendamento de MOS

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| T1 | Janela | "TIM Master Software", maximizada, mínimo 1240×640. Topo com o logo TIM, "MASTER SOFTWARE", as abas "Agendamento de MOS" / "Emissão de PR" (ponto azul se a outra estiver rodando) e o logo Huawei. Rodapé com status e versão. | [P] [T layout] |
| T2 | Cartão de configuração | Pasta do projeto, Chrome, Login W3 com "Testar Login", Usuário / Senha, "Lembrar usuário e senha", Headless, "Carregar Contatos", "Validar Planilhas". | [P] [M] (login real) |
| T3 | Opções MOS | "Export automático do E2E", "Atualizar ISDP (milestones + print)", situação de Contatos_MOS / Spazio. | [P] |
| T4 | Centro MOS | Gráfico "MOS Plan" + KPIs (com a mensagem de vazio). Blocos de Supplier: select, MW/WL, DUs em texto com validação ao vivo. "+ Adicionar Supplier"; "Limpar" (confirma "Limpar suppliers e DUs?"); "Export E2E e Gerar E-mail(s)". | [P] [T `aba_mos_*`] |
| T5 | Execução MOS | 7 etapas, com "Etapa N/7 — …" e log: export do E2E, tratamento, e-mails (Outlook) e ISDP (pede "Confirmar atualização no ISDP"). | [M] (sistema real); [C] `build-emails` com arquivos locais |

### 3.8 TMS: aba Emissão de PR

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| T6 | Fluxo da emissão | 6 etapas: Base do Rollout (ISDP), Conferindo a base e extraindo as OCs, PR Report (WSD), Tratando o PR Report (BOQ e macro ProcessarWSD), Gerando o Template WSD, Histórico e resumo. | [P] [M] |
| T7 | Suppliers e DUs | "Importar DUs" (Ctrl+Enter), tabela de DUs com lixeira, "Limpar", "Última emissão". | [P] [T `aba_pr_*`] |
| T8 | Emitir PR | "Confirmar emissão de PR", depois "PR pronta" (Abrir pasta / Template WSD / PR Report). | [M] (WSD/ISDP real); [T `janelas_de_confirmacao_*`] |
| T9 | Configuração PR | Pasta de saída (AAAAMMDD[.n]), Projeto, Requester, FB2026, BOQ, Base do Rollout, PR Report. Avançado: template do ISDP, URL do WSD, "Restaurar endereço padrão". | [P] [T `pasta_datada_incrementa`] |

### 3.9 TMS: comum, CLI, credenciais, estado

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| T10 | Log | Copiar/Limpar, cores por tipo de linha e progresso "Etapa N/total — rótulo". Sem arquivo de log: o CLI imprime no console. | [T `cores_do_log`] [P] |
| T11 | Modais | Erro / "Login OK"; confirmações; "Execução em andamento" ao fechar com execução ativa (Fechar mesmo assim / Continuar executando). | [T `execucao_em_andamento_sem_sobreposicao`] [M] |
| T12 | Estado | `%APPDATA%\TMS_tool_state.json`, formato da versão Python (aba, pasta, Chrome, suppliers, PR). Gravado ao fechar. | [T `le_o_formato_do_python`, `estado_da_pr_parcial`] |
| T13 | Credenciais | `%APPDATA%\TMS_tool_credentials.bin` (DPAPI). Apagadas ao fechar se "Lembrar" estiver desmarcado. | [C] `credentials show` com APPDATA isolado; [M] |
| T14 | Pasta base e Chrome | `--base-dir` / `TMS_BASE_DIR` / pasta do exe; `TMS_CHROME_PATH`. | [C] [I] |
| T15 | CLI `tms_tool_cli` (e `tms_tool.exe <args>` liga ao console do pai) | `run`, `e2e-export`, `login-test`, `isdp`, `probe` (oculto), `pr run` = sistema real, **não rodar**. Seguros com arquivos locais: `pr check`, `pr bom --dry-run`, `pr template`, `pr import-history` (pasta de scratch), `build-emails`, `credentials show`. | [C] [M] |
| T16 | Testes existentes do TMS | Layout headless (7), config (2), state (2). `tests/golden.rs` e `tests/pr.rs` pulam sem fixtures. | [T] (ver `tms-main-cargo-test.txt`) |

### 3.10 Comportamentos novos da integração (do CONTRATO / OTIMIZACAO)

| # | Funcionalidade | Comportamento esperado | Verificar |
|---|---|---|---|
| I1 | Um programa | VOs, Backup e Ajustes dentro do TMS, ao lado de MOS e PR. Preview com `VOCONTROL_PREVIEW_PAGE=mos|pr` também. | [P] |
| I2 | Convivência com o `VOControl.exe` antigo | O robô de VOs espera `Local\VOControl.SingleInstance` (a cada 5 s). Enquanto espera, mostra o histórico do disco; Verificar/Login/Excluir só avisam no log. Ao assumir: grava `window.hwnd` e remove o Run `VOControl`. | [P `VOCONTROL_PREVIEW_BLOCKED=1`] [I] [M] |
| I3 | Sair com MOS/PR rodando | Bandeja → Sair pede confirmação; sem execução, sai direto. | [M] [I] |
| I4 | Preview sem efeitos | `--preview` não grava Run nem AUMID, não pega mutex e não liga robôs. Verificar com o registro antes e depois (só leitura). | [I] [P] |
| I5 | `__COMPAT_LAYER` | Removido no `main` dos dois executáveis, o que também vale para o Chrome do TMS. | [I] |
| I6 | Diagnósticos | `tms_tool vo parse …` dá a mesma saída do `--parse` original (§1). | [C] |

Total do inventário: **79 itens**: 39 do lado VO (V1–V39), 11 de sistema (S1–S11), 7 de backup (B1–B7), 16 do TMS (T1–T16) e 6 de integração (I1–I6).

## 4. Observações

- O `--preview` do VOControl **original** chama `sys::register_aumid()`. Ele regravou o valor já existente `HKCU\Software\Classes\AppUserModelId\Gabriel.VOControl` → DisplayName "Controle de VOs": mesmo valor, nada mudou de fato. O merge (OTIMIZACAO) torna isso no-op no preview: conferido na fase 2 (F15).
- As capturas do original deixaram só caches do Windows/Intel dentro de `iso\`. O `VOControl.exe` do usuário (PID 18592) não foi tocado.
- Build: disco C: cheio. Tudo de compilação fica em `D:\build-cache\verificacao\` (`CARGO_TARGET_DIR`, `RUST_MIN_STACK=268435456`, PATH do winlibs em forma POSIX). O worktree do `main` foi movido para `D:\build-cache\verificacao\tms-main`. Para tirar no fim: `git worktree remove --force D:/build-cache/verificacao/tms-main`.
- Os testes novos não dependem do fuso desta máquina. O fuso é deduzido no teste e os horários dos exports são comparados relativos ao "VO Submitted On". O golden do histórico usa "agora" = `last_check` e offset −3 h fixos.

## 5. Pedidos para os outros agentes

- **OTIMIZAÇÃO:** manter `pub` os itens usados em `tests/vo_logic.rs`. São eles:
  - `store::{Me, Op, Vo, Store, Source, SlaState, parse_ops, split_people, person_name, status_label, level_label, is_final_status, to_csv}` e os campos `pub` de `Vo`/`Store`/`Merge`;
  - `insight::{Stage, FLOW, OPEN_STEPS, LEVELS, Outcome, OUTCOMES, Passage, Period, Sla, compute, passages, sla_state, level_of_op, short_person}`;
  - `config::{Config, BrowserKind, PORTAL_URL, INTERVALS, SLA_*, interval_label, hours_label, write_atomic, *_dir, *_path, session_path}`;
  - `backup::config::{Config, FileEntry, BrowserKind, DEFAULT_URL, BUILTIN_SELECTORS, INTERVALS, *_dir, staging_for, file_name, interval_label}`;
  - `xlsx::{read, Row}`.

  Se algum nome mudar, avisem aqui: o teste é o contrato do comportamento original.
- **LAYOUT:** corrigir o F12 (§6): ID de widget repetido entre os seletores Edge/Chrome de "Navegador do robô" e "Navegador do backup" nos Ajustes.

## 6. Fase 2: resultados do build integrado

### 6.1 O que foi testado

- **Testes:** `cargo test --locked` na árvore de trabalho de `integracao-controle-vos` por volta das 14:16, com o target próprio em `D:\build-cache\verificacao\target`. Saída completa: `scratchpad\verificacao\merged-cargo-test.txt`.
- **Capturas e CLI:** cópias de `D:\build-cache\tim-master-software\target\debug\tms_tool.exe` (build das 14:19:20) e `tms_tool_cli.exe` (14:15:48), em `D:\build-cache\verificacao\merged-bin\`. Rodaram as cópias, para não travar o exe do build compartilhado.
- **Isolamento:** `APPDATA`, `LOCALAPPDATA` e `TMS_BASE_DIR` em `scratchpad\verificacao\iso-merged\`, com os mesmos `historico.json` e configs das baselines.
- **Encerramento:** só os processos que o `shot_merged.ps1` abriu. O `VOControl.exe` do usuário (PID 28060) e o `tms_tool` de `D:\build-cache\previa` (PID 31576) não foram tocados.
- **Evidências:** capturas em `scratchpad\verificacao\fase2\shots\`, ajuda do CLI em `fase2\cli-help.txt` e parse em `fase2\parse-merged.txt` × `fase2\parse-orig-agora.txt`.

### 6.2 Resultados

| # | Verificação | Resultado | Evidência |
|---|---|---|---|
| F1 | `cargo test` do crate integrado | **PASSA** | lib: 63 ok, 2 ignorados (abrem Chrome: `isdp::…busca_do_isdp…` e `pr::wsd::…lista_de_tarefas…`); `golden.rs`: 6 ok; `pr.rs`: 14 ok; `vo_logic.rs`: **39 ok**; exit 0. O `main` dá lib 54 + 2 ignorados, 6 e 14: a diferença de 9 na lib é só de testes novos (6 originais de `store`/`insight`, `vo::tests::preview_starts_no_robot` e 2 de `vo::tray`). Nenhum teste do TMS sumiu ou falhou. |
| F2 | `tests/vo_logic.rs` com dados reais vs. golden do original | **PASSA** | `historico_real_igual_ao_original` e `exports_reais_iguais_ao_original` compararam de fato (sem "AVISO"): a lógica portada dá saída idêntica à original nas 150 VOs e nos 3 exports. |
| F3 | Testes unitários originais de VO no crate (`vo::store::tests::*`, `vo::insight::tests::*`) e testes de layout do TMS (`aba_mos_*`, `aba_pr_*`, `janelas_de_confirmacao_*`, `execucao_em_andamento_*`, `cores_do_log`, `colunas_*`) | **PASSA** | `merged-cargo-test.txt` |
| F4 | Painel: contagens (Com você 1 / Abertas 10 / Atrasadas 8 / Finalizadas 140), faixa do fluxo (N1 1 🏳1 PCM, N2 9 🏳7 PM, N3 0 TD, N4 0 Marcos Souza, N5/N6 0 Flavio Carneiro, PR 0 PR Specialist, PO 0 iBuy, Concluídas 77 "últimos 30 dias") e linha 262311 SR-CTLL34 SIMPROTEL N1 PCM "Você e mais 5" | **PASSA** | `fase2\shots\painel.png` × `baseline\vo-orig\painel.png`. "Na etapa"/"Desde a submissão" mostram 3 d em vez de 2 d 20 h / 2 d só porque a captura foi ~4 h depois (dependem de "agora"). |
| F5 | Análises: 150; 10 em andamento; 89 (59%); 51 (34%); 6,9 d; 100% (89 de 89 em até 20 dias); 19 h · 179 decisões; semanas 26/10…14/12 (50 em 23/11, 3 em 14/12); No prazo 2 / Perto 0 / Atrasadas 8; histograma 13/68/7/1, "SLA 20 d · 0 acima (0%)"; N1 PCM 19 h 181 9 1🏳1; N2 PM 26 h 137 20 9🏳7; SIMPROTEL 61 7,3 d 100%; Alliance 49 7,4 d 100% | **PASSA** (todos iguais) | `fase2\shots\analises.png` |
| F6 | Detalhe da VO 256164 (concluída): stepper 04/11, 06/11, 09/11…; "Concluída em 09/11/2026 21:30"; "13 d 4 h · dentro dos 20 dias"; "Agreed em 04/11/2026 16:08 (levou 5 h 7 min)"; dados da VO | **PASSA** (idêntico) | `fase2\shots\vo-256164.png` |
| F7 | Detalhe da VO 262311 (com você): N1, "Aprovação nível 1 · PCM", lista "Com", "passou do SLA de 24 h", "de 20 dias", dados | **PASSA** (só os tempos andaram) | `fase2\shots\vo-262311.png` |
| F8 | Confirmação de exclusão (`VOCONTROL_PREVIEW_CONFIRM`), mesmos textos e botões Cancelar/Excluir | **PASSA** | `fase2\shots\painel-confirm.png`. A captura usou `CONFIRM=1`, que no original e no merge é uma lista de nºs: por isso aparece "VO 1". |
| F9 | Backup: "Backup em dia", contagem, planilha `OnlyVOsResume_GBB_Ultimate_Version.xlsm` "A cada 1 h" "Enviada 11/12 14:26", blocos 1/0/0, "Prévia: o backup não roda nesta janela." | **PASSA** | `fase2\shots\backup.png`. Com o exe das 14:13, `VOCONTROL_PREVIEW_PAGE=backup` abria a aba **Emissão de PR**. Corrigido no build das 14:19. |
| F10 | Backup bloqueado (`VOCONTROL_PREVIEW_BLOCKED=1`): faixa "O Backup Robot separado ainda está aberto…", "Backup em espera / Feche o Backup Robot separado", ⚠ nas abas Backup e Controle de VOs | **PASSA** | `fase2\shots\backup-bloqueado.png` |
| F11 | Ajustes (VO e `backup-ajustes`): 15 min, Edge, SLA 24 h / 2 dias / 20 dias, notificações / iniciar com o Windows / limpar exports ligados, sessão do ISDP, grupo do backup, Atividade com as linhas de prévia de VOs e backup | **PASSA nos valores** | `fase2\shots\ajustes.png`, `backup-ajustes.png` |
| F12 | Ajustes: IDs de widget únicos | **FALHA** | Em `ajustes.png` e `backup-ajustes.png`, o egui (debug) pinta "First use of widget ID 27A4" no seletor Edge/Chrome de "Navegador do robô" e "Second use of widget ID 27A4" no de "Navegador do backup". Os dois `t::segmented` (`src/vo/app.rs:2014` e `src/vo/backup/ui.rs:535`) recebem o mesmo `track.id` (`gui/theme.rs`, `segmented`). Em release o aviso não aparece, mas o hover/clique de um pode refletir no outro. Correção sugerida (LAYOUT): `ui.push_id("vo_browser", …)` / `ui.push_id("backup_browser", …)`, ou um `id_salt` no `segmented`. |
| F13 | Abas MOS e PR no preview (`mos`, `pr`, sem variável = MOS) | **PASSA** (sem baseline visual do `main`) | `fase2\shots\mos.png`, `pr.png`. Layout coberto pelos testes de layout (F3). |
| F14 | Preview não grava dados | **PASSA** | SHA-256 de todos os arquivos de `iso-merged` antes da 1ª e depois da última das 21 execuções do preview da fase 2 (`iso-merged-before.sha` / `-after.sha`): `config.json` ×2, `historico.json` e `state.json` iguais. Nenhum arquivo novo do app (nem `TMS_tool_state.json`). Só apareceu o cache de shader do driver Intel em `LocalLow\Intel\ShaderCache`, que não é do app. |
| F15 | Preview não grava no registro | **PASSA** | Leitura (só leitura) antes/depois de HKCU `…\Run`, `Classes\AppUserModelId\Gabriel.VOControl`, `…\TIMMasterSoftware` e `AppCompatFlags\Layers`: idênticos (`registry-before.txt` / `registry-after.txt`). Nenhum AUMID novo. |
| F16 | `tms_tool --help`, `tms_tool vo --help`, `tms_tool_cli --help`, `tms_tool_cli vo --help` e `vo <sub> --help` para `parse`, `check-test`, `cleanup-exports`, `numbers-test`, `snapshot-test`, `upload-test` | **PASSA** | Todos exit 0, com descrição em pt-BR (`fase2\cli-help.txt`). O `tms_tool.exe` (GUI) também imprime a ajuda no console. Os subcomandos reais não foram executados. |
| F17 | `tms_tool_cli vo parse <3 exports> --me …` vs. `VOControl.exe --parse` original, rodados no mesmo minuto | **PASSA** | Saída **byte a byte idêntica** (16 linhas: 3/2/100 novas, offset 8 h / −3 h, últimas 12 VOs). |

### 6.3 Não verificado (manual ou fora do alcance seguro)

- **Bandeja** (menu, ícone com ponto, Sair com confirmação de MOS/PR), **fechar = bandeja**, **`--hidden`**, **autostart**, **instância única** e **convivência real com o `VOControl.exe`** (o robô espera o mutex). Testá-los exige rodar fora do preview, o que pega mutex, grava Run e liga os robôs: **manual (usuário)**. Pela inspeção do código (OTIMIZACAO.md e `vo::tests::preview_starts_no_robot`), o preview não liga robô.
- Verificação de VOs, login no ISDP, upload ao OneBox, MOS e emissão de PR: sistema real, **manual (usuário)**.
- Baseline visual do TMS `main`: não foi obtida (ver §1).
