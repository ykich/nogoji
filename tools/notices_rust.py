"""The Rust crates nogoji is built from, and their license texts.

`cargo metadata` gives the graph; only normal dependency edges are walked
(build scripts and dev-dependencies are not part of the app, proc-macros
reached by normal edges are). Packages are keyed by their cargo id, so two
versions of one crate stay apart.
"""

from __future__ import annotations

import re
import subprocess
from dataclasses import dataclass, field
from pathlib import Path

import notices_known as known
from notices_text import Entry, NoticeError, Text, data_text, license_files, mit_text, parse_json
from notices_text import read_text, same_words

GIT_CHECKOUT_MARK = ".cargo-ok"
GIT_MAX_PARENTS = 4
# A license file shorter than this only points elsewhere ("see LICENSE-MIT").
MIN_TEXT_CHARS = 300


@dataclass(frozen=True)
class Graph:
    """Packages reached from the root (own packages left out), and each one's enabled features, by id."""

    packages: list[dict]
    features: dict[str, list[str]]


@dataclass(frozen=True)
class Rules:
    """The handwritten exceptions (notices_known), passed in so tests can give their own."""

    fallbacks: tuple[known.Fallback, ...] = known.FALLBACKS
    short_ok: dict[str, str] = field(default_factory=lambda: dict(known.SHORT_TEXTS_OK))
    and_ok: dict[str, str] = field(default_factory=lambda: dict(known.AND_TEXTS_OK))

    def by_crate(self) -> dict[str, known.Fallback]:
        return {name: f for f in self.fallbacks for name in f.crates}

    def allowlisted(self) -> list[str]:
        """'<crate>: <reason>' for each accepted exception to the text checks."""
        rows = [f"{name} (short texts): {why}" for name, why in self.short_ok.items()]
        return sorted(rows + [f"{name} (AND texts): {why}" for name, why in self.and_ok.items()])


def metadata_command(target: str, features: tuple[str, ...] = ()) -> list[str]:
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
    return command + (["--features", ",".join(features)] if features else [])


def cargo_metadata(folder: Path, target: str, features: tuple[str, ...] = ()) -> dict:
    """The graph for `target` with `features` of the root on. Works for any target on any host."""
    command = metadata_command(target, features)
    try:
        # UTF-8 whatever the locale (cp932 on a Japanese Windows cannot decode cargo's output).
        done = subprocess.run(command, cwd=folder, capture_output=True, text=True, encoding="utf-8", check=False)
    except OSError as error:
        raise NoticeError(f"cannot run cargo: {error}") from error
    if done.returncode != 0:
        raise NoticeError(f"cargo metadata failed:\n{done.stderr.strip()}")
    return parse_json(done.stdout, "cargo metadata")


def _walk(nodes: dict[str, dict], root: str) -> set[str]:
    seen: set[str] = set()
    stack = [root]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    return seen


def normal_graph(metadata: dict, root_name: str, own: frozenset[str]) -> Graph:
    """Packages reached from `root_name` by normal edges, sorted by name and version."""
    try:
        packages = {p["id"]: p for p in metadata["packages"]}
        nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
        roots = [i for i, p in packages.items() if p["name"] == root_name]
        if len(roots) != 1:
            raise NoticeError(f"expected one {root_name} package, found {len(roots)}")
        seen = _walk(nodes, roots[0])
        reached = sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"]))
        features = {i: list(nodes[i]["features"]) for i in seen}
    except (KeyError, TypeError) as error:
        raise NoticeError(f"cargo metadata has an unexpected shape: missing {error}") from error
    unplaced = [p["name"] for p in reached if not isinstance(p.get("manifest_path"), str)]
    if unplaced:
        raise NoticeError(f"cargo metadata gives no manifest_path for: {', '.join(unplaced)}")
    return Graph([p for p in reached if p["name"] not in own], features)


def license_terms(expression: str) -> set[str]:
    return set(re.split(r"[\s()/]+|\bOR\b|\bAND\b|\bWITH\b", expression)) - {""}


