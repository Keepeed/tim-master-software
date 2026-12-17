# -*- coding: utf-8 -*-
"""
Golden da Emissão de PR: roda o gerar_template_wsd original do automation-tool
sobre um export do Rollout de tests/fixtures/pr/ e grava, na mesma pasta:

  template_case.json        entrada usada (requester, blocos de supplier, DUs)
  template_python_case.xlsx o Template WSD que o Python gerou

O teste tests/pr.rs monta o mesmo template em Rust e compara célula a célula.

Uso (com o Python que tem pandas/openpyxl):
  python -I -X utf8 tms_tool_rs\\tools\\gen_pr_golden.py <pasta do automation-tool>
"""
import json
import re
import os
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.join(os.path.dirname(HERE), "tests", "fixtures", "pr")
if len(sys.argv) < 2:
    sys.exit("uso: gen_pr_golden.py <pasta do automation-tool>")
TOOL = sys.argv[1]
sys.path.insert(0, TOOL)

from core.template_wsd import gerar_template_wsd  # noqa: E402

ROLLOUT = "rollout_afa252c7.xlsx"
REQUESTER = "x00000000"
# Dois suppliers: as duas primeiras DUs do export e uma que não está nele (sai
# com campos vazios) no primeiro; o resto do export no segundo.
SUPPLIERS = ["BRASIL SERVICE TELECOM LTDA", "SIMPROTEL TELECOMUNICACOES LTDA"]
DU_FORA = "20260101000000"


def main():
    import openpyxl

    ws = openpyxl.load_workbook(os.path.join(FIX, ROLLOUT), read_only=True)["Site Rollout Plan"]
    # Só DUs de verdade (a linha 2 do export tem um =SUBTOTAL na coluna A).
    all_dus = [str(r[0]) for r in ws.iter_rows(min_row=2, values_only=True) if re.fullmatch(r"\d{14}", str(r[0]))]
    blocks = [(SUPPLIERS[0], all_dus[:2] + [DU_FORA]), (SUPPLIERS[1], all_dus[2:])]

    dus = [d for _, ds in blocks for d in ds]
    du_to_supplier = {d: s for s, ds in blocks for d in ds}
    with tempfile.TemporaryDirectory() as tmp:
        caminho, _ = gerar_template_wsd(tmp, dus, os.path.join(FIX, ROLLOUT), REQUESTER, du_to_supplier)
        shutil.copy(caminho, os.path.join(FIX, "template_python_case.xlsx"))
    case = {
        "rollout": ROLLOUT,
        "requester": REQUESTER,
        "blocks": [{"supplier": s, "dus": ds} for s, ds in blocks],
    }
    with open(os.path.join(FIX, "template_case.json"), "w", encoding="utf-8") as f:
        json.dump(case, f, ensure_ascii=False, indent=2)
    print(f"OK: {len(dus)} DU(s) → {FIX}")


if __name__ == "__main__":
    main()
