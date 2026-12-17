//! Scripts executados nas páginas do ISDP (export do Rollout) e do WSD.
//! Os seletores e textos vêm do automation-tool (Playwright), que já roda
//! nesses sites: tasks/get_base_rollout.py, core/rollout_utils.py e
//! tasks/get_base_wsd.py.
//!
//! Padrão dos cliques: o script marca o elemento com `data-tms-click="1"` e o
//! clique é feito pelo mouse do CDP (como o `click()` do Playwright), que
//! dispara os mesmos eventos de um clique de verdade.

/// Funções comuns coladas no início dos scripts.
macro_rules! helpers {
    () => {
        r#"
const sleep = ms => new Promise(r => setTimeout(r, ms));
const vis = e => { if (!e) return false; const r = e.getBoundingClientRect(); const s = getComputedStyle(e);
  return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; };
const txt = e => ((e.tagName === 'INPUT' ? e.value : (e.innerText || e.textContent)) || '').replace(/\s+/g, ' ').trim();
const unmark = () => document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
const mark = e => { unmark(); e.setAttribute('data-tms-click', '1'); return { ok: true, text: txt(e).slice(0, 80) }; };
/* O mais interno entre os candidatos (o <button> de verdade, não o wrapper). */
const innermost = list => list.find(b => !list.some(o => o !== b && b.contains(o)));
"#
    };
}

/// Seletor do elemento marcado.
pub const CLICK_TARGET: &str = r#"[data-tms-click="1"]"#;

/// Marca o primeiro elemento visível do seletor CSS.
pub const MARK_SELECTOR: &str = concat!(
    "(sel) => {",
    helpers!(),
    r#"
  const e = [...document.querySelectorAll(sel)].find(vis);
  return e ? mark(e) : { ok: false, error: 'elemento não encontrado: ' + sel };
}"#
);

/// Marca o elemento visível (entre `sel`) com o texto exato. `last` = o último
/// na página (diálogos abertos ficam no fim do <body>). `exclude` = seletor de
/// elementos a ignorar (e seus filhos).
pub const MARK_BY_TEXT: &str = concat!(
    "(sel, text, last, exclude) => {",
    helpers!(),
    r#"
  let list = [...document.querySelectorAll(sel)].filter(e => vis(e) && txt(e) === text);
  if (exclude) list = list.filter(e => !e.closest(exclude));
  const inner = list.filter(b => !list.some(o => o !== b && b.contains(o)));
  const e = last ? inner[inner.length - 1] : inner[0];
  return e ? mark(e) : { ok: false, error: 'não achei "' + text + '"' };
}"#
);

/// Elemento visível com o texto exato existe na página.
pub const HAS_TEXT: &str = concat!(
    "(sel, text) => {",
    helpers!(),
    r#"
  return [...document.querySelectorAll(sel)].some(e => vis(e) && txt(e) === text);
}"#
);

// ── ISDP (Rollout Plan) ──────────────────────────────────────────────────

/// Paginação da grade (`N_linhas_rollout` do Python): o select do Webix.
pub const SET_PAGE_SIZE: &str = r#"
(valor) => {
  const s = document.querySelector('.isd_pager_pagesize');
  if (!s) return { ok: false, error: 'seletor de linhas por página não encontrado' };
  s.value = valor;
  s.dispatchEvent(new Event('change', { bubbles: true }));
  return { ok: true, value: s.value };
}
"#;

/// Coluna de checkbox da grade (cabeçalho "masterCheckbox") e quantas linhas
/// estão marcadas. Sem essa coluna, `col` vem nulo.
pub const GRID_CHECKED: &str = r#"
() => {
  const el = document.querySelector('.webix_dtable[view_id]');
  const t = el && window.webix ? webix.$$(el.getAttribute('view_id')) : null;
  if (!t) return { ok: false, error: 'grade não encontrada' };
  const isMaster = h => h && typeof h === 'object' && h.content === 'masterCheckbox';
  const col = t.config.columns.find(c => (Array.isArray(c.header) ? c.header : [c.header]).some(isMaster));
  let total = 0, checked = 0;
  t.data.each(it => { if (!it) return; total++; if (col && it[col.id]) checked++; });
  return { ok: true, col: col ? col.id : null, total, checked };
}
"#;

/// Marca o checkbox "selecionar tudo" do cabeçalho da grade.
pub const MARK_MASTER_CHECKBOX: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  const cands = [...document.querySelectorAll('.webix_ss_header input[type="checkbox"], .webix_hs_center input[type="checkbox"], .webix_ss_header .webix_table_checkbox')].filter(vis);
  return cands.length ? mark(cands[0]) : { ok: false, error: 'checkbox do cabeçalho não encontrado' };
}"#
);

