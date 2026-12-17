//! Leitura de planilhas com calamine, convertendo células para texto do mesmo
//! jeito que o Python faz com `str()` sobre os valores devolvidos pelo openpyxl
//! (int, float, str, bool, datetime, None).

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use calamine::{Data, Range, Reader, Sheets, open_workbook_auto};

static EMPTY: Data = Data::Empty;

/// Caracteres que o `str.strip()` do Python remove (Py_UNICODE_ISSPACE).
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `s.strip()` do Python.
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(is_py_space)
}

/// `str(valor)` do Python para a célula, ou `None` se a célula está vazia.
pub fn py_str(cell: &Data) -> Option<String> {
    match cell {
        Data::Empty => None,
        Data::String(s) => Some(s.clone()),
        Data::Int(i) => Some(i.to_string()),
        Data::Float(f) => Some(float_str(*f)),
        Data::Bool(b) => Some(if *b { "True" } else { "False" }.to_string()),
        Data::DateTime(dt) => Some(datetime_str(dt)),
        Data::DateTimeIso(s) | Data::DurationIso(s) => Some(s.clone()),
        Data::Error(e) => Some(e.to_string()),
    }
}

/// `not valor` do Python: None, "", 0, 0.0 e False são "falsy".
pub fn is_falsy(cell: &Data) -> bool {
    match cell {
        Data::Empty => true,
        Data::String(s) => s.is_empty(),
        Data::Int(i) => *i == 0,
        Data::Float(f) => *f == 0.0,
        Data::Bool(b) => !*b,
        _ => false,
    }
}

/// `_clean_str` do Python: `str(val).strip()`, vazio para None.
pub fn clean_str(cell: &Data) -> String {
    py_str(cell).map(|s| py_strip(&s).to_string()).unwrap_or_default()
}

/// `_clean_num` do Python: como `clean_str`, sem o sufixo ".0".
pub fn clean_num(cell: &Data) -> String {
    let s = clean_str(cell);
    match s.strip_suffix(".0") {
        Some(t) => t.to_string(),
        None => s,
    }
}

/// O openpyxl devolve `int` quando o número no xlsx não tem ponto decimal
/// (é o que o Excel grava para valores inteiros), e o calamine sempre devolve
/// `Float`. Inteiros "exatos" viram texto sem casa decimal; o resto segue o
/// `repr(float)` do Python.
fn float_str(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{}", f as i64)
    } else {
        py_float_repr(f)
    }
}

/// `repr(float)` do Python: dígitos mais curtos, notação científica quando o
/// expoente decimal sai de (-4, 16].
pub fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let sci = format!("{:e}", f.abs()); // ex.: "1.5e-5", "1e16"
    let (mant, exp) = sci.split_once('e').expect("formato {:e}");
    let exp: i32 = exp.parse().expect("expoente");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let n = digits.len() as i32;
    let decpt = exp + 1;
    let sign = if f < 0.0 { "-" } else { "" };

    let body = if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
        } else if decpt < n {
            format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
        } else {
            format!("{}{}.0", digits, "0".repeat((decpt - n) as usize))
        }
    } else {
        let e = decpt - 1;
        let m = if n > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        format!("{}e{}{:02}", m, if e >= 0 { "+" } else { "-" }, e.abs())
    };
    format!("{sign}{body}")
}

/// `str()` de datetime/time/timedelta do Python para uma data do Excel.
fn datetime_str(dt: &calamine::ExcelDateTime) -> String {
    if dt.is_duration() {
        let total_ms = (dt.as_f64() * 86_400_000.0).round() as i64;
        let days = total_ms.div_euclid(86_400_000);
        let rest = total_ms.rem_euclid(86_400_000) / 1000;
        let hms = format!("{}:{:02}:{:02}", rest / 3600, (rest / 60) % 60, rest % 60);
        return match days {
            0 => hms,
            1 | -1 => format!("{days} day, {hms}"),
            _ => format!("{days} days, {hms}"),
        };
    }
    let (y, mo, d, h, mi, s, ms) = dt.to_ymd_hms_milli();
    let frac = if ms > 0 { format!(".{:06}", ms as u32 * 1000) } else { String::new() };
    if dt.as_f64() < 1.0 {
        // Célula só com hora: openpyxl devolve datetime.time
        format!("{h:02}:{mi:02}:{s:02}{frac}")
    } else {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}{frac}")
    }
}

