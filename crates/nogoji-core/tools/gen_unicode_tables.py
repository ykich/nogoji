"""tests/fixtures/unicode_props.json（Python の文字の分類）から src/unicode_tables.rs を作る。

使い方（リポジトリの直下で）:
    python3 crates/nogoji-core/tools/gen_unicode_tables.py

unicode_props.json は eval/nogoji_eval/export_golden.py が書き出す（Python 3.12 / Unicode 15.0）。
str.isdigit() と str.isdecimal()（正規表現の \\d）の表は、この場で求める（unicode_props.json と同じ Unicode の版の
Python で動かす。違えば止まる。例: cd eval && uv run python ../crates/nogoji-core/tools/gen_unicode_tables.py）。
"""

import json
import sys
import unicodedata
from pathlib import Path

CRATE_DIR = Path(__file__).resolve().parents[1]
SOURCE = CRATE_DIR / "tests" / "fixtures" / "unicode_props.json"
TARGET = CRATE_DIR / "src" / "unicode_tables.rs"
TABLES = (
    ("PY_SPACE", "isspace", "Python の str.isspace() が真になる文字"),
    ("PY_ALNUM", "isalnum", "Python の str.isalnum() が真になる文字"),
    ("PY_SYMBOL", "symbol", "Unicode の一般カテゴリが P（句読点・括弧）か S（記号）の文字"),
    ("PY_DIGIT", "isdigit", "Python の str.isdigit() が真になる文字"),
    ("PY_DECIMAL", "isdecimal", "Python の str.isdecimal()（正規表現の \\d）が真になる文字"),
)
COMPUTED = {"isdigit": str.isdigit, "isdecimal": str.isdecimal}


def ranges_of(predicate) -> list[list[int]]:
    found: list[list[int]] = []
    for code in range(sys.maxunicode + 1):
        if predicate(chr(code)):
            if found and found[-1][1] == code - 1:
                found[-1][1] = code
            else:
                found.append([code, code])
    return found


PER_LINE = 4


def table(name: str, ranges: list[list[int]], comment: str) -> str:
    cells = [f"(0x{low:04X}, 0x{high:04X})," for low, high in ranges]
    rows = ["    " + " ".join(cells[i:i + PER_LINE]) for i in range(0, len(cells), PER_LINE)]
    return f"/// {comment}（両端を含む範囲。昇順）\n#[rustfmt::skip]\npub(crate) static {name}: &[(u32, u32)] = &[\n" + "\n".join(rows) + "\n];\n"


def main() -> None:
    props = json.loads(SOURCE.read_text(encoding="utf-8"))
    if unicodedata.unidata_version != props["unidata_version"]:
        raise SystemExit(f"Unicode の版が違う: {unicodedata.unidata_version}（表は {props['unidata_version']}）")
    for key, predicate in COMPUTED.items():
        props[key] = ranges_of(predicate)
    header = (
        "// このファイルは tools/gen_unicode_tables.py が作る。手で編集しない。\n"
        f"// 元: Python {props['python_version']} の unicodedata（Unicode {props['unidata_version']}）\n\n"
        f"/// 表の元になった Unicode の版\npub const UNICODE_VERSION: &str = \"{props['unidata_version']}\";\n\n"
    )
    body = "\n".join(table(name, props[key], comment) for name, key, comment in TABLES)
    TARGET.write_text(header + body, encoding="utf-8")
    print(f"{TARGET}: " + ", ".join(f"{name} {len(props[key])} 範囲" for name, key, _ in TABLES))


if __name__ == "__main__":
    main()