def and_groups(expression: str) -> int:
    """How many texts the expression needs at least: the top-level AND groups of its cheapest OR choice.

    "(MIT OR Apache-2.0) AND Unicode-3.0" needs 2; "MIT OR Apache-2.0" needs 1.
    """
    tokens = re.findall(r"\(|\)|[^\s()]+", expression)
    if not tokens:
        return 0
    depth, choices, groups = 0, [], 1
    for token in tokens:
        if token == "(":
            depth += 1
        elif token == ")":
            depth -= 1
        elif depth == 0 and token == "AND":
            groups += 1
        elif depth == 0 and token == "OR":
            choices.append(groups)
            groups = 1
    return min([*choices, groups])


def owner_of(package: dict) -> str:
    return f"{package['name']} {package['version']}"


def git_root_texts(folder: Path, owner: str) -> list[Text]:
    """License files at the root of a cargo git checkout above `folder`."""
    current = folder
    for _ in range(GIT_MAX_PARENTS):
        if (current / GIT_CHECKOUT_MARK).exists():
            return [Text(f"{t.label} (repository root)", t.body) for t in license_files(current, owner)]
        current = current.parent
    return []


def own_texts(package: dict) -> list[Text]:
    folder = Path(package["manifest_path"]).parent
    owner = owner_of(package)
    texts = license_files(folder, owner)
    declared = package.get("license_file")
    if declared and not any(t.label == Path(declared).name for t in texts):
        texts.append(Text(Path(declared).name, read_text(folder / declared, owner)))
    if not texts and (package.get("source") or "").startswith("git+"):
        texts = git_root_texts(folder, owner)
    return texts


def holder_of(package: dict) -> str:
    names = [re.sub(r"\s*<[^>]*>", "", a).strip() for a in package.get("authors") or []]
    return ", ".join(n for n in names if n) or "(none listed)"


def upstream_texts(package: dict, fallback: known.Fallback) -> list[Text]:
    """The copied repository files that match the crate's declared terms; every term must have one."""
    terms = license_terms(package.get("license") or "")
    chosen = [u for u in fallback.upstream if u.spdx is None or u.spdx in terms]
    missing = sorted(terms - {u.spdx for u in chosen})
    if missing:
        raise NoticeError(f"{owner_of(package)}: no copied text for {', '.join(missing)} in {fallback.source}")
    return [Text(f"{u.name} (repository)", data_text(u.file, owner_of(package))) for u in chosen]


def borrowed_texts(package: dict, donor_name: str, packages: list[dict]) -> list[Text]:
    donors = [p for p in packages if p["name"] == donor_name]
    if len(donors) != 1:
        raise NoticeError(f"{package['name']}: expected one {donor_name} to borrow from, found {len(donors)}")
    borrowed = own_texts(donors[0])
    if not borrowed:
        raise NoticeError(f"{package['name']}: {donor_name} has no license file to borrow")
    return [Text(f"{t.label} of {owner_of(donors[0])}", t.body) for t in borrowed]


def fallback_texts(package: dict, fallback: known.Fallback, packages: list[dict]) -> list[Text]:
    if fallback.upstream:
        return upstream_texts(package, fallback)
    if fallback.borrow:
        return borrowed_texts(package, fallback.borrow, packages)
    spdx = fallback.spdx or ""
    if spdx not in license_terms(package.get("license") or ""):
        raise NoticeError(f"{package['name']}: fallback {spdx} is not in '{package.get('license')}'")
    if spdx == "MPL-2.0":
        return [Text("MPL-2.0 (standard text)", data_text(known.MPL_TEXT, "MPL text"))]
    raise NoticeError(f"{package['name']}: no standard text for {spdx}")