/// Uma aba lida, acessada por coordenadas absolutas (linha 0 = linha 1 do Excel).
pub struct Sheet {
    range: Range<Data>,
}

impl Sheet {
    pub fn cell(&self, row: u32, col: u32) -> &Data {
        self.range.get_value((row, col)).unwrap_or(&EMPTY)
    }

    /// Número de linhas a partir da linha 1 do Excel (inclui linhas vazias no topo).
    pub fn rows_end(&self) -> u32 {
        self.range.end().map(|(r, _)| r + 1).unwrap_or(0)
    }

    /// Número de colunas a partir da coluna A.
    pub fn cols_end(&self) -> u32 {
        self.range.end().map(|(_, c)| c + 1).unwrap_or(0)
    }
}

pub struct Workbook {
    inner: Sheets<BufReader<File>>,
    path: String,
}

impl Workbook {
    pub fn open(path: &Path) -> Result<Self> {
        let inner = open_workbook_auto(path)
            .with_context(|| format!("Não foi possível abrir a planilha {}", path.display()))?;
        Ok(Self { inner, path: path.display().to_string() })
    }

    pub fn sheet_names(&self) -> Vec<String> {
        self.inner.sheet_names()
    }

    pub fn sheet(&mut self, name: &str) -> Result<Sheet> {
        if !self.sheet_names().iter().any(|s| s == name) {
            return Err(anyhow!("Aba '{}' não encontrada em {}", name, self.path));
        }
        let range = self
            .inner
            .worksheet_range(name)
            .with_context(|| format!("Erro ao ler a aba '{}' de {}", name, self.path))?;
        Ok(Sheet { range })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_como_python() {
        assert_eq!(py_float_repr(0.5), "0.5");
        assert_eq!(py_float_repr(123.456), "123.456");
        assert_eq!(py_float_repr(0.0001), "0.0001");
        assert_eq!(py_float_repr(0.00001), "1e-05");
        assert_eq!(py_float_repr(1e16), "1e+16");
        assert_eq!(py_float_repr(1.5e16), "1.5e+16");
        assert_eq!(py_float_repr(1234567890123456.0), "1234567890123456.0");
        assert_eq!(py_float_repr(-2.5), "-2.5");
        assert_eq!(py_float_repr(100.0), "100.0");
    }

    #[test]
    fn numeros_inteiros_viram_int_do_openpyxl() {
        assert_eq!(clean_num(&Data::Float(20260101000001.0)), "20260101000001");
        assert_eq!(clean_str(&Data::Float(953148.0)), "953148");
        assert_eq!(clean_str(&Data::Float(1.25)), "1.25");
        assert_eq!(clean_num(&Data::String(" 123.0 ".into())), "123");
        assert_eq!(clean_str(&Data::String(" 123.0 ".into())), "123.0");
        assert_eq!(clean_str(&Data::Empty), "");
        assert_eq!(clean_str(&Data::Bool(true)), "True");
    }

    #[test]
    fn falsy_como_python() {
        assert!(is_falsy(&Data::Empty));
        assert!(is_falsy(&Data::String(String::new())));
        assert!(is_falsy(&Data::Float(0.0)));
        assert!(is_falsy(&Data::Int(0)));
        assert!(!is_falsy(&Data::String(" ".into())));
        assert!(!is_falsy(&Data::Float(1.0)));
    }

    #[test]
    fn strip_como_python() {
        assert_eq!(py_strip("\u{a0} abc \u{1f}\t"), "abc");
    }
}