/// Link "Export Query" (abre a página dos exports): texto e endereço.
pub const EXPORT_QUERY_LINK: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  const list = [...document.querySelectorAll('a, span, div, button')].filter(e => vis(e) && txt(e) === 'Export Query');
  const e = innermost(list);
  if (!e) return { ok: false };
  const a = e.closest('a');
  const r = mark(e);
  r.href = a && a.href && !a.href.startsWith('javascript') ? a.href : '';
  return r;
}"#
);

/// Página de exports: links de arquivo (.xlsx/.xlsm) da linha 1 da tabela.
pub const EXPORT_ROW1_FILES: &str = r#"
() => {
  for (const cell of document.querySelectorAll('.aui-grid-cell')) {
    if (cell.textContent.trim() !== '1') continue;
    const row = cell.closest('tr');
    if (!row) continue;
    const files = [...row.querySelectorAll('a')]
      .map(a => ({ text: a.textContent.trim(), href: a.href }))
      .filter(l => /\.(xlsx|xlsm)$/i.test(l.text));
    return { ok: true, files };
  }
  return { ok: false, files: [] };
}
"#;

/// Marca o link do arquivo pelo nome (linha 1 da página de exports).
pub const MARK_FILE_LINK: &str = concat!(
    "(name) => {",
    helpers!(),
    r#"
  const a = [...document.querySelectorAll('a')].find(a => a.textContent.trim() === name);
  return a ? mark(a) : { ok: false, error: 'link ' + name + ' não encontrado' };
}"#
);

// ── WSD (mbbbr.huawei.com) ───────────────────────────────────────────────

/// Página do WSD carregada: cabeçalho da tabela vxe.
pub const WSD_READY: &str = r#"() => !!document.querySelector('.vxe-table--header-wrapper')"#;

/// Idioma: 'cn' se o seletor mostra 中文(CN), 'en' se English, '' se nenhum.
pub const WSD_LANGUAGE: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  const divs = [...document.querySelectorAll('div')].filter(vis);
  if (divs.some(d => txt(d) === '中文(CN)')) return 'cn';
  if (divs.some(d => txt(d) === 'English')) return 'en';
  return '';
}"#
);

/// Funil do filtro da coluna OC (col_6) na tabela fixa da esquerda.
pub const WSD_FUNNEL: &str = ".vxe-table--header-wrapper.fixed-left--wrapper > .vxe-table--header > thead > tr:nth-child(2) > \
     .vxe-header--column.col_6 > .vxe-cell > .vxe-cell--title > .filter-pop > .el-popover__reference-wrapper > .vxe-icon--funnel";

/// Checkbox "selecionar tudo" (col_3) da tabela fixa da esquerda.
pub const WSD_SELECT_ALL: &str = ".vxe-table--header-wrapper.fixed-left--wrapper > .vxe-table--header > thead > tr:nth-child(2) > \
     .vxe-header--column.col_3 > .vxe-cell > .vxe-cell--title > .vxe-cell--checkbox > .vxe-checkbox--icon.vxe-checkbox--unchecked-icon";

/// Campo do filtro ("Multiple sites are separated...").
pub const WSD_FILTER_INPUT: &str =
    r#"textarea[placeholder*="Multiple sites are separated"], input[placeholder*="Multiple sites are separated"]"#;

/// Preenche o campo do filtro (setter nativo + evento input, para o Vue ver).
pub const WSD_FILL_FILTER: &str = concat!(
    "(sel, value) => {",
    helpers!(),
    r#"
  const el = [...document.querySelectorAll(sel)].find(vis);
  if (!el) return { ok: false, error: 'campo do filtro não encontrado' };
  const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, value);
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
  return { ok: el.value === value, length: el.value.length };
}"#
);

/// Texto atual do campo do filtro visível (conferência antes do Confirm).
pub const WSD_FILTER_VALUE: &str = concat!(
    "(sel) => {",
    helpers!(),
    r#"
  const el = [...document.querySelectorAll(sel)].find(vis);
  return el ? { ok: true, value: el.value } : { ok: false };
}"#
);

