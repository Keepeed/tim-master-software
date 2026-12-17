//! Edição cirúrgica de planilhas .xlsx/.xlsm: só o XML de uma aba é
//! reescrito; o resto do pacote (macros `vbaProject.bin`, estilos, imagens,
//! comentários) é copiado byte a byte. O Python abria e regravava o arquivo
//! inteiro com o openpyxl, o que apagava as macros do PR Report.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

type Archive = ZipArchive<BufReader<File>>;

fn open(path: &Path) -> Result<Archive> {
    let file = File::open(path).with_context(|| format!("Não foi possível abrir {}", path.display()))?;
    ZipArchive::new(BufReader::new(file)).with_context(|| format!("{} não é uma planilha válida", path.display()))
}

fn read_entry(zip: &mut Archive, name: &str) -> Result<String> {
    let mut f = zip.by_name(name).with_context(|| format!("'{name}' ausente na planilha"))?;
    let mut s = String::new();
    f.read_to_string(&mut s).with_context(|| format!("Lendo '{name}'"))?;
    Ok(s)
}

/// Valor do atributo `name` numa tag XML (`<sheet name="PR Item" r:id="rId4"/>`).
pub fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let mut from = 0;
    while let Some(pos) = tag[from..].find(&key) {
        let start = from + pos;
        let preceded_by_space = start > 0 && tag.as_bytes()[start - 1].is_ascii_whitespace();
        if preceded_by_space {
            let value_start = start + key.len();
            let end = tag[value_start..].find('"')? + value_start;
            return Some(&tag[value_start..end]);
        }
        from = start + key.len();
    }
    None
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Letra(s) da coluna a partir do índice 0 (0 → "A", 26 → "AA").
pub fn col_letter(mut idx: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (idx % 26) as u8);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).expect("ASCII")
}

/// Índice 0 da coluna a partir das letras ("A" → 0, "AA" → 26).
pub fn col_index(letters: &str) -> Option<u32> {
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(letters.bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1)) - 1)
}

static SHEET_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<sheet\b[^>]*>").unwrap());
static REL_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<Relationship\b[^>]*>").unwrap());

/// Caminho, dentro do pacote, do XML da aba (ex.: "xl/worksheets/sheet4.xml").
fn resolve_sheet(workbook_xml: &str, rels_xml: &str, sheet: &str) -> Result<String> {
    let mut names = Vec::new();
    let rid = SHEET_TAG
        .find_iter(workbook_xml)
        .map(|m| m.as_str())
        .find_map(|tag| {
            let name = xml_unescape(attr(tag, "name")?);
            let found = name == sheet;
            names.push(name);
            found.then(|| attr(tag, "r:id").map(str::to_string)).flatten()
        })
        .ok_or_else(|| anyhow!("Aba '{sheet}' não encontrada (abas: {})", names.join(", ")))?;
    let target = REL_TAG
        .find_iter(rels_xml)
        .map(|m| m.as_str())
        .find(|tag| attr(tag, "Id") == Some(rid.as_str()))
        .and_then(|tag| attr(tag, "Target"))
        .ok_or_else(|| anyhow!("Relação {rid} da aba '{sheet}' não encontrada"))?;
    Ok(match target.strip_prefix('/') {
        Some(abs) => abs.to_string(),
        None => format!("xl/{target}"),
    })
}

/// Arquivo temporário ao lado do destino (o rename final fica no mesmo disco).
fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// Reescreve o XML da aba `sheet` com `edit` e grava o pacote no mesmo caminho.
/// As demais entradas são copiadas sem descompactar (`raw_copy_file`).
pub fn rewrite_sheet<T>(path: &Path, sheet: &str, edit: impl FnOnce(&str) -> Result<(String, T)>) -> Result<T> {
    let mut zip = open(path)?;
    let workbook = read_entry(&mut zip, "xl/workbook.xml")?;
    let rels = read_entry(&mut zip, "xl/_rels/workbook.xml.rels")?;
    let entry = resolve_sheet(&workbook, &rels, sheet)?;
    let original = read_entry(&mut zip, &entry)?;
    let (new_xml, out) = edit(&original)?;

    let tmp = temp_path(path);
    let result = (|| -> Result<()> {
        let mut w = ZipWriter::new(File::create(&tmp).with_context(|| format!("Criando {}", tmp.display()))?);
        for i in 0..zip.len() {
            let file = zip.by_index_raw(i)?;
            let name = file.name()?.to_string();
            if name == entry {
                let mut options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
                if let Some(t) = file.last_modified() {
                    options = options.last_modified_time(t);
                }
                drop(file);
                w.start_file(name, options)?;
                w.write_all(new_xml.as_bytes())?;
            } else {
                w.raw_copy_file(file)?;
            }
        }
        w.finish()?;
        Ok(())
    })();
    drop(zip);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context(format!("Gravando {}", path.display())));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow!(e)).with_context(|| {
            format!("Não foi possível gravar {} (o arquivo está aberto no Excel?)", path.display())
        });
    }
    Ok(out)
}

