#!/usr/bin/env python3
"""Writes app/src-tauri/THIRD_PARTY_NOTICES.txt, bundled into nogoji.app.

    python3 tools/third_party_notices.py          # write the file
    python3 tools/third_party_notices.py --check  # exit 1 if it is stale
    python3 -m unittest discover -s tools         # the tests (from the repository root)

Lives at the repository root because it reads all of it: the Rust graph of
app/src-tauri (with the workspace crates), the frontend's node_modules, and
the dictionary facts in tools/third_party/. Stdlib only. `pnpm build` in
app/ runs the check first.

Rust: `cargo metadata` for the macOS (aarch64) build, walking only normal
dependency edges from nogoji-app (notices_rust.py). Each crate's license
files are read from the folder of its Cargo.toml (for a git dependency, also
from the checkout root). Crates without one fail the run unless
notices_known.FALLBACKS explains them; so do texts that only point elsewhere
and AND licenses with too few texts. llama.cpp's own parts are in
notices_llama.py, the JavaScript in notices_js.py. Handwritten facts live in
notices_known.py.
"""

from __future__ import annotations

import argparse
import sys
import textwrap
from pathlib import Path

from notices_js import js_entries
from notices_llama import vendored_entries
from notices_render import check_no_local_paths, render, summary
from notices_rust import Rules, cargo_metadata, normal_graph, rust_entries, std_entry
import notices_known as known
from notices_text import Entry, NoticeError, Section, Text, data_text, mit_text, read_text

REPO = Path(__file__).resolve().parent.parent
APP_DIR = REPO / "app"
TAURI_DIR = APP_DIR / "src-tauri"
OUTPUT = TAURI_DIR / "THIRD_PARTY_NOTICES.txt"
OWN_LICENSE = REPO / "LICENSE"
TARGET = "aarch64-apple-darwin"
ROOT_PACKAGE = "nogoji-app"
OWN_PACKAGES = frozenset({"nogoji-app", "nogoji-core", "nogoji-model"})
# Sections after these two hold code; the summary counts their licenses.
NON_CODE_SECTIONS = 2


def block_entry(block: str) -> Entry:
    title, _, rest = block.partition("\n")
    return Entry(title=title, notes=[textwrap.dedent(rest)])


def model_entries() -> list[Entry]:
    sarashina = block_entry(known.SARASHINA)
    sarashina.texts.append(Text("MIT License of Sarashina2.2-1B-instruct", mit_text(known.SARASHINA_COPYRIGHT)))
    sudachi = block_entry(known.SUDACHIDICT)
    sudachi.texts.append(Text("LEGAL", data_text(known.SUDACHIDICT_LEGAL, "SudachiDict")))
    sudachi.texts.append(Text("LICENSE-2.0.txt", data_text(known.SUDACHIDICT_LICENSE, "SudachiDict")))
    return [block_entry(known.ZENZ), sarashina, sudachi]


def own_entry() -> Entry:
    entry = Entry(title="nogoji", fields=[("License", "MIT")])
    entry.texts.append(Text("LICENSE", read_text(OWN_LICENSE, "nogoji")))
    return entry


def build_sections(rules: Rules) -> list[Section]:
    graph = normal_graph(cargo_metadata(TAURI_DIR, TARGET), ROOT_PACKAGE, OWN_PACKAGES)
    return [
        Section("nogoji", "nogoji itself.", (own_entry(),)),
        Section(
            "Models and dictionary",
            "Data the app reads at run time. Not part of the app's code.",
            tuple(model_entries()),
        ),
        Section(
            "Rust crates",
            f"The Rust standard library and the crates nogoji is built from for macOS ({TARGET}),\n"
            "with their license files. Proc-macros used while compiling are included.",
            (std_entry(), *rust_entries(graph.packages, rules)),
        ),
        Section(
            "C/C++ code inside llama-cpp-sys-2",
            "llama.cpp and the third-party code in it that is compiled into nogoji.",
            tuple(vendored_entries(graph)),
        ),
        Section(
            "JavaScript",
            "Packages bundled into the app's windows, and code the build tool adds to them.",
            tuple(js_entries(APP_DIR)),
        ),
    ]


def on_disk() -> str:
    try:
        return OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else ""
    except (OSError, UnicodeDecodeError) as error:
        raise NoticeError(f"cannot read {OUTPUT.name}: {error}") from error


def write(output: str) -> None:
    try:
        OUTPUT.write_text(output, encoding="utf-8")
    except OSError as error:
        raise NoticeError(f"cannot write {OUTPUT.name}: {error}") from error


def run(check: bool) -> int:
    rules = Rules()
    sections = build_sections(rules)
    output = render(sections)
    check_no_local_paths(output, REPO)
    print(summary(sections[NON_CODE_SECTIONS:], rules.allowlisted()))
    relative = OUTPUT.relative_to(REPO)
    if check:
        if on_disk() != output:
            print(f"{relative} is stale: run python3 tools/third_party_notices.py", file=sys.stderr)
            return 1
        print(f"{relative} is up to date.")
        return 0
    write(output)
    print(f"wrote {relative}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true", help="exit 1 if the file on disk is stale")
    args = parser.parse_args()
    try:
        return run(args.check)
    except NoticeError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
