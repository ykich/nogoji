"""Reading license texts, and the shapes the notices are built from.

Shared by the parts of third_party_notices.py. Every read turns an OS,
decoding or JSON problem into NoticeError, so the run ends with one clean
`error: ...` line.
"""

from __future__ import annotations

import json
import re
import textwrap
from dataclasses import dataclass, field
from pathlib import Path

import notices_known as known

DATA_DIR = Path(__file__).resolve().parent / "third_party"

# LICENSE, LICENSE-MIT, COPYING, NOTICE, ... (source files such as license.rs are left out).
LICENSE_NAME = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)([-_.].*)?$", re.I)
SOURCE_SUFFIXES = (".rs", ".toml", ".json", ".py", ".js", ".ts", ".sh")
# A file named after its SPDX id, as in a REUSE LICENSES/ folder: Apache-2.0.txt, MIT.md.
SPDX_NAME = re.compile(
    r"^(0BSD|Apache-2\.0|BSD-[0-9]-Clause|BSL-1\.0|CC0-1\.0|ISC|MIT|MPL-2\.0|Unicode-3\.0|Unlicense|Zlib)"
    r"(\.(txt|md))?$",
    re.I,
)


class NoticeError(Exception):
    """The notices cannot be written correctly; the message says why."""


@dataclass(frozen=True)
class Text:
    label: str
    body: str


@dataclass
class Entry:
    title: str
    fields: list[tuple[str, str]] = field(default_factory=list)
    notes: list[str] = field(default_factory=list)
    texts: list[Text] = field(default_factory=list)


@dataclass(frozen=True)
class Section:
    heading: str
    intro: str
    entries: tuple[Entry, ...]


def normalize(raw: str) -> str:
    lines = [line.rstrip() for line in raw.replace("\r\n", "\n").replace("\r", "\n").split("\n")]
    return "\n".join(lines).strip("\n")


def same_words(body: str) -> str:
    """Two texts that differ only in line breaks and spacing count as one."""
    return " ".join(body.split())


def read_text(path: Path, owner: str) -> str:
    try:
        return normalize(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError) as error:
        raise NoticeError(f"{owner}: cannot read {path.name}: {error}") from error


def parse_json(raw: str, owner: str) -> dict:
    try:
        value = json.loads(raw)
    except json.JSONDecodeError as error:
        raise NoticeError(f"{owner}: not valid JSON: {error}") from error
    if not isinstance(value, dict):
        raise NoticeError(f"{owner}: expected a JSON object")
    return value


def read_json(path: Path, owner: str) -> dict:
    return parse_json(read_text(path, owner), f"{owner} ({path.name})")


def children(folder: Path, owner: str) -> list[Path]:
    try:
        return sorted(folder.iterdir())
    except OSError as error:
        raise NoticeError(f"{owner}: cannot list {folder.name}: {error}") from error


def is_license_name(name: str) -> bool:
    if name.lower().endswith(SOURCE_SUFFIXES):
        return False
    return bool(LICENSE_NAME.match(name) or SPDX_NAME.match(name))


def license_files(folder: Path, owner: str) -> list[Text]:
    names = sorted(p.name for p in children(folder, owner) if p.is_file() and is_license_name(p.name))
    return [Text(name, read_text(folder / name, owner)) for name in names]


def data_text(name: str, owner: str) -> str:
    """A file in tools/third_party/."""
    return read_text(DATA_DIR / name, owner)


def mit_text(copyright_line: str) -> str:
    body = data_text(known.MIT_BODY, "MIT text")
    return f"MIT License\n\n{copyright_line}\n\n{body}"


def text_block(text: str, start: str, end: str, owner: str, where: str) -> str:
    """The lines from the one containing `start` to the one containing `end`, without comment marks."""
    lines = text.split("\n")
    first = next((i for i, line in enumerate(lines) if start in line), None)
    if first is None:
        raise NoticeError(f"{owner}: '{start}' not found in {where}")
    last = next((i for i in range(first, len(lines)) if end in lines[i]), None)
    if last is None:
        raise NoticeError(f"{owner}: '{end}' not found in {where}")
    block = [re.sub(r"^\s*//", "", line) for line in lines[first : last + 1]]
    return normalize(textwrap.dedent("\n".join(block)))


def comment_block(path: Path, start: str, end: str, owner: str) -> str:
    return text_block(read_text(path, owner), start, end, owner, path.name)


def copyright_after(path: Path, start: str, owner: str) -> str:
    """'Copyright (c) <holder>' from the first line containing `start`."""
    for line in read_text(path, owner).split("\n"):
        if start in line:
            holder = line.split(start, 1)[1].strip().rstrip(".")
            if holder:
                return f"Copyright (c) {holder}"
    raise NoticeError(f"{owner}: '{start}' not found in {path.name}")
