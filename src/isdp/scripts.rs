//! Scripts executados dentro da página do ISDP (Rollout Plan).
//!
//! A grade é um datatable Webix 3 (`webix.$$(view_id)`): os dados vêm da API
//! da grade, não do DOM, porque ela só desenha as colunas e linhas visíveis.
//! As alterações seguem o mesmo caminho da tela: o `onblur` dos campos de data
//! (`rpm.rpcloud.rolloutplan.updateDate`), o componente Vue do Final MOS e o
//! diálogo "Select Owner" guardam tudo em
//! `rpm.rpcloud.rolloutplanList.common.dataMap`, que o botão Save envia.

/// Funções comuns, coladas no início dos scripts que mexem na grade.
macro_rules! helpers {
    () => {
        r#"
const sleep = ms => new Promise(r => setTimeout(r, ms));
const vis = e => { if (!e) return false; const r = e.getBoundingClientRect(); const s = getComputedStyle(e);
  return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; };
const grid = () => { const el = document.querySelector('.webix_dtable[view_id]');
  return el && window.webix ? webix.$$(el.getAttribute('view_id')) : null; };
const hdrText = c => { const h = Array.isArray(c.header) ? c.header[0] : c.header;
  return String(h && typeof h === 'object' ? (h.text || '') : (h || '')).replace(/<[^>]+>/g, '').trim(); };
const groupAct = (t, name) => { for (const c of t.config.columns) {
  if (!c.id.startsWith('anchor_')) continue; const h = hdrText(c);
  if (h === name || h.startsWith(name + '(')) return c.id.slice(7); } return null; };
const findRow = (t, du) => { let id = null; t.data.each(it => { if (!id && it && String(it.DUCODE) === String(du)) id = it.id; }); return id; };
const dataMap = () => rpm.rpcloud.rolloutplanList.common.dataMap;
const cellNode = async (t, rowId, col) => { t.showCell(rowId, col); await sleep(400);
  return t.getItemNode({ row: rowId, column: col }); };
const ctx = (du, group) => { const t = grid(); if (!t) throw new Error('grade não encontrada');
  const act = groupAct(t, group); if (!act) throw new Error('milestone ' + group + ' não está no template');
  const rowId = findRow(t, du); if (!rowId) throw new Error('DU ' + du + ' não está na grade');
  const item = t.getItem(rowId); return { t, act, rowId, item, task: item['task_' + act] }; };
"#
    };
}

/// A tela do ISDP carregou: barra de busca "Search Customer Site ID...".
pub const PAGE_READY: &str = r#"() => !!document.querySelector('input[placeholder*="Site ID" i]')"#;

/// Projeto atual, template selecionado e situação da grade.
pub const PAGE_INFO: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  const t = grid();
  const proj = document.querySelector('.isdp_project_box .currentProjectCls');
  const sw = document.querySelector('#rolloutPlanSwitch');
  return { project: proj ? proj.textContent.replace(/\s+/g, ' ').trim() : '',
           template: sw ? (sw.title || '').split('Selected:').pop().trim() : '',
           grid: !!t, count: t ? t.count() : 0, pending: window.rpm ? dataMap().size : 0 };
}"#
);

/// Troca o projeto pela caixa do cabeçalho (abre no "hover"). A página recarrega.
pub const SWITCH_PROJECT: &str = r#"
async (code) => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const cur = document.querySelector('.isdp_project_box .currentProjectCls');
  if (cur && cur.textContent.includes(code)) return { ok: true, already: true };
  const box = document.querySelector('.isdp_project_box');
  if (!box) return { ok: false, error: 'caixa de projetos não encontrada' };
  box.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
  box.dispatchEvent(new MouseEvent('mouseenter', { bubbles: false }));
  const sw = box.querySelector('.isdp_project_switch');
  if (sw) sw.style.display = 'block';
  let rows = [];
  for (let i = 0; i < 40; i++) {
    await sleep(300);
    rows = [...box.querySelectorAll('table.project-list tr')];
    if (rows.some(r => r.textContent.includes(code))) break;
  }
  const row = rows.find(r => r.textContent.includes(code));
  if (!row) {
    const input = box.querySelector('.project_search_ipt input');
    return { ok: false, error: 'projeto não listado', canSearch: !!input,
             listed: rows.map(r => r.textContent.replace(/\s+/g, ' ').trim()).slice(0, 20) };
  }
  (row.querySelector('td:nth-child(2)') || row.querySelector('td') || row).click();
  return { ok: true, clicked: row.textContent.replace(/\s+/g, ' ').trim() };
}
"#;