/// `<c ...>...</c>` ou `<c .../>`; grupo 1 = atributos, grupo 3 = conteúdo.
static CELL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<c\b([^>]*?)(/>|>(.*?)</c>)").unwrap());
static T_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\st="[^"]*""#).unwrap());

fn inline_cell(attrs_without_t: &str, value: &str) -> String {
    let space = if value.trim() != value { " xml:space=\"preserve\"" } else { "" };
    format!("<c{attrs_without_t} t=\"inlineStr\"><is><t{space}>{}</t></is></c>", xml_escape(value))
}

/// Troca o valor das células (`"C5" → "8800000002"`). Célula numérica recebe
/// número se o novo valor também for só dígitos; as demais viram texto inline.
/// Células com fórmula não são alteradas e voltam na lista de puladas.
pub fn set_cells(xml: &str, edits: &HashMap<String, String>) -> Result<(String, Vec<String>)> {
    let mut skipped = Vec::new();
    let mut done = 0usize;
    let out = CELL.replace_all(xml, |caps: &regex::Captures| {
        let whole = caps[0].to_string();
        let attrs = &caps[1];
        let Some(value) = attr(attrs, "r").and_then(|r| edits.get(r)) else {
            return whole;
        };
        done += 1;
        let body = caps.get(3).map(|m| m.as_str()).unwrap_or("");
        if body.contains("<f") {
            skipped.push(attr(attrs, "r").unwrap_or("?").to_string());
            return whole;
        }
        let kind = attr(attrs, "t").unwrap_or("n");
        let rest = T_ATTR.replace_all(attrs, "").into_owned();
        let numeric = kind == "n" && !value.is_empty() && value.len() <= 15 && value.bytes().all(|b| b.is_ascii_digit());
        if numeric { format!("<c{rest}><v>{value}</v></c>") } else { inline_cell(&rest, value) }
    });
    if done != edits.len() {
        let mut missing: Vec<&String> =
            edits.keys().filter(|k| !CELL.captures_iter(xml).any(|c| attr(&c[1], "r") == Some(k.as_str()))).collect();
        missing.sort();
        bail!("Células não encontradas na aba: {missing:?}");
    }
    Ok((out.into_owned(), skipped))
}

static ROW_NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<row\b[^>]*?\sr="(\d+)""#).unwrap());
static DIMENSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<dimension\s+ref="([A-Z]+)(\d+)(?::([A-Z]+)(\d+))?"\s*/>"#).unwrap());

/// Acrescenta linhas (texto inline) depois da última linha da aba.
/// Devolve o XML e o número (Excel) da primeira linha acrescentada.
pub fn append_rows(xml: &str, rows: &[Vec<String>]) -> Result<(String, u32)> {
    let last = ROW_NUM.captures_iter(xml).filter_map(|c| c[1].parse::<u32>().ok()).max().unwrap_or(0);
    let first = last + 1;
    let width = rows.iter().map(Vec::len).max().unwrap_or(0) as u32;
    let mut block = String::new();
    for (i, row) in rows.iter().enumerate() {
        let r = first + i as u32;
        block.push_str(&format!("<row r=\"{r}\">"));
        for (j, value) in row.iter().enumerate() {
            if !value.is_empty() {
                block.push_str(&inline_cell(&format!(" r=\"{}{r}\"", col_letter(j as u32)), value));
            }
        }
        block.push_str("</row>");
    }
    let mut out = if let Some(pos) = xml.rfind("</sheetData>") {
        format!("{}{block}{}", &xml[..pos], &xml[pos..])
    } else if xml.contains("<sheetData/>") {
        xml.replacen("<sheetData/>", &format!("<sheetData>{block}</sheetData>"), 1)
    } else {
        bail!("Aba sem <sheetData>");
    };
    if !rows.is_empty()
        && let Some(c) = DIMENSION.captures(&out)
    {
        let start = format!("{}{}", &c[1], &c[2]);
        let end_col = c.get(3).map(|m| m.as_str()).unwrap_or(&c[1]);
        let end_idx = col_index(end_col).unwrap_or(0).max(width.saturating_sub(1));
        let new_ref = format!("<dimension ref=\"{start}:{}{}\"/>", col_letter(end_idx), first + rows.len() as u32 - 1);
        out = out.replacen(&c[0].to_string(), &new_ref, 1);
    }
    Ok((out, first))
}

