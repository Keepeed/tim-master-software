//! Scripts executados dentro da página do E2E. Copiados sem alteração de
//! tms_tool_gui.py (L641-767), exceto onde indicado.

/// Preenche o campo DU ID com o setter nativo (necessário para o Vue reagir).
pub const FILL_DU_ID: &str = r#"
(duValue) => {
    const input = document.querySelector('input[placeholder="Please Input DU ID"]');
    if (!input) return { ok: false, error: 'input not found' };
    const nativeSetter = Object.getOwnPropertyDescriptor(
        window.HTMLInputElement.prototype, 'value'
    ).set;
    nativeSetter.call(input, duValue);
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
    return { ok: true, value: input.value };
}
"#;

/// Abre o painel de busca em 2 estágios: "Search Condition" → "Advanced Search".
pub const CLICK_ADVANCED_SEARCH: &str = r#"
() => {
    if (document.querySelector('input[placeholder="Please Input DU ID"]')) {
        return { ok: true, stage: 'open', already_open: true };
    }
    const sc = document.evaluate(
        '//span[normalize-space(text())="Search Condition"]',
        document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null
    ).singleNodeValue;
    if (sc) {
        sc.click();
        return { ok: false, stage: 'search_condition_clicked', clicked: true };
    }
    const spans = document.querySelectorAll('span');
    for (const s of spans) {
        const txt = s.textContent.trim();
        if (txt === 'Advanced Search') {
            const showMore = s.closest('div.show-more') || s.parentElement;
            if (showMore) showMore.click();
            else s.click();
            return { ok: true, stage: 'advanced', clicked_on: 'span' };
        }
    }
    const showMore = document.querySelector('div.show-more');
    if (showMore) {
        showMore.click();
        return { ok: true, stage: 'advanced', clicked_on: 'div.show-more' };
    }
    return { ok: false, stage: 'not_found' };
}
"#;

pub const DISMISS_POPUPS: &str = r#"
() => {
    const btns = document.querySelectorAll('button');
    const d = [];
    for (const b of btns) {
        const t = b.textContent.trim();
        if (t === 'I Got It' || t === 'Got It' || t === 'Close') {
            const s = window.getComputedStyle(b);
            if (s.display !== 'none' && s.visibility !== 'hidden') { b.click(); d.push(t); }
        }
    }
    return { dismissed: d };
}
"#;

pub const CLICK_SEARCH: &str = r#"
() => {
    const r = document.evaluate('//button[normalize-space(text())="Search"]', document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null);
    if (r.singleNodeValue) { r.singleNodeValue.click(); return { ok: true }; }
    const btns = document.querySelectorAll('button');
    for (const b of btns) { if (b.textContent.trim() === 'Search') { b.click(); return { ok: true }; } }
    return { ok: false };
}
"#;

pub const CLICK_EXPORT: &str = r#"
() => {
    const c = document.querySelector('div.myexport');
    if (c) { const b = c.querySelector('button'); if (b) { b.click(); return { ok: true }; } }
    const btns = document.querySelectorAll('button');
    for (const b of btns) { if (b.textContent.trim() === 'Export') { b.click(); return { ok: true }; } }
    return { ok: false };
}
"#;

pub const CLICK_CONFIRM: &str = r#"
() => {
    const r = document.evaluate('//button[normalize-space(text())="Confirm"]', document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null);
    if (r.singleNodeValue) { r.singleNodeValue.click(); return { ok: true }; }
    const btns = document.querySelectorAll('button');
    for (const b of btns) { if (b.textContent.trim() === 'Confirm') { b.click(); return { ok: true }; } }
    return { ok: false };
}
"#;

/// Link e nome do arquivo na primeira linha da tabela de downloads do User Center.
pub const GET_DOWNLOAD_INFO: &str = r#"
() => {
    const cell = document.querySelector('[data-rowid="row_1"] [data-colid="col_3"] a');
    if (!cell) return { ok: false };
    return { ok: true, href: cell.href, text: cell.textContent.trim() };
}
"#;