/// Engrenagem → Personal Template ▾ → template pelo nome.
pub const SELECT_TEMPLATE: &str = r#"
async (name) => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const shown = e => e && getComputedStyle(e).display !== 'none';
  const sw = document.querySelector('#rolloutPlanSwitch');
  if (!sw) return { ok: false, error: 'botão de template não encontrado' };
  if ((sw.title || '').trim().endsWith('Selected: ' + name)) return { ok: true, already: true };
  if (!shown(document.querySelector('#templateList'))) { sw.click(); await sleep(600); }
  if (!shown(document.querySelector('#personalTempMenu'))) {
    const dd = document.querySelector('#personalList a.template-dropdown-list');
    if (!dd) return { ok: false, error: 'lista de templates pessoais não encontrada' };
    dd.click();
    await sleep(800);
  }
  const items = [...document.querySelectorAll('#perTmpList li')];
  const li = items.find(l => l.title === name);
  if (!li) return { ok: false, error: 'template não encontrado', list: items.map(l => l.title) };
  (li.querySelector('label') || li).click();
  for (let i = 0; i < 60; i++) {
    await sleep(500);
    if ((sw.title || '').trim().endsWith('Selected: ' + name)) {
      const tl = document.querySelector('#templateList');
      if (shown(tl)) tl.style.display = 'none';
      return { ok: true };
    }
  }
  return { ok: false, error: 'template não aplicado', title: sw.title };
}
"#;

/// Esvazia e foca a busca (o texto é colado pelo CDP em seguida).
pub const CLEAR_SEARCH: &str = r#"
() => {
  const i = document.querySelector('input[placeholder^="Search Customer Site ID"]');
  if (!i) return { ok: false };
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  setter.call(i, '');
  i.dispatchEvent(new Event('input', { bubbles: true }));
  i.focus();
  return { ok: true };
}
"#;

pub const SEARCH_SELECTOR: &str = r#"input[placeholder^="Search Customer Site ID"]"#;

/// Texto atual da busca e o limite de caracteres do campo (-1 = sem limite),
/// para conferir se todas as DUs chegaram antes do Enter.
pub const SEARCH_VALUE: &str = r#"
() => {
  const i = document.querySelector('input[placeholder^="Search Customer Site ID"]');
  return i ? { ok: true, value: i.value, max: i.maxLength } : { ok: false };
}
"#;

/// Plano B da busca: põe o texto inteiro direto no campo (setter nativo +
/// eventos, para o webix ver a mudança) e deixa o foco nele para o Enter.
pub const SET_SEARCH: &str = r#"
(value) => {
  const i = document.querySelector('input[placeholder^="Search Customer Site ID"]');
  if (!i) return { ok: false };
  i.focus();
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, value);
  i.dispatchEvent(new Event('input', { bubbles: true }));
  i.dispatchEvent(new Event('change', { bubbles: true }));
  return { ok: true, value: i.value };
}
"#;

/// DUs presentes na grade (após a busca).
pub const GRID_DUS: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
  const t = grid(); if (!t) return { ok: false, dus: [] };
  // Sem busca, a grade carrega aos poucos (milhares de linhas): o each()
  // passa itens ainda não carregados como vazios ("partial").
  const dus = []; let partial = false;
  t.data.each(it => { if (it) dus.push(String(it.DUCODE)); else partial = true; });
  const loading = [...document.querySelectorAll('.webix_loading_overlay, .loading-view, #loadingView')].some(vis);
  return { ok: true, count: t.count(), dus, loading, partial };
}"#
);