def check_texts(package: dict, texts: list[Text], rules: Rules) -> None:
    """Fails on texts that only point elsewhere, and on an AND license with too few texts."""
    name = package["name"]
    if all(len(t.body) < MIN_TEXT_CHARS for t in texts) and name not in rules.short_ok:
        labels = ", ".join(t.label for t in texts)
        raise NoticeError(
            f"{owner_of(package)}: every license file ({labels}) is shorter than {MIN_TEXT_CHARS} "
            "characters, so it only points elsewhere; add the text or list it in SHORT_TEXTS_OK"
        )
    expression = package.get("license") or ""
    needed = and_groups(expression)
    distinct = len({same_words(t.body) for t in texts})
    if distinct < needed and name not in rules.and_ok:
        raise NoticeError(
            f"{owner_of(package)}: '{expression}' needs {needed} texts, found {distinct}; "
            "add the missing text or list it in AND_TEXTS_OK"
        )


def source_fields(package: dict, fallback: known.Fallback | None) -> list[tuple[str, str]]:
    source = package.get("source") or ""
    fields = []
    if source.startswith("git+"):
        url, _, commit = source[len("git+") :].partition("#")
        fields.append(("Source", f"{url.split('?', 1)[0]} at commit {commit}"))
    if "MPL" in (package.get("license") or ""):
        name, version = package["name"], package["version"]
        where = package.get("repository") or "(no repository listed)"
        fields.append(("Source code (MPL-2.0)", f"{where}, version {version}; also https://crates.io/crates/{name}/{version}"))
    if fallback and fallback.source:
        fields.append(("License texts from", fallback.source))
    return fields


def crate_texts(package: dict, fallback: known.Fallback | None, packages: list[dict]) -> tuple[list[str], list[Text]]:
    """The notes and texts for a crate; no texts when it has none and no fallback (the caller reports it)."""
    texts = own_texts(package)
    if texts and fallback:
        raise NoticeError(f"{package['name']}: now ships a license file; remove it from FALLBACKS")
    if not fallback:
        return [], texts
    notes = [fallback.reason]
    if fallback.spdx:
        notes.append(f"Standard {fallback.spdx} text. Authors: {holder_of(package)}.")
    return notes, fallback_texts(package, fallback, packages)


def crate_entry(package: dict, rules: Rules, packages: list[dict]) -> Entry | None:
    """None when the crate has no text and no fallback (the caller reports it)."""
    fallback = rules.by_crate().get(package["name"])
    notes, texts = crate_texts(package, fallback, packages)
    if not texts:
        return None
    check_texts(package, texts, rules)
    entry = Entry(title=owner_of(package), notes=notes, texts=texts)
    entry.fields.append(("License", package.get("license") or "(none declared)"))
    entry.fields.append(("Repository", package.get("repository") or "(none listed)"))
    entry.fields.extend(source_fields(package, fallback))
    return entry


def check_rules_in_graph(names: set[str], rules: Rules) -> None:
    """`names` are the crates of every target's graph: a rule for one target only is not stale."""
    listed = {"FALLBACKS": set(rules.by_crate()), "SHORT_TEXTS_OK": set(rules.short_ok), "AND_TEXTS_OK": set(rules.and_ok)}
    for where, crates in listed.items():
        stale = sorted(crates - names)
        if stale:
            raise NoticeError(f"{where} lists crates no longer in the graph: {', '.join(stale)}")


def std_entry() -> Entry:
    """The standard library: linked into every Rust program, but not a package in the graph."""
    entry = Entry(title=known.RUST_STD_TITLE, notes=[known.RUST_STD_NOTE])
    entry.fields += [("License", known.RUST_STD_LICENSE), ("Repository", known.RUST_STD_URL)]
    entry.texts.append(Text("MIT (standard text)", mit_text(known.RUST_STD_COPYRIGHT)))
    return entry


def rust_entries(
    packages: list[dict], rules: Rules | None = None, graph_names: set[str] | None = None
) -> list[Entry]:
    """`graph_names` (default: these packages) are the crates the rules are checked against for staleness."""
    rules = rules or Rules()
    check_rules_in_graph(graph_names if graph_names is not None else {p["name"] for p in packages}, rules)
    entries, missing = [], []
    for package in packages:
        entry = crate_entry(package, rules, packages)
        if entry is None:
            missing.append(f"{owner_of(package)} ({package.get('license')})")
        else:
            entries.append(entry)
    if missing:
        raise NoticeError("no license text found for:\n  " + "\n  ".join(missing))
    return entries