/// Novo (não existe no Python): clica no link da linha 1 para o Chrome baixar.
pub const CLICK_DOWNLOAD_LINK: &str = r#"
() => {
    const cell = document.querySelector('[data-rowid="row_1"] [data-colid="col_3"] a');
    if (!cell) return { ok: false };
    cell.click();
    return { ok: true };
}
"#;

/// Fallback do Python: inputs visíveis na página (para diagnóstico).
pub const VISIBLE_INPUTS: &str = r#"
() => {
    const inp = [...document.querySelectorAll('input')];
    return inp.filter(i => {
        const r = i.getBoundingClientRect();
        const s = window.getComputedStyle(i);
        return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none';
    }).map(i => ({placeholder: i.placeholder || '', name: i.name || ''}));
}
"#;

pub const HAS_DU_INPUT: &str = r#"
() => !!document.querySelector('input[placeholder="Please Input DU ID"]')
"#;

/// Login W3 — equivalente aos seletores do `_do_w3_login` (L589-638).
/// O Playwright aceitava `button:has-text(...)`, que não é CSS; aqui vira busca
/// por texto. Preenche com o setter nativo + eventos, como o `fill()`.
pub const W3_FILL_FIELD: &str = r#"
(selectors, value) => {
    for (const sel of selectors) {
        let el = null;
        try { el = document.querySelector(sel); } catch (e) { continue; }
        if (el) {
            el.focus();
            const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
            setter.call(el, value);
            el.dispatchEvent(new Event('input', { bubbles: true }));
            el.dispatchEvent(new Event('change', { bubbles: true }));
            return { ok: true, selector: sel };
        }
    }
    return { ok: false };
}
"#;

pub const W3_CLICK_SUBMIT: &str = r#"
() => {
    // Mesma ordem do Python; 'text' = button:has-text(...) do Playwright.
    const steps = [
        ['css', 'button[type="submit"]'], ['css', 'input[type="submit"]'],
        ['text', 'Login'], ['text', 'Sign In'], ['text', 'Entrar'],
        ['css', '#loginBtn'], ['css', '.login-btn'], ['css', '#w3-login-button'],
        ['css', 'div.w3-login-button'], ['css', 'div[name="Submit"].w3-login-button'],
    ];
    for (const [kind, v] of steps) {
        if (kind === 'css') {
            const el = document.querySelector(v);
            if (el) { el.click(); return { ok: true, selector: v }; }
        } else {
            for (const b of document.querySelectorAll('button')) {
                if (b.textContent.toLowerCase().includes(v.toLowerCase())) {
                    b.click();
                    return { ok: true, selector: 'button:has-text("' + v + '")' };
                }
            }
        }
    }
    return { ok: false };
}
"#;

pub const W3_USER_SELECTORS: [&str; 8] = [
    r#"input[name="userName"]"#,
    r#"input[name="username"]"#,
    r#"input[type="email"]"#,
    r#"input[placeholder*="usuário" i]"#,
    r#"input[placeholder*="user" i]"#,
    r#"input[placeholder*="account" i]"#,
    "#userName",
    "#username",
];

pub const W3_PASSWORD_SELECTORS: [&str; 5] =
    [r#"input[name="password"]"#, r#"input[type="password"]"#, r#"input[name="pwd"]"#, "#password", "#pwd"];

/// Novo: a tela do relatório E2E está carregada (elementos que os scripts acima usam).
pub const E2E_PAGE_READY: &str = r#"() => !!(
    document.querySelector('input[placeholder="Please Input DU ID"], div.show-more, div.myexport')
    || [...document.querySelectorAll('span')].some(s => ['Search Condition', 'Advanced Search'].includes(s.textContent.trim()))
)"#;

/// Novo: há campo de senha visível (formulário de login do W3 na tela).
pub const LOGIN_FORM_VISIBLE: &str = r#"() => [...document.querySelectorAll('input[type="password"]')]
    .some(e => e.offsetParent !== null)"#;
