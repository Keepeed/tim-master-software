//! Composição do email (porte de `_compose_email` e `_build_html` do tms_tool_gui.py).
//! O HTML é byte a byte o do Python, exceto pelo escape de &, < e > nos valores
//! das células.

use serde::{Deserialize, Serialize};

use crate::contacts::{Contacts, EmailContact, SubconEntry};
use crate::table::{TABLE_COLUMNS, TableRow};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Email {
    pub subject: String,
    pub to: String,
    pub cc: String,
    pub body: String,
}

/// `html.escape(s, quote=False)`.
pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn header_color(col: &str) -> &'static str {
    match col {
        "Invoice #" => "#2E8B8B",
        "DN" => "#556B2F",
        "Type Infra" | "Holder" | "Station_ID" => "#2683C6",
        _ => "#2F5496",
    }
}

const NOWRAP: [&str; 9] =
    ["OC", "DU ID", "Invoice #", "DN", "Site ID", "WEEK", "MOS Desired", "Hour Desired", "Station_ID"];

pub fn build_html(rows: &[TableRow]) -> String {
    let mut sorted: Vec<&TableRow> = rows.iter().collect();
    sorted.sort_by(|a, b| a.du_id.cmp(&b.du_id)); // estável, como o sorted() do Python

    let mut html = String::from(
        "<table border=\"1\" cellspacing=\"0\" cellpadding=\"3\" style=\"border-collapse:collapse;font-family:Calibri;font-size:10pt;table-layout:auto;width:110%;text-align:center;\">\n  <thead><tr>",
    );
    for c in TABLE_COLUMNS {
        html.push_str(&format!(
            "<th style=\"background-color:{};color:white;white-space:nowrap;text-align:center;\">{}</th>",
            header_color(c),
            c
        ));
    }
    html.push_str("</tr></thead>\n  <tbody>\n");
    for (i, r) in sorted.iter().enumerate() {
        let bg = if i % 2 == 0 { " style=\"background-color:#DCE6F5;\"" } else { "" };
        html.push_str(&format!("    <tr{bg}>"));
        for c in TABLE_COLUMNS {
            let style = if c == "Hour Desired" {
                " style=\"white-space:nowrap;text-align:center;font-weight:bold;color:#003366;\""
            } else if NOWRAP.contains(&c) {
                " style=\"white-space:nowrap;text-align:center;\""
            } else {
                " style=\"text-align:center;\""
            };
            html.push_str(&format!("<td{style}>{}</td>", escape_text(r.get(c))));
        }
        html.push_str("</tr>\n");
    }
    html.push_str("  </tbody>\n</table>");
    html
}

fn newlines_to_br(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "<br>\n")
}

pub fn compose_email(
    contacts: &Contacts,
    subcon: &SubconEntry,
    extra: &EmailContact,
    mw_wl: &str,
    rows: &[TableRow],
) -> Email {
    let supplier_short = subcon.supplier_short.as_str();
    let common_name = contacts.config("Common_Contact_Name");
    let common_email = contacts.config("Common_Contact_Email");
    let supplier_email = subcon.supplier_email.as_str();

    let subject = contacts
        .config("Email_Subject_Template")
        .replace("{mw_wl}", mw_wl)
        .replace("{supplier_short}", supplier_short);

    let to: Vec<&str> =
        [common_email, supplier_email, extra.to.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    let cc: Vec<&str> =
        [contacts.config("Default_CC"), extra.cc.as_str()].into_iter().filter(|s| !s.is_empty()).collect();

    let mut intro = contacts.config("Email_Body_Intro").to_string();
    if !common_email.is_empty() {
        intro = intro.replace(
            "@{common_name}",
            &format!("<a href=\"mailto:{common_email}\">@{common_name}</a>"),
        );
    }
    if !supplier_email.is_empty() {
        intro = intro.replace(
            "@{supplier_email}",
            &format!("<a href=\"mailto:{supplier_email}\">@{supplier_email}</a>"),
        );
    }
    let intro = newlines_to_br(&intro);
    let outro = newlines_to_br(contacts.config("Email_Body_Outro"));
    let table = build_html(rows);

    let body = format!(
        "<html><body style=\"font-family:Calibri;font-size:10pt;\">\n<p>{intro}</p><br>\n{table}<br>\n{PRINT_PLACEHOLDER}<br>\n<p>{outro}</p></body></html>"
    );

    Email { subject, to: to.join("; "), cc: cc.join("; "), body }
}

/// Lembrete no corpo do email onde vai o print do ISDP (Rollout Plan).
pub const PRINT_PLACEHOLDER: &str = "<p style=\"color:red;font-weight:bold;\">[ADICIONAR PRINT DA TASK NO ROLLOUT]</p>";

/// Troca o lembrete pela imagem anexada com Content-ID `cid` (ou coloca a
/// imagem antes do fim do corpo, se o lembrete não estiver lá).
pub fn with_inline_image(body: &str, cid: &str) -> String {
    let img = format!("<p><img src=\"cid:{cid}\" alt=\"Print ISDP - milestones\"></p>");
    if body.contains(PRINT_PLACEHOLDER) {
        body.replacen(PRINT_PLACEHOLDER, &img, 1)
    } else if let Some(i) = body.rfind("</body>") {
        format!("{}{img}{}", &body[..i], &body[i..])
    } else {
        format!("{body}{img}")
    }
}

/// Nome de arquivo .msg a partir do assunto (remove `\ / : * ? " < > |`).
pub fn safe_filename(subject: &str) -> String {
    subject.chars().filter(|c| !"\\/:*?\"<>|".contains(*c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_seguro() {
        assert_eq!(safe_filename("A/B: C*?\"<>|\\D"), "AB CD");
    }

    #[test]
    fn imagem_no_lugar_do_lembrete() {
        let body = format!("<html><body><p>a</p>{PRINT_PLACEHOLDER}<br><p>b</p></body></html>");
        let out = with_inline_image(&body, "isdp_1.png");
        assert!(!out.contains("ADICIONAR PRINT"));
        assert!(out.contains("<p>a</p><p><img src=\"cid:isdp_1.png\""));
        let out = with_inline_image("<html><body><p>x</p></body></html>", "c");
        assert_eq!(out, "<html><body><p>x</p><p><img src=\"cid:c\" alt=\"Print ISDP - milestones\"></p></body></html>");
    }

    #[test]
    fn escape() {
        assert_eq!(escape_text("A & B <x>"), "A &amp; B &lt;x&gt;");
    }
}
