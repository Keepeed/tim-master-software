# TIM Master Software

Ferramenta de desktop (Windows) para o rollout TIM: **agendamento de MOS** por e-mail e
**emissão de PR**. Ela automatiza no Chrome os passos que antes eram feitos à mão nos sistemas
web, e as planilhas são lidas e gravadas localmente.

Escrita em Rust, com interface [egui](https://github.com/emilk/egui) e o Chrome controlado via
DevTools ([chromiumoxide](https://github.com/mattsse/chromiumoxide)).

## O que faz

**Agendamento de MOS**
1. Exporta do relatório E2E as DUs informadas (ou usa um export já baixado).
2. Cruza o export com a base Spazio e com os contatos de cada supplier.
3. Monta a tabela e o e-mail de cada supplier no Outlook.
4. Opcionalmente, preenche no ISDP a data de MOS (B2B_MOS e Material On Site) e tira os prints.

**Emissão de PR**
1. Baixa do ISDP o export do Rollout das DUs (ou usa um arquivo informado).
2. Extrai as OCs das DUs.
3. Baixa o PR Report do WSD (busca simples ou com o prefixo FB2026).
4. Trata o PR Report:
   - troca os BOM Codes OLD→NEW conforme o BOQ;
   - aplica as regras da macro ProcessarWSD;
   - preserva as macros do `.xlsm`.
5. Gera o `Template WSD.xlsx`.
6. Acrescenta as DUs emitidas ao `historico_submissoes.xlsx`.

Cada execução fica numa pasta `AAAAMMDD[.n]`, com um `Resumo.txt`.

## Requisitos

- Windows 10 ou 11, Google Chrome e Microsoft Outlook (para os e-mails de MOS).
- Acesso aos sistemas usados (login W3 e rede/VPN corporativa).
- Para compilar: [Rust](https://rustup.rs/) estável, com suporte à edition 2024 (1.85 ou mais novo).

## Compilar

```powershell
cargo build --release
```

Gera em `target\release\`:

- `tms_tool.exe`: a interface gráfica. Com um subcomando, funciona também como CLI.
- `tms_tool_cli.exe`: a linha de comando, para uso no console.

## Uso

Abra o `tms_tool.exe`. A interface tem duas abas, **Agendamento de MOS** e **Emissão de PR**.
O login W3, o Chrome e o log são compartilhados entre as abas.

A pasta do projeto é a do `.exe`, ou a da variável `TMS_BASE_DIR`. Ela guarda:

| Item | Uso |
|---|---|
| `Contatos_MOS.xlsx` | contatos e nomes completos dos suppliers |
| `Spazio*.xlsx` | base de sites (vale o arquivo de maior nome) |
| `E2E Export\`, `Emails\`, `ISDP Prints\` | saídas da aba MOS |
| `_browser_profile\` | perfil do Chrome da ferramenta (sessão do login) |

O caminho do Chrome pode ser trocado com `TMS_CHROME_PATH`. A senha W3 é guardada com DPAPI
(só o mesmo usuário do Windows consegue ler):

```powershell
tms_tool_cli credentials set
```

A CLI tem os mesmos fluxos da interface, úteis para testar cada parte sozinha:

```powershell
tms_tool_cli --help
tms_tool_cli pr --help
tms_tool_cli pr run --rollout-file export.xlsx --pr-report-file report.xlsm ...
```

## Testes

```powershell
cargo test
```

Os testes de paridade com a versão Python (`tests/golden.rs`) e os de emissão de PR com
arquivos reais (`tests/pr.rs`) dependem de planilhas de trabalho em `tests/fixtures/` e
`tests/golden/`. Essas pastas não fazem parte do repositório, porque contêm dados de negócio.
Sem elas, esses testes mostram um aviso e passam. Os scripts em `tools/` regeneram esses
arquivos a partir da versão Python da ferramenta.

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `src/gui/` | interface: `app.rs` (janela e aba MOS), `pr_tab.rs` (aba PR), `theme.rs` (visual) |
| `src/e2e/`, `src/isdp/` | automação do E2E e do ISDP no Chrome |
| `src/pr/` | emissão de PR: Rollout, PR Report, BOM/BOQ, Template WSD, histórico |
| `src/pipeline.rs`, `src/table.rs`, `src/email.rs`, `src/outlook.rs` | fluxo de MOS: tabelas e e-mails |
| `src/cli.rs`, `src/bin/` | linha de comando |
| `docs/` | plano e decisões da emissão de PR |

## Créditos e marcas

- Fontes Inter, JetBrains Mono e Open Sans: SIL Open Font License 1.1 (`assets/fonts/OFL-*.txt`).
- Os logotipos TIM e Huawei em `assets/` são marcas de seus respectivos donos. Este é um projeto
  independente, não um produto oficial dessas empresas.
