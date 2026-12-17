# -*- coding: utf-8 -*-
"""
Golden da macro ProcessarWSD (Module1 da MACRO_BOQ): roda a própria macro no
Excel e grava o resultado em tests/fixtures/pr/, para o teste tests/pr.rs
comparar com o tratamento feito em Rust.

  pr_report_fb.xlsm        PR Report real com o prefixo FB2026 na coluna A
                           (como vem da busca FB2026 no WSD)
  pr_report_fb_macro.xlsm  o mesmo depois de: códigos OLD→NEW (aba Sumary, só
                           os que não são New CODE, como a ferramenta faz
                           antes) + macro ProcessarWSD

Uso (Python com openpyxl; Excel instalado):
  python -I -X utf8 tms_tool_rs\\tools\\gen_macro_golden.py
A BOQ usada é tests/fixtures/pr/boq.xlsm (cópia da MACRO_BOQ com a macro).
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.join(os.path.dirname(HERE), "tests", "fixtures", "pr")
PREFIX = "FB2026"


def sheet_entry(z, name):
    wb = z.read("xl/workbook.xml").decode("utf-8")
    rels = z.read("xl/_rels/workbook.xml.rels").decode("utf-8")
    rid = re.search(r'<sheet\b[^>]*name="%s"[^>]*r:id="([^"]+)"' % re.escape(name), wb).group(1)
    target = re.search(r'<Relationship\b[^>]*Id="%s"[^>]*Target="([^"]+)"' % rid, rels)
    if target is None:
        target = re.search(r'<Relationship\b[^>]*Target="([^"]+)"[^>]*Id="%s"' % rid, rels)
    t = target.group(1)
    return t.lstrip("/") if t.startswith("/") else "xl/" + t


def with_prefix(src, dst):
    """Prefixa as células de dados da coluna A do PR Item (texto inline)."""
    with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w") as zout:
        entry = sheet_entry(zin, "PR Item")
        for info in zin.infolist():
            data = zin.read(info.filename)
            if info.filename == entry:
                xml = data.decode("utf-8")
                xml, n = re.subn(r'(<c r="A(?!1")\d+"[^>]*t="inlineStr"><is><t>)(\d+)(</t>)', r"\g<1>%s\2\3" % PREFIX, xml)
                assert n > 0, "nenhuma célula da coluna A prefixada"
                data = xml.encode("utf-8")
            zout.writestr(info, data)


def boq_codes(boq):
    """(New CODEs, OLD→NEW) da aba Sumary, como o _validar_bom_codes do Python."""
    import openpyxl

    ws = openpyxl.load_workbook(boq, read_only=True, data_only=True)["Sumary"]
    new_codes, m = set(), {}
    for r in ws.iter_rows(min_row=2, values_only=True):
        new, old = r[2], r[3]
        if new is None:
            continue
        new = str(new).strip()
        new_codes.add(new)
        if old is not None and str(old).strip() and not str(old).startswith("New BOM"):
            m[str(old).strip()] = new
    return new_codes, m


def convert_codes(path, new_codes, mapping):
    """Troca OLD→NEW só o que não é New CODE (ex.: 8812441621 é New CODE do
    Unified MBB e OLD do Unified FBB: fica como está, como no Python)."""
    import openpyxl

    wb = openpyxl.load_workbook(path, keep_vba=True)
    ws = wb["PR Item"]
    n = 0
    for r in range(2, ws.max_row + 1):
        c = ws.cell(r, 3)
        code = str(c.value).strip() if c.value is not None else ""
        if not code or code in new_codes or code not in mapping:
            continue
        c.value = mapping[code]
        n += 1
    wb.save(path)
    return n


PS = r"""
$ErrorActionPreference = 'Stop'
$xl = New-Object -ComObject Excel.Application
try {
  $xl.Visible = $false; $xl.DisplayAlerts = $false
  $xl.AutomationSecurity = 1   # macros habilitadas só nesta instância
  $boq = $xl.Workbooks.Open('%(boq)s', 0, $true)
  $wsd = $xl.Workbooks.Open('%(wsd)s')
  $xl.Run("'" + $boq.Name + "'!ProcessarWSD", $wsd)
  $wsd.Save()
  $wsd.Close($false); $boq.Close($false)
  'ok'
} finally { $xl.Quit(); [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($xl) }
"""


def main():
    src = os.path.join(FIX, "pr_report.xlsm")
    boq = os.path.join(FIX, "boq.xlsm")
    fb = os.path.join(FIX, "pr_report_fb.xlsm")
    with_prefix(src, fb)
    with tempfile.TemporaryDirectory() as tmp:
        work = os.path.join(tmp, "wsd.xlsm")
        boq_copy = os.path.join(tmp, "boq_macro.xlsm")
        shutil.copy(fb, work)
        shutil.copy(boq, boq_copy)
        n = convert_codes(work, *boq_codes(boq))
        out = subprocess.run(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command", PS % {"boq": boq_copy, "wsd": work}],
            capture_output=True, text=True, timeout=300,
        )
        if "ok" not in out.stdout:
            sys.exit("Excel falhou:\n" + out.stdout + out.stderr)
        shutil.copy(work, os.path.join(FIX, "pr_report_fb_macro.xlsm"))
    print(f"OK: {n} código(s) OLD→NEW antes da macro; golden em {FIX}")


if __name__ == "__main__":
    main()
