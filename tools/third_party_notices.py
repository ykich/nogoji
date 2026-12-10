#!/usr/bin/env python3
"""Writes the third-party notices bundled into the app, one file per OS.

    app/src-tauri/THIRD_PARTY_NOTICES.txt          macOS (nogoji.app)
    app/src-tauri/THIRD_PARTY_NOTICES.windows.txt  Windows (the installer ships it
                                                   as THIRD_PARTY_NOTICES.txt)

    python3 tools/third_party_notices.py          # write both files
    python3 tools/third_party_notices.py --check  # exit 1 if either is stale
    python3 -m unittest discover -s tools         # the tests (from the repository root)

Lives at the repository root because it reads all of it: the Rust graph of
app/src-tauri (with the workspace crates), the frontend's node_modules, and
the dictionary facts in tools/third_party/. Stdlib only. `pnpm build` in
app/ runs the check first (through tools/run_python.mjs, which finds a
working Python on either OS). Both files are made on either OS: the target
is passed to cargo, not taken from the host. They are written as UTF-8 with
LF line ends, byte for byte the same on macOS and Windows.

Rust: `cargo metadata` for each target's build (TARGETS), walking only normal
dependency edges from nogoji-app (notices_rust.py). Each crate's license
files are read from the folder of its Cargo.toml (for a git dependency, also
from the checkout root). Crates without one fail the run unless
notices_known.FALLBACKS explains them; so do texts that only point elsewhere
and AND licenses with too few texts. llama.cpp's own parts are in
notices_llama.py, code linked in from SDKs (the WebView2 loader, the Vulkan
headers) in notices_sdk.py, the JavaScript in notices_js.py. Handwritten
facts live in notices_known.py.
"""

from __future__ import annotations

import argparse
import sys
import textwrap
from dataclasses import dataclass
from pathlib import Path

from notices_js import js_entries
from notices_llama import vendored_entries
from notices_render import check_no_local_paths, render, summary
from notices_rust import Graph, Rules, cargo_metadata, check_rules_in_graph, normal_graph, rust_entries, std_entry
from notices_sdk import SDK_HEADING, check_parts_used, sdk_entries
import notices_known as known
from notices_text import Entry, NoticeError, Section, Text, data_text, mit_text, read_text

REPO = Path(__file__).resolve().parent.parent
APP_DIR = REPO / "app"
TAURI_DIR = APP_DIR / "src-tauri"
OWN_LICENSE = REPO / "LICENSE"
ROOT_PACKAGE = "nogoji-app"
OWN_PACKAGES = frozenset({"nogoji-app", "nogoji-core", "nogoji-model"})
# Sections after these two hold code; the summary counts their licenses.
NON_CODE_SECTIONS = 2


@dataclass(frozen=True)
class Target:
    """One notices file and the build it lists: the target triple and the root's features."""

    output: Path
    os_name: str
    triple: str
    features: tuple[str, ...] = ()

    def describe(self) -> str:
        built = f"{self.os_name} ({self.triple})"
        return built + (f" with the feature {', '.join(self.features)}" if self.features else "")


TARGETS = (
    Target(TAURI_DIR / "THIRD_PARTY_NOTICES.txt", "macOS", "aarch64-apple-darwin"),
    # The Windows release is built with --features vulkan (GPU through Vulkan).
    Target(TAURI_DIR / "THIRD_PARTY_NOTICES.windows.txt", "Windows", "x86_64-pc-windows-msvc", ("vulkan",)),
)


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


def target_graph(target: Target) -> Graph:
    return normal_graph(cargo_metadata(TAURI_DIR, target.triple, target.features), ROOT_PACKAGE, OWN_PACKAGES)


def sdk_section(graph: Graph) -> list[Section]:
    """The SDK code linked into this build; no section when there is none (macOS)."""
    entries = tuple(sdk_entries(graph))
    if not entries:
        return []
    intro = (
        "Code from SDKs on the build machine that is compiled or linked into nogoji,\n"
        "but is not in the crates' sources."
    )
    return [Section(SDK_HEADING, intro, entries)]


def build_sections(target: Target, graph: Graph, rules: Rules, graph_names: set[str]) -> list[Section]:
    """`graph_names` are the crates of every target, for the staleness checks of the rules."""
    return [
        Section("nogoji", "nogoji itself.", (own_entry(),)),
        Section(
            "Models and dictionary",
            "Data the app reads at run time. Not part of the app's code.",
            tuple(model_entries()),
        ),
        Section(
            "Rust crates",
            f"The Rust standard library and the crates nogoji is built from for {target.describe()},\n"
            "with their license files. Proc-macros used while compiling are included.",
            (std_entry(), *rust_entries(graph.packages, rules, graph_names)),
        ),
        Section(
            "C/C++ code inside llama-cpp-sys-2",
            "llama.cpp and the third-party code in it that is compiled into nogoji.",
            tuple(vendored_entries(graph)),
        ),
        *sdk_section(graph),
        Section(
            "JavaScript",
            "Packages bundled into the app's windows, and code the build tool adds to them.",
            tuple(js_entries(APP_DIR)),
        ),
    ]


def read_output(path: Path) -> str | None:
    """The file's text, None when it is missing. Bytes are decoded as is, so CRLF line ends stay visible."""
    try:
        return path.read_bytes().decode("utf-8") if path.exists() else None
    except (OSError, UnicodeDecodeError) as error:
        raise NoticeError(f"cannot read {path.name}: {error}") from error


def write_output(path: Path, output: str) -> None:
    """UTF-8 with LF line ends on every OS (text mode would write CRLF on Windows)."""
    try:
        path.write_bytes(output.encode("utf-8"))
    except OSError as error:
        raise NoticeError(f"cannot write {path.name}: {error}") from error


def stale_outputs(outputs: dict[Path, str]) -> list[Path]:
    return [path for path, output in outputs.items() if read_output(path) != output]


def render_all(rules: Rules) -> dict[Path, str]:
    """Each target's file, after the checks that need every target's graph."""
    graphs = [(target, target_graph(target)) for target in TARGETS]
    names = {p["name"] for _, graph in graphs for p in graph.packages}
    check_rules_in_graph(names, rules)
    check_parts_used([graph for _, graph in graphs])
    outputs = {}
    for target, graph in graphs:
        sections = build_sections(target, graph, rules, names)
        output = render(sections)
        check_no_local_paths(output, REPO)
        print(f"== {target.output.name}: {target.describe()}")
        print(summary(sections[NON_CODE_SECTIONS:], rules.allowlisted()))
        outputs[target.output] = output
    return outputs


def shown(path: Path) -> str:
    return path.relative_to(REPO).as_posix()


def run(check: bool) -> int:
    outputs = render_all(Rules())
    if check:
        stale = stale_outputs(outputs)
        for path in stale:
            print(f"{shown(path)} is stale: run tools/third_party_notices.py with Python 3", file=sys.stderr)
        if stale:
            return 1
        print("up to date: " + ", ".join(shown(path) for path in outputs))
        return 0
    for path, output in outputs.items():
        write_output(path, output)
        print(f"wrote {shown(path)}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true", help="exit 1 if either file on disk is stale")
    args = parser.parse_args()
    try:
        return run(args.check)
    except NoticeError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
