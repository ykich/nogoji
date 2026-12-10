"""Code from SDKs that a crate or llama.cpp compiles or links into a build.

The parts and their texts are listed by hand in notices_known.SDK_PARTS. A
part is listed for a target when its crate (and feature) is in that target's
graph; one that is in no target's graph is stale and fails the run.
"""

from __future__ import annotations

import notices_known as known
from notices_rust import Graph
from notices_text import Entry, NoticeError, Text, data_text, text_block

# The heading of the section these entries go in (only when there are some).
SDK_HEADING = "C/C++ code from SDKs"


def part_in_graph(graph: Graph, part: known.SdkPart) -> bool:
    for package in graph.packages:
        if package["name"] != part.crate:
            continue
        if part.feature is None or part.feature in graph.features.get(package["id"], []):
            return True
    return False


def check_parts_used(graphs: list[Graph], parts: tuple[known.SdkPart, ...] = known.SDK_PARTS) -> None:
    for part in parts:
        if not any(part_in_graph(graph, part) for graph in graphs):
            needs = f"{part.crate} ({part.feature})" if part.feature else part.crate
            raise NoticeError(f"{part.name}: {needs} is in no target's graph; remove it from SDK_PARTS")


def part_text(part: known.SdkPart, file: known.SdkFile) -> Text:
    body = data_text(file.file, part.name)
    if file.start:
        body = text_block(body, file.start, file.end, part.name, file.file)
    return Text(file.label, body)


def sdk_entries(graph: Graph, parts: tuple[known.SdkPart, ...] = known.SDK_PARTS) -> list[Entry]:
    entries = []
    for part in (p for p in parts if part_in_graph(graph, p)):
        entry = Entry(title=part.name, notes=[part.note])
        entry.fields += [("License", part.license), ("Project", part.url), ("License texts from", part.source)]
        entry.texts.extend(part_text(part, file) for file in part.files)
        entries.append(entry)
    return entries