/// Marca o rádio "Fuzzy" do filtro aberto (`data-auto-id="FUZZY"`; se o
/// atributo sumir, o rádio com o texto "Fuzzy"). Cada coluna tem o próprio
/// popover de filtro, então procura primeiro subindo a partir do campo do
/// filtro visível (`inputSel`) e só depois na página toda.
pub const WSD_MARK_FUZZY: &str = concat!(
    "(inputSel) => {",
    helpers!(),
    r#"
  const find = root => {
    const byId = [...root.querySelectorAll('[data-auto-id="FUZZY"]')].filter(vis);
    if (byId.length) return byId[0];
    return innermost([...root.querySelectorAll('[role="radio"], label.el-radio')].filter(e => vis(e) && txt(e) === 'Fuzzy'));
  };
  const input = [...document.querySelectorAll(inputSel)].find(vis);
  for (let p = input && input.parentElement; p; p = p.parentElement) {
    const e = find(p);
    if (e) return mark(e);
  }
  const e = find(document);
  return e ? mark(e) : { ok: false, error: 'rádio "Fuzzy" não encontrado' };
}"#
);

/// O rádio marcado por `WSD_MARK_FUZZY` ficou selecionado (Element UI:
/// classe `is-checked`, `aria-checked="true"` ou o <input> marcado).
pub const WSD_FUZZY_CHECKED: &str = r#"
() => {
  const e = document.querySelector('[data-tms-click="1"]');
  if (!e) return false;
  const input = e.querySelector('input[type="radio"]');
  return e.classList.contains('is-checked') || e.getAttribute('aria-checked') === 'true' || !!(input && input.checked);
}
"#;

/// Linhas da tabela de resultados.
pub const WSD_ROW_COUNT: &str = r#"
() => document.querySelectorAll('.vxe-table--body-wrapper tr.vxe-body--row').length
"#;

/// Algum elemento com title="PAUSE" visível (relatório ainda processando).
pub const WSD_PAUSE_VISIBLE: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  return [...document.querySelectorAll('[title="PAUSE"]')].some(vis);
}"#
);

/// Linha do relatório pedido na lista de tarefas do WSD: `tr.vxe-body--row.rowIndex-0`
/// com uma célula `span.vxe-cell--label` igual ao usuário W3 (`user`; vazio =
/// a linha 0 que tem PR Report/download).
///
/// A página tem outras linhas `rowIndex-0` (a tabela de sites filtrada pelas
/// OCs vem antes) e a vxe-table desenha as colunas fixas (a de ações) numa
/// cópia da linha em outra camada, deixando a cópia da tabela principal
/// invisível. Por isso as cópias são juntadas pelo `rowid` e o ícone visível
/// é procurado em todas elas.
///
/// `target` = '' devolve o estado da linha; 'icon' marca o
/// `span.design_icon.operate_download_abled`; 'item' marca o
/// `div.operation_item[title="Download"]` em volta dele.
pub const WSD_REPORT_ROW: &str = concat!(
    "(user, target) => {",
    helpers!(),
    r#"
  const norm = s => (s || '').trim().toLowerCase();
  const groups = new Map();
  for (const tr of document.querySelectorAll('tr.vxe-body--row.rowIndex-0')) {
    const id = tr.getAttribute('rowid') || ('sem-rowid-' + groups.size);
    if (!groups.has(id)) groups.set(id, []);
    groups.get(id).push(tr);
  }
  const all = (trs, sel) => trs.flatMap(tr => [...tr.querySelectorAll(sel)]);
  const cands = [...groups.values()].map(trs => {
    const labels = all(trs, 'span.vxe-cell--label').map(txt);
    const icon = all(trs, '.design_icon.operate_download_abled').find(vis);
    const item = all(trs, '.operation_item[title="Download"]').find(vis);
    return {
      trs, labels, icon, item,
      mine: !!user && labels.some(l => norm(l) === norm(user)),
      report: all(trs, '[title="PR Report"]').length > 0,
      success: all(trs, '*').some(e => vis(e) && e.children.length === 0 && txt(e) === 'SUCCESS'),
      time: labels.find(l => /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}/.test(l)) || '',
      file: all(trs, '.operation_item[data-auto-id]').map(e => e.getAttribute('data-auto-id')).find(Boolean) || '',
    };
  });
  const score = c => (c.mine ? 4 : 0) + (c.report ? 2 : 0) + (c.icon || c.item ? 1 : 0);
  const pool = user ? cands.filter(c => c.mine) : cands.filter(c => c.report || c.icon || c.item);
  const row = pool.sort((a, b) => score(b) - score(a))[0];
  if (!target) {
    if (!row) return { ok: false, row: false, rows: cands.map(c => c.labels.join(' | ').slice(0, 120)) };
    return { ok: true, row: true, success: row.success, download: !!(row.icon || row.item),
             time: row.time, file: row.file, text: txt(row.trs[0]).slice(0, 200) };
  }
  const e = row && (target === 'item' ? (row.item || row.icon) : (row.icon || row.item));
  return e ? mark(e) : { ok: false, error: row ? 'ícone de download não encontrado na linha' : 'linha do relatório não encontrada' };
}"#
);