/// Valores atuais dos milestones de uma DU (desenha as células para ler o DOM).
pub const ROW_STATE: &str = concat!(
    "async (du, b2b, mos) => {",
    helpers!(),
    r#"
  const out = { du };
  const readGroup = async (group, cols) => {
    const c = ctx(du, group); const g = { act: c.act, task: c.task };
    for (const col of cols) {
      const node = await cellNode(c.t, c.rowId, col + '_' + c.act);
      if (!node) { g[col] = null; continue; }
      if (col === 'resPonsible') { const i = node.querySelector('input.resPonsible'); g.owner = i ? i.value : ''; }
      else if (col === 'actions') { const s = node.querySelector('.ico_Status'); g.status = s ? s.title : '';
        g.statusClass = s ? [...s.classList].filter(x => x.startsWith('rp-status')).join(' ') : ''; }
      else if (col === 'finalMosTime') { const v = node.querySelector('div[taskid]')?.__vue__?.$children?.[0];
        const ins = [...node.querySelectorAll('input')].map(i => i.value);
        g.finalMos = v ? { date: v.dateValue, start: ins[1] || '', end: ins[2] || '' } : { inputs: ins }; }
      else { const i = node.querySelector('input'); g[col] = i ? i.value : node.innerText.trim(); }
    }
    return g;
  };
  try {
    out.siteId = String(ctx(du, b2b).item.SITEID || '');
    out.b2b = await readGroup(b2b, ['plan', 'resPonsible', 'actions']);
    out.mos = await readGroup(mos, ['planStart', 'plan', 'finalMosTime', 'resPonsible', 'actions']);
    out.ok = true;
  } catch (e) { out.ok = false; out.error = String(e.message || e); }
  return out;
}"#
);

