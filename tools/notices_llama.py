"""llama.cpp and the third-party C/C++ code inside llama-cpp-sys-2.

The parts and their notices are listed by hand in notices_known.VENDORED;
this module checks that nothing new appeared (an unchecked vendor/ folder, a
notice mark in a compiled file nobody mapped) and reads the texts.
"""

from __future__ import annotations

import re
from pathlib import Path

import notices_known as known
from notices_rust import Graph
from notices_text import Entry, NoticeError, Text, children, comment_block, copyright_after, mit_text, read_text

# A bare "(c)" is not a mark: in C it is mostly a call or macro argument
# (`ggml_cond_init(c)`), which gave 20+ false hits. Only "(c) <year>" counts.
NOTICE_MARK = re.compile(
    r"copyright|spdx-license-identifier|public domain|licensed under|\(c\)\s*(?:19|20)\d\d|©",
    re.I,
)


def llama_dir(graph: Graph) -> tuple[Path, set[str]]:
    """The llama.cpp folder and the features of llama-cpp-sys-2 that are on."""
    found = [p for p in graph.packages if p["name"] == known.LLAMA_SYS_CRATE]
    if len(found) != 1:
        raise NoticeError(f"expected one {known.LLAMA_SYS_CRATE}, found {len(found)}")
    enabled = set(graph.features.get(found[0]["id"], []))
    unchecked = sorted(enabled - known.LLAMA_CHECKED_FEATURES)
    if unchecked:
        raise NoticeError(f"{known.LLAMA_SYS_CRATE}: features {unchecked} were never checked for vendored code")
    return Path(found[0]["manifest_path"]).parent / known.LLAMA_DIR, enabled


def backend_folders(enabled: set[str]) -> tuple[str, ...]:
    return tuple(d for feature in sorted(enabled) for d in known.LLAMA_SCAN_BY_FEATURE.get(feature, ()))


def check_vendor_folders(root: Path) -> None:
    handled = {v.path.split("/")[1] for v in known.VENDORED if v.path.startswith("vendor/")}
    present = {p.name for p in children(root / "vendor", "llama.cpp") if p.is_dir()}
    unknown = sorted(present - handled - set(known.LLAMA_UNUSED_VENDOR))
    if unknown:
        raise NoticeError(f"llama.cpp/vendor has folders nobody checked: {', '.join(unknown)}")


def scanned_files(root: Path, backends: tuple[str, ...] = ()) -> list[Path]:
    missing = [d for d in backends if not (root / d).is_dir()]
    if missing:
        raise NoticeError(f"llama.cpp: backend folders not found: {', '.join(missing)}")
    try:
        recursive = (*known.LLAMA_SCAN_RECURSIVE, *backends)
        files = [p for d in recursive for p in (root / d).rglob("*") if p.is_file()]
    except OSError as error:
        raise NoticeError(f"llama.cpp: cannot walk the sources: {error}") from error
    return files + [p for d in known.LLAMA_SCAN_FLAT for p in children(root / d, "llama.cpp") if p.is_file()]


def marked_files(root: Path, backends: tuple[str, ...] = (), mark: re.Pattern[str] = NOTICE_MARK) -> list[str]:
    """Files under `root` (and the `backends` folders) with a notice mark.

    Undecodable bytes are replaced, so no file is skipped.
    """
    marked = []
    for path in scanned_files(root, backends):
        try:
            content = path.read_bytes().decode("utf-8", errors="replace")
        except OSError as error:
            raise NoticeError(f"llama.cpp: cannot read {path.name}: {error}") from error
        if mark.search(content):
            marked.append(path.relative_to(root).as_posix())
    return sorted(set(marked))


def check_notice_marks(root: Path, backends: tuple[str, ...]) -> None:
    covered = {path for v in known.VENDORED for path in (v.path, *v.covers)}
    ignored = known.LLAMA_NOTICE_IGNORED
    unmapped = [
        path
        for path in marked_files(root, backends)
        if path not in covered and not any(path == k or (k.endswith("/") and path.startswith(k)) for k in ignored)
    ]
    if unmapped:
        raise NoticeError("llama.cpp files with notices nobody mapped:\n  " + "\n  ".join(unmapped))


def vendored_text(root: Path, part: known.Vendored) -> Text:
    path = root / part.path
    if part.kind == "file":
        return Text(f"{known.LLAMA_DIR}/{part.path}", read_text(path, part.name))
    if part.kind == "block":
        return Text(f"notice in {part.path}", comment_block(path, part.start, part.end, part.name))
    if part.kind == "mention":
        return Text(f"attribution in {part.path}", comment_block(path, part.start, part.start, part.name))
    if part.kind == "mit-line":
        line = copyright_after(path, part.start, part.name)
        return Text(f"MIT (standard text; copyright line from {part.path})", mit_text(line))
    raise NoticeError(f"{part.name}: unknown kind {part.kind}")


def vendored_entries(graph: Graph) -> list[Entry]:
    root, enabled = llama_dir(graph)
    check_vendor_folders(root)
    check_notice_marks(root, backend_folders(enabled))
    entries = []
    for part in known.VENDORED:
        entry = Entry(title=part.name, fields=[("License", part.license), ("Project", part.url)])
        entry.texts.append(vendored_text(root, part))
        entries.append(entry)
    return entries