/// `<row ...>...</row>` ou `<row .../>`.
static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<row\b[^>]*?(?:/>|>.*?</row>)").unwrap());
static ROW_R: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^(<row\b[^>]*?\sr=")(\d+)(")"#).unwrap());
static CELL_R: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(<c\b[^>]*?\sr=")([A-Z]+)(\d+)(")"#).unwrap());

/// Elementos com referências a linhas que ficariam erradas depois da exclusão.
const ROW_REFS: [&str; 7] =
    ["<mergeCell ", "<autoFilter", "<dataValidation ", "<conditionalFormatting", "<hyperlink ", "<tablePart ", "<f"];

/// Exclui linhas inteiras (números do Excel) e sobe as de baixo, como o
/// `Rows.Delete` da macro. Recusa abas com fórmulas, mesclagens, filtros,
/// validações, formatação condicional, hyperlinks ou tabelas, cujas
/// referências ficariam erradas (o PR Report do WSD não tem nenhum deles).
pub fn delete_rows(xml: &str, rows: &std::collections::BTreeSet<u32>) -> Result<String> {
    if rows.is_empty() {
        return Ok(xml.to_string());
    }
    if let Some(found) = ROW_REFS.iter().find(|tag| xml.contains(*tag)) {
        bail!("A aba tem '{}': excluir linhas deixaria referências erradas.", found.trim_start_matches('<').trim());
    }
    let (start, end) = match (xml.find("<sheetData>"), xml.rfind("</sheetData>")) {
        (Some(s), Some(e)) => (s + "<sheetData>".len(), e),
        _ => bail!("Aba sem linhas (<sheetData>)"),
    };
    let shift = |r: u32| r - rows.range(..r).count() as u32;
    let mut body = String::with_capacity(end - start);
    let mut last = start;
    let mut last_row = 0;
    for m in ROW.find_iter(&xml[start..end]) {
        let tag = m.as_str();
        body.push_str(&xml[last..start + m.start()]);
        last = start + m.end();
        let r: u32 = ROW_R
            .captures(tag)
            .and_then(|c| c[2].parse().ok())
            .ok_or_else(|| anyhow!("Linha sem número (atributo r) na aba"))?;
        if rows.contains(&r) {
            continue;
        }
        let new_r = shift(r);
        last_row = new_r;
        if new_r == r {
            body.push_str(tag);
            continue;
        }
        let tag = ROW_R.replace(tag, |c: &regex::Captures| format!("{}{new_r}{}", &c[1], &c[3]));
        let tag = CELL_R.replace_all(&tag, |c: &regex::Captures| format!("{}{}{new_r}{}", &c[1], &c[2], &c[4]));
        body.push_str(&tag);
    }
    body.push_str(&xml[last..end]);
    let mut out = format!("{}{body}{}", &xml[..start], &xml[end..]);
    if let Some(c) = DIMENSION.captures(&out)
        && let Some(end_col) = c.get(3)
    {
        let new_ref = format!("<dimension ref=\"{}{}:{}{}\"/>", &c[1], &c[2], end_col.as_str(), last_row.max(1));
        out = out.replacen(&c[0].to_string(), &new_ref, 1);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclui_linhas_e_renumera() {
        let xml = concat!(
            r#"<worksheet><dimension ref="A1:C5"/><sheetData>"#,
            r#"<row r="1" spans="1:3"><c r="A1" t="inlineStr"><is><t>h</t></is></c></row>"#,
            r#"<row r="2"><c r="A2"><v>2</v></c><c r="C2"><v>22</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>3</v></c></row>"#,
            r#"<row r="4" ht="15"><c r="A4"><v>4</v></c><c r="B4" s="1"/></row>"#,
            r#"<row r="5"/>"#,
            r#"</sheetData><legacyDrawing r:id="rId2"/></worksheet>"#
        );
        let out = delete_rows(xml, &[2, 4].into()).unwrap();
        assert!(out.contains(r#"<row r="1" spans="1:3"><c r="A1""#));
        assert!(out.contains(r#"<row r="2"><c r="A2"><v>3</v></c></row>"#));
        assert!(out.contains(r#"<row r="3"/>"#));
        assert!(!out.contains("<v>4</v>") && !out.contains("<v>22</v>"));
        assert!(out.contains(r#"<dimension ref="A1:C3"/>"#));
        assert!(out.ends_with(r#"</sheetData><legacyDrawing r:id="rId2"/></worksheet>"#));
        assert_eq!(delete_rows(xml, &Default::default()).unwrap(), xml);

        let merged = xml.replace("</sheetData>", "</sheetData><mergeCells><mergeCell ref=\"A3:B3\"/></mergeCells>");
        assert!(delete_rows(&merged, &[2].into()).unwrap_err().to_string().contains("mergeCell"));
    }

    #[test]
    fn letras_de_coluna() {
        for (i, l) in [(0, "A"), (2, "C"), (25, "Z"), (26, "AA"), (97, "CT"), (701, "ZZ"), (702, "AAA")] {
            assert_eq!(col_letter(i), l);
            assert_eq!(col_index(l), Some(i));
        }
        assert_eq!(col_index("a"), None);
    }

    #[test]
    fn atributos() {
        let tag = r#"<sheet name="PR &amp; Item" sheetId="10" r:id="rId4"/>"#;
        assert_eq!(attr(tag, "name"), Some("PR &amp; Item"));
        assert_eq!(attr(tag, "r:id"), Some("rId4"));
        assert_eq!(attr(tag, "id"), None); // não confunde com r:id
        assert_eq!(attr(r#"<c r="C2" s="18">"#, "r"), Some("C2"));
    }

    #[test]
    fn aba_pelo_nome() {
        let wb = r#"<sheets><sheet name="A" sheetId="1" r:id="rId1"/><sheet name="PR Item" sheetId="10" r:id="rId4"/></sheets>"#;
        let rels = r#"<Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId4" Target="/xl/worksheets/sheet4.xml"/>"#;
        assert_eq!(resolve_sheet(wb, rels, "PR Item").unwrap(), "xl/worksheets/sheet4.xml");
        assert_eq!(resolve_sheet(wb, rels, "A").unwrap(), "xl/worksheets/sheet1.xml");
        assert!(resolve_sheet(wb, rels, "X").unwrap_err().to_string().contains("PR Item"));
    }

    #[test]
    fn troca_celulas() {
        let xml = concat!(
            r#"<sheetData><row r="1"><c r="C1" s="15" t="s"><v>56</v></c></row>"#,
            r#"<row r="2"><c r="C2" s="18" t="inlineStr"><is><t>8800000001</t></is></c><c r="D2" s="1"/></row>"#,
            r#"<row r="3"><c r="C3" s="2"><v>8800000003</v></c></row>"#,
            r#"<row r="4"><c r="C4"><f>A1</f><v>1</v></c></row></sheetData>"#
        );
        let edits: HashMap<String, String> =
            [("C2", "8800000002"), ("C3", "8800000004"), ("C4", "x"), ("D2", "a<b")].map(|(a, b)| (a.into(), b.into())).into();
        let (out, skipped) = set_cells(xml, &edits).unwrap();
        assert!(out.contains(r#"<c r="C2" s="18" t="inlineStr"><is><t>8800000002</t></is></c>"#));
        assert!(out.contains(r#"<c r="C3" s="2"><v>8800000004</v></c>"#)); // continua número
        assert!(out.contains(r#"<c r="D2" s="1" t="inlineStr"><is><t>a&lt;b</t></is></c>"#));
        assert!(out.contains("<f>A1</f>")); // fórmula preservada
        assert_eq!(skipped, vec!["C4".to_string()]);
        assert!(out.contains(r#"<c r="C1" s="15" t="s"><v>56</v></c>"#)); // intocada

        let missing: HashMap<String, String> = [("Z9".to_string(), "1".to_string())].into();
        assert!(set_cells(xml, &missing).is_err());
    }

    #[test]
    fn acrescenta_linhas() {
        let xml = r#"<worksheet><dimension ref="A1:J2"/><sheetData><row r="1" spans="1:10"><c r="A1"/></row><row r="2"><c r="A2"/></row></sheetData></worksheet>"#;
        let rows = vec![vec!["x".to_string(), String::new(), "y & z".to_string()], vec!["w".to_string()]];
        let (out, first) = append_rows(xml, &rows).unwrap();
        assert_eq!(first, 3);
        assert!(out.contains(r#"<row r="3"><c r="A3" t="inlineStr"><is><t>x</t></is></c><c r="C3" t="inlineStr"><is><t>y &amp; z</t></is></c></row>"#));
        assert!(out.contains(r#"<row r="4"><c r="A4" t="inlineStr"><is><t>w</t></is></c></row></sheetData>"#));
        assert!(out.contains(r#"<dimension ref="A1:J4"/>"#));

        let (empty, first) = append_rows("<worksheet><sheetData/></worksheet>", &rows).unwrap();
        assert_eq!(first, 1);
        assert!(empty.contains("<sheetData><row r=\"1\">"));
    }
}