/// Preenche um campo de data (plan / planStart) como a tela: valor + blur.
pub const SET_DATE: &str = concat!(
    "async (du, group, field, value) => {",
    helpers!(),
    r#"
  try {
    const c = ctx(du, group);
    const node = await cellNode(c.t, c.rowId, field + '_' + c.act);
    const input = node && node.querySelector('input.jalor-calendar');
    if (!input) return { ok: false, error: 'campo ' + field + ' não encontrado' };
    if (input.disabled || input.readOnly) return { ok: false, error: 'campo ' + field + ' bloqueado' };
    if (input.value === value) return { ok: true, unchanged: true };
    input.focus();
    if (window.jQuery) jQuery(input).val(value); else input.value = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
    input.blur();
    await sleep(500);
    const key = field + '_' + c.task;
    // Janela sem foco: o blur() não chama o onblur (updateDate); dispara o evento.
    if (!dataMap().get(key)) { input.dispatchEvent(new FocusEvent('blur')); await sleep(500); }
    document.body.click();
    const entry = dataMap().get(key);
    const warn = [...document.querySelectorAll('.hae-topbox, .topbox, [id^=topBox]')].filter(vis).map(e => e.innerText.trim()).join(' | ');
    return { ok: !!entry && input.value === value, value: input.value, key, entry: entry || null, warn };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Final MOS Time: data + horário inicial/final pelo componente Vue da célula.
pub const SET_FINAL_MOS: &str = concat!(
    "async (du, group, date, start, end) => {",
    helpers!(),
    r#"
  try {
    const c = ctx(du, group);
    const node = await cellNode(c.t, c.rowId, 'finalMosTime_' + c.act);
    const vm = node && node.querySelector('div[taskid]')?.__vue__;
    const dtr = vm && vm.$children[0];
    if (!dtr || !('dateValue' in dtr.$data)) return { ok: false, error: 'campo Final MOS Time não encontrado' };
    dtr.dateValue = date;
    await sleep(200);
    dtr.startTime = new Date(date + 'T' + start + ':00');
    dtr.endTime = new Date(date + 'T' + end + ':00');
    dtr.timeChange();
    await sleep(400);
    const s = dataMap().get('finalMosStart_' + c.task), e = dataMap().get('finalMosEnd_' + c.task);
    return { ok: !!s && !!e && s.finalMosStartTime === date + ' ' + start && e.finalMosEndTime === date + ' ' + end,
             start: s ? s.finalMosStartTime : null, end: e ? e.finalMosEndTime : null };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Abre o "Select Owner" do milestone, na aba Group Resources, com o campo
/// Group vazio (o nome é digitado pelo teclado do CDP).
pub const OPEN_OWNER: &str = concat!(
    "async (du, group) => {",
    helpers!(),
    r#"
  try {
    const c = ctx(du, group);
    const node = await cellNode(c.t, c.rowId, 'resPonsible_' + c.act);
    const btn = node && node.querySelector('input.rolloutplan-input-select-element');
    if (!btn) return { ok: false, error: 'botão "..." do Owner não encontrado' };
    btn.click();
    let dlg = null;
    for (let i = 0; i < 40 && !vis(dlg); i++) { await sleep(250); dlg = document.querySelector('#assignDialog .hae-dialog-box'); }
    if (!vis(dlg)) return { ok: false, error: 'diálogo Select Owner não abriu' };
    const tab = [...dlg.querySelectorAll('[role=tab]')].find(x => x.innerText.trim() === 'Group Resources');
    if (!tab) return { ok: false, error: 'aba Group Resources não encontrada' };
    tab.click();
    // As duas abas têm um campo "Please enter group name"; vale o visível,
    // marcado para o clique e a digitação pelo CDP (OWNER_GROUP_INPUT).
    let input = null;
    for (let i = 0; i < 40 && !input; i++) {
      await sleep(250);
      input = [...dlg.querySelectorAll('input[placeholder="Please enter group name"]')].find(vis) || null;
    }
    if (!input) return { ok: false, error: 'campo Group não encontrado' };
    dlg.querySelectorAll('input[data-tms-owner]').forEach(i => i.removeAttribute('data-tms-owner'));
    input.setAttribute('data-tms-owner', 'group');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    setter.call(input, '');
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.focus();
    return { ok: true, task: c.task };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Campo Group visível, marcado por OPEN_OWNER.
pub const OWNER_GROUP_INPUT: &str = r#"#assignDialog input[data-tms-owner="group"]"#;

// ── Cliques reais ──
// Os botões e a seleção de linha do diálogo (componentes "hae" da Huawei) não
// reagem a `element.click()` de script: o script só marca o elemento com
// `data-tms-click` e o clique é feito pelo mouse do CDP (CLICK_TARGET).

/// Seletor do elemento marcado pelos scripts `MARK_*`.
pub const CLICK_TARGET: &str = r#"[data-tms-click="1"]"#;

/// Marca o botão visível com o texto exato dentro do "Select Owner" (o
/// elemento mais interno, que é o <button> de verdade).
pub const MARK_DIALOG_BUTTON: &str = concat!(
    "(text) => {",
    helpers!(),
    r#"
  document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
  const dlg = document.querySelector('#assignDialog .hae-dialog-box');
  if (!vis(dlg)) return { ok: false, error: 'diálogo fechado' };
  const cands = [...dlg.querySelectorAll('button, .hae-btn, .hae-button')].filter(b => vis(b) && b.innerText.trim() === text);
  const b = cands.find(b => !cands.some(o => o !== b && b.contains(o)));
  if (!b) return { ok: false, error: 'botão ' + text + ' não encontrado' };
  b.setAttribute('data-tms-click', '1');
  return { ok: true };
}"#
);

/// Grupos listados no "Select Owner" (aba visível) e os selecionados.
pub const OWNER_ROWS: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  const dlg = document.querySelector('#assignDialog .hae-dialog-box');
  if (!vis(dlg)) return { ok: false, open: false, names: [], selected: [] };
  const pane = [...dlg.querySelectorAll('.hae-tab-pane')].find(vis) || dlg;
  const rows = [...pane.querySelectorAll('tbody tr')].filter(vis);
  const name = tr => (tr.querySelectorAll('td')[1]?.innerText || '').replace(/ /g, ' ').trim();
  return { ok: true, open: true, names: rows.map(name).filter(Boolean),
           selected: rows.filter(tr => tr.classList.contains('row-selected')).map(name) };
}"#
);

/// Marca a célula de seleção da linha do grupo (nome exato, como veio de OWNER_ROWS).
pub const MARK_OWNER_ROW: &str = concat!(
    "(name) => {",
    helpers!(),
    r#"
  document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
  const dlg = document.querySelector('#assignDialog .hae-dialog-box');
  if (!vis(dlg)) return { ok: false, error: 'diálogo fechado' };
  const pane = [...dlg.querySelectorAll('.hae-tab-pane')].find(vis) || dlg;
  const tr = [...pane.querySelectorAll('tbody tr')].filter(vis)
    .find(r => (r.querySelectorAll('td')[1]?.innerText || '').replace(/ /g, ' ').trim() === name);
  if (!tr) return { ok: false, error: 'grupo não está na lista' };
  const cell = tr.querySelector('td[eno=rowSelect]') || tr.querySelector('td');
  (cell.querySelector('span') || cell).setAttribute('data-tms-click', '1');
  return { ok: true };
}"#
);

/// O "Select Owner" está aberto?
pub const OWNER_DIALOG_OPEN: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  return vis(document.querySelector('#assignDialog .hae-dialog-box'));
}"#
);

