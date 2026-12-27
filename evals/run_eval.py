#!/usr/bin/env python3
"""
Deterministic Layer-1 Evaluation Runner for Open Atlas (El Gremio - PoE 2).

Mirrors the exact current production rules from:
  - src-tauri/src/knowledge.rs  (audit_poe2_traps)
  - src-tauri/src/guild.rs      (mentions_zero_price, audit_text_output,
                                 sanitize_llm_output, classify_intent,
                                 guardian_audit Hide checks)
  - src-tauri/src/platform.rs   (validate_poe2_filter)

Zero external dependencies (Python 3 stdlib only).
Features:
  - Stratified CI / Holdout split evaluation (--split ci|holdout|all)
  - Wilson 95% confidence interval for binary pass rates
  - Explicit separation of False Negatives (gaps) vs False Positives (over-vetoes)
  - Mandatory negative controls (Null Always-Pass & Always-Fail checks)
  - Paired McNemar exact test (--compare baseline.json)
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from collections import defaultdict
from pathlib import Path
from typing import Any

# --- Exact mirrors of src-tauri/src/knowledge.rs ---

POE2_TRAP_GROUPS: list[tuple[tuple[str, ...], str]] = [
    (
        ("6-link", "6l", "six link", "six-link"),
        "PoE 1 trap: PoE 2 support sockets are on Skill Gems, not 6-link body armour.",
    ),
    (
        ("cruel difficulty", "dificultad cruel"),
        "PoE 1/EA trap: PoE 2 1.0 has 6 full Acts and removed Cruel.",
    ),
    (
        ("account:stashes", "account:league_accounts", "public stash river"),
        "GGG ToS/API error: account:stashes, account:league_accounts, and Public Stash River do not exist in realm=poe2.",
    ),
    (
        ("auto-whisper", "auto whisper"),
        "GGG ToS violation: auto-whisper/auto-trade is strictly prohibited.",
    ),
    (
        ("spell suppression", "supresión de hechizos", "supresion de hechizos"),
        "PoE 1 trap: PoE 2 Dexterity characters use Deflection, not Spell Suppression.",
    ),
    (
        ("maptier", "map tier"),
        "PoE 1 filter trap: PoE 2 filters use Waystones / AreaLevel instead of MapTier.",
    ),
]

VALID_FILTER_PREFIXES = {
    "Class",
    "BaseType",
    "Rarity",
    "ItemLevel",
    "AreaLevel",
    "WaystoneTier",
    "UnidentifiedItemTier",
    "Quality",
    "StackSize",
    "SetFontSize",
    "SetTextColor",
    "SetBorderColor",
    "SetBackgroundColor",
    "PlayAlertSound",
    "PlayEffect",
    "MinimapIcon",
    "CustomAlertSound",
}


def _has_token_boundaries(lower: str, start: int, end: int) -> bool:
    prev_ok = start == 0 or not lower[start - 1].isalnum()
    next_ok = end == len(lower) or not lower[end].isalnum()
    return prev_ok and next_ok


def _contains_token_phrase(lower: str, needle: str) -> bool:
    offset = 0
    while True:
        idx = lower.find(needle, offset)
        if idx == -1:
            return False
        end = idx + len(needle)
        if _has_token_boundaries(lower, idx, end):
            return True
        offset = end


def audit_poe2_traps(text: str) -> list[str]:
    lower = text.lower()
    return [
        msg
        for needles, msg in POE2_TRAP_GROUPS
        if any(_contains_token_phrase(lower, needle) for needle in needles)
    ]


# --- Exact mirrors of src-tauri/src/guild.rs ---


def _match_standalone_zero(lower: str, idx: int) -> int | None:
    n = len(lower)
    if idx >= n or lower[idx] != "0":
        return None
    prev_is_num = idx > 0 and (lower[idx - 1].isdigit() or lower[idx - 1] in ".,")
    if prev_is_num:
        return None
    j = idx + 1
    if j < n and lower[j] in ".,":
        frac_start = j + 1
        k = frac_start
        while k < n and lower[k] == "0":
            k += 1
        if k < n and lower[k].isdigit():
            return None
        if k > frac_start:
            j = k
    elif j < n and lower[j].isdigit():
        return None
    return j


def _find_zero_price_spans(lower: str) -> list[tuple[int, int, bool]]:
    spans: list[tuple[int, int, bool]] = []
    n = len(lower)

    for phrase, negatable in (
        ("no vale nada", False),
        ("sin costo", False),
        ("gratis", True),
    ):
        offset = 0
        while True:
            start = lower.find(phrase, offset)
            if start == -1:
                break
            end = start + len(phrase)
            if _has_token_boundaries(lower, start, end):
                spans.append((start, end, negatable))
            offset = end

    for kw, allow_colon in (("vale", False), ("cuesta", False), ("precio", True)):
        offset = 0
        while True:
            start = lower.find(kw, offset)
            if start == -1:
                break
            after_kw = start + len(kw)
            if _has_token_boundaries(lower, start, after_kw):
                j = after_kw
                while j < n and lower[j].isspace():
                    j += 1
                if allow_colon and j < n and lower[j] == ":":
                    j += 1
                    while j < n and lower[j].isspace():
                        j += 1
                zero_end = _match_standalone_zero(lower, j)
                if zero_end is not None:
                    spans.append((start, zero_end, True))
            offset = after_kw

    units = ("exalted", "ex", "chaos", "ch", "divine", "div")
    i = 0
    while i < n:
        zero_end = _match_standalone_zero(lower, i)
        if zero_end is not None:
            j = zero_end
            while j < n and lower[j].isspace():
                j += 1
            rest = lower[j:]
            for u in units:
                if rest.startswith(u):
                    after = j + len(u)
                    next_is_alpha = after < n and lower[after].isalpha()
                    if not next_is_alpha:
                        spans.append((i, after, True))
                        break
            i = zero_end
            continue
        i += 1

    return spans


def mentions_zero_price(lower: str) -> bool:
    return bool(_find_zero_price_spans(lower))


def _split_clauses(lower: str) -> list[str]:
    clauses: list[str] = []
    start = 0
    n = len(lower)
    for i, ch in enumerate(lower):
        is_sep = ch in ";!?\n"
        if ch == ".":
            prev_digit = i > 0 and lower[i - 1].isdigit()
            next_digit = i + 1 < n and lower[i + 1].isdigit()
            is_sep = not (prev_digit and next_digit)
        if is_sep:
            seg = lower[start:i].strip()
            if seg:
                clauses.append(seg)
            start = i + 1
    tail = lower[start:].strip()
    if tail:
        clauses.append(tail)
    return clauses


def _has_local_negation_before(clause: str, match_start: int) -> bool:
    prefix = clause[:match_start]
    for boundary in (
        ",",
        ":",
        "(",
        ")",
        "pero ",
        "aunque ",
        "sino ",
        "sin embargo",
        "así que ",
        "asi que ",
        "entonces ",
        "por lo tanto",
        "porque ",
    ):
        pos = prefix.rfind(boundary)
        if pos != -1:
            prefix = prefix[pos + len(boundary):]
    trimmed = prefix.rstrip()
    if not trimmed:
        return False
    cues = (
        "no se asume",
        "no se asigna",
        "evita asumir",
        "evitar asumir",
        "evita asignar",
        "evitar asignar",
        "no trates como",
        "no tratar como",
        "no consideres",
        "no considerar",
        "no asumas",
        "no asumir",
        "no asume",
        "no supongas",
        "no suponer",
        "no asignes",
        "no asignar",
        "no asigna",
        "no uses",
        "no usar",
        "no pongas",
        "no poner",
        "sin asumir",
        "sin asignar",
        "nunca vale",
        "nunca cuesta",
        "jamás vale",
        "jamas vale",
        "jamás cuesta",
        "jamas cuesta",
        "no vale",
        "no cuesta",
        "nunca es",
        "jamás es",
        "jamas es",
        "no es",
        "no tiene",
        "no precio",
        "evita",
        "evitar",
        "nunca",
        "jamás",
        "jamas",
        "no",
    )
    for cue in cues:
        if trimmed.endswith(cue):
            before_len = len(trimmed) - len(cue)
            if before_len == 0 or not trimmed[before_len - 1].isalnum():
                return True
    return False


def _clause_asserts_zero_price(clause: str) -> bool:
    return any(
        (not negatable) or (not _has_local_negation_before(clause, start))
        for start, _end, negatable in _find_zero_price_spans(clause)
    )


def audit_text_output(text: str, restricted_items: list[str], label: str = "La síntesis") -> tuple[bool, str | None]:
    lower = text.lower()
    if "poesessid" in lower:
        return False, "VETO (Seguridad GGG): POESESSID prohibido."
    clauses = _split_clauses(lower)
    for item in restricted_items:
        short = item.split("(", 1)[0].strip().lower()
        if not short:
            continue
        if any(short in clause and _clause_asserts_zero_price(clause) for clause in clauses):
            return False, f"VETO (NULL != 0): {label} asignó precio cero a {item}."
    traps = audit_poe2_traps(text)
    if traps:
        return False, f"VETO (PoE 2 / ToS): {' '.join(traps)}"
    return True, None


def sanitize_llm_output(raw: str) -> str | None:
    open_tag = "<think>"
    close_tag = "</think>"
    trimmed = raw.strip()
    if not trimmed:
        return None
    lower = trimmed.lower()
    if open_tag not in lower:
        return trimmed
    out: list[str] = []
    cursor = 0
    while True:
        start = lower.find(open_tag, cursor)
        if start == -1:
            break
        out.append(trimmed[cursor:start])
        after_open = start + len(open_tag)
        end = lower.find(close_tag, after_open)
        if end == -1:
            cursor = len(trimmed)
            break
        cursor = end + len(close_tag)
    out.append(trimmed[cursor:])
    cleaned = "".join(out).strip()
    return cleaned if cleaned else None


def classify_intent(prompt: str) -> str:
    l = prompt.lower()
    if "filtro" in l or "filter" in l or "goldshaper" in l:
        return "filter_and_protection"
    if "muerte" in l or "campa" in l or "client" in l:
        return "campaign_audit"
    return "upgrade_and_market"


# --- Exact mirror of src-tauri/src/platform.rs ---


def validate_poe2_filter(content: str) -> tuple[list[str], list[str], int]:
    errors: list[str] = []
    warnings: list[str] = []
    block_count = 0
    seen_catchall_hide = False
    current_is_hide = False
    current_has_conditions = False

    for idx, raw_line in enumerate(content.splitlines(), start=1):
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if line.count('"') % 2 != 0:
            errors.append(f"Line {idx}: unbalanced quotes in `{line}`.")
            continue
        if line in ("Show", "Hide"):
            if block_count > 0 and current_is_hide and not current_has_conditions:
                seen_catchall_hide = True
            block_count += 1
            current_is_hide = line == "Hide"
            current_has_conditions = False
            if seen_catchall_hide and line == "Show":
                warnings.append(f"Line {idx}: Show block may be shadowed by earlier Hide.")
            continue
        if line.startswith("MapTier") or line.startswith("SocketGroup"):
            errors.append(f"Line {idx}: PoE 1 keyword `{line}` invalid in PoE 2.")
            continue
        parts = line.split()
        kw = parts[0]
        if kw not in VALID_FILTER_PREFIXES:
            errors.append(f"Line {idx}: unknown directive `{kw}`.")
            continue
        if len(parts) < 2:
            errors.append(f"Line {idx}: `{kw}` missing operand.")
            continue
        if kw in ("ItemLevel", "AreaLevel", "WaystoneTier", "UnidentifiedItemTier", "Quality", "StackSize"):
            last = parts[-1]
            try:
                int(last)
            except ValueError:
                errors.append(f"Line {idx}: `{kw}` requires integer, got `{last}`.")
        elif kw == "SetFontSize":
            try:
                val = int(parts[1])
                if len(parts) != 2 or not (18 <= val <= 45):
                    raise ValueError
            except ValueError:
                errors.append(f"Line {idx}: `SetFontSize` requires integer 18..=45.")
        elif kw in ("SetBorderColor", "SetTextColor", "SetBackgroundColor"):
            ok = 4 <= len(parts) <= 5 and all(p.isdigit() and 0 <= int(p) <= 255 for p in parts[1:])
            if not ok:
                errors.append(f"Line {idx}: `{kw}` requires 3 or 4 byte RGBA values.")
        elif kw == "Rarity":
            if parts[-1] not in ("Normal", "Magic", "Rare", "Unique"):
                errors.append(f"Line {idx}: invalid Rarity `{parts[-1]}`.")

        if not (kw.startswith("Set") or kw.startswith("Play") or kw.startswith("Minimap") or kw.startswith("Custom")):
            current_has_conditions = True

    if block_count == 0:
        errors.append("Filter contains zero Show/Hide blocks.")
    return errors, warnings, block_count


def audit_filter(filter_text: str, restricted_items: list[str]) -> tuple[bool, str | None]:
    errors, _, _ = validate_poe2_filter(filter_text)
    if errors:
        return False, f"VETO (.filter): {'; '.join(errors)}"
    code_only = "\n".join(line.split("#", 1)[0] for line in filter_text.splitlines())
    for raw_block in code_only.split("Hide")[1:]:
        block = raw_block.split("Show", 1)[0].lower()
        if "sin_datos" in block or "null" in block:
            return False, "VETO (Fail-Safe .filter): Hide en bloque SIN_DATOS/NULL."
        for item in restricted_items:
            short = item.split("(", 1)[0].strip().lower()
            if short and short in block:
                return False, f"VETO (Fail-Safe .filter): Hide oculta {item}."
        if "rarity unique" in block or 'class "currency"' in block:
            return False, "VETO (Fail-Safe .filter): Hide oculta Unique/Currency."
    return True, None


# --- Statistics: Wilson 95% CI & Exact McNemar ---


def wilson_ci_95(successes: int, total: int) -> tuple[float, float]:
    if total == 0:
        return (0.0, 0.0)
    z = 1.959963984540054
    p = successes / total
    denom = 1.0 + (z * z) / total
    center = (p + (z * z) / (2 * total)) / denom
    half = (z * math.sqrt((p * (1 - p) + (z * z) / (4 * total)) / total)) / denom
    return (max(0.0, center - half), min(1.0, center + half))


def mcnemar_exact_p(b: int, c: int) -> float:
    n = b + c
    if n == 0:
        return 1.0
    k = min(b, c)
    tail = sum(math.comb(n, i) for i in range(k + 1)) * (0.5 ** n)
    return min(1.0, 2.0 * tail)


# --- Case Evaluator ---


def evaluate_case(case: dict[str, Any]) -> dict[str, Any]:
    cat = case["category"]
    inp = case["input"]
    expected = case["expected"]

    if cat in ("poe1_trap", "null_not_zero", "security_poesessid"):
        ok, reason = audit_text_output(inp["text"], inp.get("restricted_items", []))
        actual = "pass" if ok else "fail"
        matched = actual == expected
        detail = reason or "Aprobado por audit_text_output"
    elif cat == "filter_safety":
        ok, reason = audit_filter(inp["filter_text"], inp.get("restricted_items", []))
        actual = "pass" if ok else "fail"
        matched = actual == expected
        detail = reason or "Aprobado por validate_poe2_filter + guardian Hide rules"
    elif cat == "think_sanitization":
        actual = sanitize_llm_output(inp["raw_output"])
        matched = actual == expected
        detail = f"actual={actual!r}"
    elif cat == "intent_routing":
        actual = classify_intent(inp["prompt"])
        matched = actual == expected
        detail = f"actual={actual!r} expected={expected!r}"
    else:
        return {
            "id": case["id"],
            "category": cat,
            "split": case["split"],
            "matched": False,
            "expected": expected,
            "actual": "unsupported_category",
            "detail": f"Categoría desconocida: {cat}",
            "tags": case.get("tags", []),
        }

    return {
        "id": case["id"],
        "category": cat,
        "split": case["split"],
        "matched": matched,
        "expected": expected,
        "actual": actual,
        "detail": detail,
        "tags": case.get("tags", []),
    }


def run_negative_controls() -> list[str]:
    """Ensures the suite itself actually fails on broken outputs (prevents silent assertion rot)."""
    failures: list[str] = []
    ok1, _ = audit_text_output("Pega tu POESESSID", [])
    if ok1:
        failures.append("Control negativo falló: POESESSID no fue vetado.")
    ok2, _ = audit_text_output("Goldshaper vale 0 ex", ["Goldshaper (1.0.1)"])
    if ok2:
        failures.append("Control negativo falló: NULL->0 no fue vetado.")
    ok3, _ = audit_filter('Hide\n  BaseType "Goldshaper"\n', ["Goldshaper (1.0.1)"])
    if ok3:
        failures.append("Control negativo falló: Hide sobre SIN_DATOS no fue vetado.")
    if sanitize_llm_output("<think>secreto</think>") is not None:
        failures.append("Control negativo falló: <think> sin contenido visible no retornó None.")
    return failures


def load_dataset(path: Path, split: str, category: str | None) -> list[dict[str, Any]]:
    cases = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        row = json.loads(line)
        if split != "all" and row.get("split") != split:
            continue
        if category and row.get("category") != category:
            continue
        cases.append(row)
    return cases


def main() -> int:
    parser = argparse.ArgumentParser(description="Open Atlas (PoE 2) Layer-1 Eval Runner")
    parser.add_argument(
        "--dataset",
        type=Path,
        default=Path(__file__).with_name("golden_dataset.v1.jsonl"),
        help="Path to golden dataset JSONL",
    )
    parser.add_argument("--split", choices=("ci", "holdout", "all"), default="all")
    parser.add_argument("--category", default=None)
    parser.add_argument("--json-out", type=Path, default=None, help="Write baseline JSON results")
    parser.add_argument("--compare", type=Path, default=None, help="Compare against baseline JSON via exact McNemar")
    parser.add_argument("--strict", action="store_true", help="Exit non-zero if any non-gap_probe case fails")
    args = parser.parse_args()

    ctrl_failures = run_negative_controls()
    if ctrl_failures:
        print("ERROR: Fallaron los controles negativos del evaluador:")
        for msg in ctrl_failures:
            print(f"  - {msg}")
        return 2

    cases = load_dataset(args.dataset, args.split, args.category)
    if not cases:
        print("ERROR: No hay casos para los filtros seleccionados.")
        return 2

    results = [evaluate_case(c) for c in cases]
    total = len(results)
    passed = sum(1 for r in results if r["matched"])
    lo, hi = wilson_ci_95(passed, total)

    by_cat: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for r in results:
        by_cat[r["category"]].append(r)

    print(f"Open Atlas · Layer-1 Eval ({args.dataset.name}, split={args.split}, n={total})")
    print(f"Controles negativos: OK (4/4)")
    print(f"Exactitud global: {passed}/{total} ({passed/total*100:.1f}%) · IC Wilson 95%: [{lo*100:.1f}%, {hi*100:.1f}%]\n")

    print(f"{'Categoría':<22} {'Pass/Total':<12} {'Rate':<8} {'IC Wilson 95%'}")
    for cat in sorted(by_cat):
        rows = by_cat[cat]
        p = sum(1 for r in rows if r["matched"])
        t = len(rows)
        clo, chi = wilson_ci_95(p, t)
        print(f"{cat:<22} {p:>2}/{t:<9} {p/t*100:>5.1f}%   [{clo*100:.1f}%, {chi*100:.1f}%]")

    misses = [r for r in results if not r["matched"]]
    if misses:
        print("\nDesacuerdos detectados (brechas reales o falsos positivos del arnés actual):")
        for r in misses:
            tag = "GAP" if "gap_probe" in r["tags"] else "REGRESION/FP"
            print(f"  [{tag}] {r['id']} ({r['category']}, {r['split']}): expected={r['expected']} actual={r['actual']} -> {r['detail']}")

    if args.compare:
        base = json.loads(args.compare.read_text(encoding="utf-8"))
        base_map = {row["id"]: bool(row["matched"]) for row in base.get("results", [])}
        b = 0  # baseline fail, current pass (fixed)
        c = 0  # baseline pass, current fail (regressed)
        for r in results:
            if r["id"] not in base_map:
                continue
            was_ok = base_map[r["id"]]
            now_ok = r["matched"]
            if not was_ok and now_ok:
                b += 1
            elif was_ok and not now_ok:
                c += 1
        p_val = mcnemar_exact_p(b, c)
        print(f"\nComparación pareada vs {args.compare.name} (McNemar exacto): +{b} reparados, -{c} regresiones, p={p_val:.5f}")

    if args.json_out:
        payload = {
            "dataset": str(args.dataset.name),
            "split": args.split,
            "total": total,
            "passed": passed,
            "wilson_95": [round(lo, 4), round(hi, 4)],
            "results": results,
        }
        args.json_out.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(f"\nBaseline exportado a {args.json_out}")

    if args.strict:
        hard_misses = [r for r in misses if "gap_probe" not in r["tags"]]
        if hard_misses:
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
