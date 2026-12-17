# -*- coding: utf-8 -*-
"""
Gera fixtures + golden para os testes de paridade Rust x Python.

Importa as funções reais de tms_tool_gui.py (a versão que vira o .exe),
copia um retrato das planilhas para tests/fixtures/ e grava em
tests/golden/golden.json tudo o que o Python produz a partir delas.

Diferenças intencionais em relação ao Python (correções do plano):
  - Email_Contacts é buscado pelo supplier_full resolvido, não pelo texto digitado.
  - Valores das células da tabela HTML são escapados (&, <, >).

Uso (com o Python que tem as dependências do tms_tool_gui):
  "D:\\Program Files\\GDEClaw\\python.exe" tms_tool_rs\\tools\\gen_golden.py
"""
import glob
import hashlib
import html
import json
import os
import shutil
import sys
from datetime import date, timedelta

HERE = os.path.dirname(os.path.abspath(__file__))
RS_DIR = os.path.dirname(HERE)
PROJECT = os.path.dirname(RS_DIR)
FIX = os.path.join(RS_DIR, "tests", "fixtures")
GOLD = os.path.join(RS_DIR, "tests", "golden")

sys.path.insert(0, PROJECT)
import tms_tool_gui as T  # noqa: E402


def _sha(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def copy_fixtures():
    if os.path.isdir(FIX):
        shutil.rmtree(FIX)
    os.makedirs(os.path.join(FIX, "e2e"))
    shutil.copy2(os.path.join(PROJECT, "Contatos_MOS.xlsx"), os.path.join(FIX, "Contatos_MOS.xlsx"))
    spazio = sorted(glob.glob(os.path.join(PROJECT, "Spazio*.xlsx")))[-1]
    shutil.copy2(spazio, os.path.join(FIX, os.path.basename(spazio)))

    sources = sorted(glob.glob(os.path.join(PROJECT, "E2E Export", "**", "*.xlsx"), recursive=True))
    sources += sorted(glob.glob(os.path.join(PROJECT, "GaussBrazilE2EData_*.xlsx")))
    seen = set()
    exports = []
    for src in sources:
        digest = _sha(src)
        if digest in seen:
            continue
        seen.add(digest)
        rel = os.path.relpath(src, PROJECT)
        name = rel.replace("E2E Export" + os.sep, "").replace(os.sep, "_").replace(" ", "_")
        dst = os.path.join(FIX, "e2e", name)
        shutil.copy2(src, dst)
        exports.append("e2e/" + name)
    return os.path.basename(spazio), exports


def escape_rows(rows):
    return [{k: html.escape(v, quote=False) for k, v in r.items()} for r in rows]


def run_tasks(tasks, e2e_rows, spazio_full, subcon_dict, email_contacts, common_config):
    """Replica run_pipeline() passos 5 (montagem) sem export, move ou Outlook."""
    results = []
    for t in tasks:
        entry = T.resolve_supplier(t["supplier"], subcon_dict, email_contacts)
        email_contact = email_contacts.get(entry["supplier_full"].strip().lower(), {})
        du_set = set(t["du_list"])
        filtered = [r for r in e2e_rows if r["du_id"] in du_set]
        if not filtered:
            results.append({"supplier": t["supplier"], "skipped": True})
            continue
        targets = set(r["site_id"] for r in e2e_rows)
        spazio = {k: v for k, v in spazio_full.items() if k in targets}
        rows = T._build_table_rows(filtered, spazio, entry, t["mos_desired"], t["mw_wl"])
        email = T._compose_email(common_config, entry, email_contact,
                                 t["mw_wl"], t["mos_desired"], escape_rows(rows))
        results.append({"supplier": t["supplier"], "skipped": False,
                        "table_rows": rows, "email": email})
    return results


def date_cases():
    inputs = []
    d = date(2024, 12, 20)
    while d <= date(2027, 1, 10):
        inputs.append(d.strftime("%d/%m/%Y"))
        d += timedelta(days=1)
    inputs += [
        "1/9/2026", "01/9/2026", "1/09/2026", "  02/09/2026  ", "9/12/2026",
        "31-08-2026", "31/02/2026", "2026-08-31", "", "00/09/2026", "32/01/2026",
        "01/13/2026", "01/00/2026", "01/09/26", "01/09/02026", "001/09/2026",
        "1/1/0001", "29/02/2028", "29/02/2027", "abc", "01/09/2026x",
    ]
    out = []
    for s in inputs:
        try:
            out.append({"input": s, "week": T.iso_week_from_date(s), "fmt": T.mos_desired_fmt(s)})
        except Exception:
            out.append({"input": s, "error": True})
    return out


def resolve_cases(subcon_dict, email_contacts):
    inputs = set()
    for k, v in subcon_dict.items():
        inputs.update([v["supplier_full"], v["supplier_full"].upper(), k,
                       v["supplier_short"], v["supplier_short"].lower(),
                       v["supplier_full"] + " Ltda", v["supplier_full"][:4]])
    inputs.update(["", "a", "xyz", "Telequipe Ltda", "call", "Diarte", "  calltercon  ", "Nova"])
    out = []
    for s in sorted(inputs):
        try:
            r = T.resolve_supplier(s, subcon_dict, email_contacts)
            out.append({"input": s, "result": r["supplier_full"] if r else None, "error": False})
        except ValueError:
            out.append({"input": s, "result": None, "error": True})
    return out


def main():
    spazio_name, exports = copy_fixtures()
    T.CONTACTS_PATH = os.path.join(FIX, "Contatos_MOS.xlsx")
    T.SPAZIO_PATH = os.path.join(FIX, spazio_name)

    subcon_dict, email_contacts, common_config = T.load_contacts()
    supplier_keys = list(subcon_dict.keys())
    spazio_full = T.build_spazio_lookup_full()

    golden = {
        "spazio_file": spazio_name,
        "contacts": {
            "subcon_dict": subcon_dict,
            "email_contacts": email_contacts,
            "common_config": common_config,
        },
        "resolve_supplier": resolve_cases(subcon_dict, email_contacts),
        "dates": date_cases(),
        "oc": [],
        "spazio": {"count": len(spazio_full), "entries": {}},
        "exports": [],
    }

    # Amostra fixa do Spazio: 30 primeiras + 30 últimas chaves (ordem de inserção)
    keys = list(spazio_full.keys())
    for k in keys[:30] + keys[-30:]:
        golden["spazio"]["entries"][k] = spazio_full[k]

    oc_inputs = {"", "abc", "X@", "X@12a", "A@1@2", "SR-ABCD01_KEY@1234567_MAIN_00A0000000000G_PR"}
    special_chars = set()

    # Cenário "benchmark" (DUs reais): tests/fixtures/benchmark_tasks.json, fora do git.
    bench_file = os.path.join(FIX, "benchmark_tasks.json")
    benchmark_tasks = []
    if os.path.isfile(bench_file):
        with open(bench_file, encoding="utf-8") as f:
            benchmark_tasks = json.load(f)

    for rel in exports:
        path = os.path.join(FIX, rel.replace("/", os.sep))
        entry = {"file": rel, "error": None, "rows": [], "scenarios": []}
        try:
            rows = T._parse_e2e(path)
        except Exception as e:
            entry["error"] = str(e)
            golden["exports"].append(entry)
            continue
        entry["rows"] = rows
        for r in rows:
            oc_inputs.add(r.get("du_name", ""))
            for v in r.values():
                if any(c in v for c in "&<>"):
                    special_chars.add(rel)
        for r in rows:
            golden["spazio"]["entries"].setdefault(r["site_id"], spazio_full.get(r["site_id"]))

        dus = list(dict.fromkeys(r["du_id"] for r in rows))
        rotating = ["31/12/2026", "1/1/2027", "15/06/2026"]
        half = max(1, len(dus) // 2)
        per_du = {du: rotating[i % 3] for i, du in enumerate(dus) if i % 2 == 0}
        scenarios = [
            ("single_date_all", [{"supplier": supplier_keys[0], "du_list": dus,
                                  "mw_wl": "MW", "mos_desired": "02/09/2026"}]),
            ("split_per_du_dates", [
                {"supplier": supplier_keys[1 % len(supplier_keys)], "du_list": dus[:half],
                 "mw_wl": "WL", "mos_desired": per_du},
                {"supplier": supplier_keys[2 % len(supplier_keys)], "du_list": dus[half:],
                 "mw_wl": "MW", "mos_desired": per_du},
            ]),
        ]
        if benchmark_tasks and set(benchmark_tasks[0]["du_list"]) & set(dus):
            scenarios.append(("benchmark", benchmark_tasks))
        for name, tasks in scenarios:
            entry["scenarios"].append({
                "name": name,
                "tasks": tasks,
                "results": run_tasks(tasks, rows, spazio_full, subcon_dict,
                                     email_contacts, common_config),
            })
        golden["exports"].append(entry)

    golden["oc"] = [{"du_name": s, "oc": T.extract_oc_from_du_name(s)} for s in sorted(oc_inputs)]

    os.makedirs(GOLD, exist_ok=True)
    out = os.path.join(GOLD, "golden.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump(golden, f, ensure_ascii=False, indent=1)

    ok = sum(1 for e in golden["exports"] if not e["error"])
    print(f"fixtures: {FIX}")
    print(f"golden:   {out}")
    print(f"exports: {len(exports)} únicos, {ok} parseáveis, {len(exports) - ok} com erro")
    print(f"spazio: {golden['spazio']['count']} entradas")
    print(f"exports com &,<,> nos dados: {sorted(special_chars) or 'nenhum'}")


if __name__ == "__main__":
    main()