/// Owner gravado no campo e na lista de alterações pendentes.
pub const OWNER_CHECK: &str = concat!(
    "async (du, group) => {",
    helpers!(),
    r#"
  try {
    const c = ctx(du, group);
    const node = await cellNode(c.t, c.rowId, 'resPonsible_' + c.act);
    const i = node && node.querySelector('input.resPonsible');
    const entry = dataMap().get('resPonsible_' + c.task);
    return { ok: true, value: i ? i.value : '', pending: entry ? entry.ownerName : null };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Marca o botão Save da barra da grade (fora de diálogos) e conta as
/// alterações pendentes.
pub const MARK_SAVE: &str = concat!(
    "() => {",
    helpers!(),
    r#"
  document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
  const pending = dataMap().size;
  if (!pending) return { ok: true, pending: 0, nothing: true };
  const cands = [...document.querySelectorAll('button, .hae-btn, .hae-button, a')]
    .filter(b => vis(b) && b.innerText.trim() === 'Save' && !b.closest('.hae-dialog__wrapper, .webix_window'));
  const btn = cands.find(b => !cands.some(o => o !== b && b.contains(o)));
  if (!btn) return { ok: false, error: 'botão Save não encontrado' };
  btn.setAttribute('data-tms-click', '1');
  return { ok: true, pending };
}"#
);

/// Depois do clique no Save: espera a gravação (pendências zeradas) e junta as mensagens.
pub const SAVE_WAIT: &str = concat!(
    "async (pending) => {",
    helpers!(),
    r#"
  const msgs = new Set();
  for (let i = 0; i < 120; i++) {
    await sleep(500);
    [...document.querySelectorAll('.hae-topbox, .topbox, [id^=topBox], .webix_message, .hae-message, .hae-dialog__body')]
      .filter(vis).forEach(e => { const t = e.innerText.trim(); if (t) msgs.add(t.slice(0, 300)); });
    if (dataMap().size === 0 && i >= 4) break;
  }
  return { ok: dataMap().size === 0, pending, left: dataMap().size, messages: [...msgs] };
}"#
);

/// Dispatch, passo 1: marca o "More Actions" do milestone.
pub const MARK_DISPATCH_MENU: &str = concat!(
    "async (du, group) => {",
    helpers!(),
    r#"
  try {
    document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
    const c = ctx(du, group);
    const node = await cellNode(c.t, c.rowId, 'actions_' + c.act);
    const more = node && node.querySelector('a[id^="btnMoreDrop_"]');
    if (!more) return { ok: false, error: 'menu More Actions não encontrado' };
    more.setAttribute('data-tms-click', '1');
    return { ok: true, act: c.act, task: c.task };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Dispatch, passo 2: marca a opção "Dispatch" do menu aberto.
pub const MARK_DISPATCH_ITEM: &str = concat!(
    "(act, task) => {",
    helpers!(),
    r#"
  document.querySelectorAll('[data-tms-click]').forEach(e => e.removeAttribute('data-tms-click'));
  const menu = document.querySelector('#btnStatus_' + act + '_' + task);
  const li = menu && [...menu.querySelectorAll('li')].find(l => vis(l) && l.innerText.trim() === 'Dispatch');
  if (!li) { const options = menu ? [...menu.querySelectorAll('li')].map(l => l.innerText.trim()) : [];
    document.body.click(); return { ok: false, error: 'opção Dispatch indisponível', options }; }
  (li.querySelector('a') || li).setAttribute('data-tms-click', '1');
  return { ok: true };
}"#
);

/// Dispatch, passo 3: junta as mensagens que aparecem depois do clique.
pub const DISPATCH_WAIT: &str = concat!(
    "async () => {",
    helpers!(),
    r#"
  try {
    const msgs = new Set();
    for (let i = 0; i < 16; i++) {
      await sleep(500);
      [...document.querySelectorAll('.hae-topbox, .topbox, [id^=topBox], .webix_message, .hae-message, .hae-dialog__wrapper, .webix_modal_box, .webix_window')]
        .filter(vis).forEach(e => { const t = e.innerText.trim(); if (t) msgs.add(t.slice(0, 400)); });
    }
    return { ok: true, messages: [...msgs] };
  } catch (e) { return { ok: false, error: String(e.message || e) }; }
}"#
);

/// Deixa B2B_MOS logo após as colunas fixas e devolve o retângulo (CSS px,
/// na área visível) que vai do início da grade até o fim de Material On Site.
pub const PRINT_RECT: &str = concat!(
    "async (b2b, mos) => {",
    helpers!(),
    r#"
  if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
  document.body.click();
  const t = grid(); if (!t) return { ok: false, error: 'grade não encontrada' };
  const a1 = groupAct(t, b2b), a2 = groupAct(t, mos);
  if (!a1 || !a2) return { ok: false, error: 'milestones fora do template' };
  const cols = t.config.columns, split = t.config.leftSplit || 0;
  const idx = id => cols.findIndex(c => c.id === id);
  const i1 = idx('anchor_' + a1);
  let lastId = null; cols.forEach(c => { if (c.id.endsWith('_' + a2)) lastId = c.id; });
  const i2 = idx(lastId);
  const from = Math.min(i1, idx('anchor_' + a2)), to = Math.max(i2, idx(lastId));
  let x = 0; for (let i = split; i < from; i++) x += cols[i].width || 0;
  t.scrollTo(x, 0);
  await sleep(1200);
  let w = 0; for (let i = 0; i < split; i++) w += cols[i].width || 0;
  for (let i = from; i <= to; i++) w += cols[i].width || 0;
  const r = t.$view.getBoundingClientRect();
  const head = t.$view.querySelector('.webix_ss_header');
  const hh = head ? head.getBoundingClientRect().height : 60;
  const rh = t.config.rowHeight || 33;
  const h = Math.min(hh + t.count() * rh + 4, r.height);
  return { ok: true, x: r.left, y: r.top, width: Math.min(w + 2, r.width), height: h, zoom: window.devicePixelRatio || 1 };
}"#
);
