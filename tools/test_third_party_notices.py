"""Tests for third_party_notices.py and its parts. Stdlib only.

    python3 -m unittest discover -s tools   # from the repository root
"""

from __future__ import annotations

import contextlib
import dataclasses
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import notices_known as known
import notices_rust
import notices_sdk
import third_party_notices as tool
from notices_llama import backend_folders, marked_files, vendored_entries
from notices_render import check_no_local_paths, render, summary
from notices_rust import Graph, Rules, and_groups, cargo_metadata, license_terms, metadata_command, normal_graph
from notices_rust import rust_entries, upstream_texts
from notices_sdk import check_parts_used, part_text, sdk_entries
from notices_text import Entry, NoticeError, Section, Text, comment_block, is_license_name, license_files
from notices_text import parse_json

OWN = frozenset({"nogoji-app", "nogoji-core"})
LONG = "Permission is hereby granted to anyone, for any purpose. " * 8  # 456 characters
OTHER_LONG = "Redistribution and use in source and binary forms are permitted. " * 6  # 390 characters


def rules(**given: object) -> Rules:
    """No handwritten exceptions unless the test gives them (independent of notices_known)."""
    return Rules(**{"fallbacks": (), "short_ok": {}, "and_ok": {}, **given})  # type: ignore[arg-type]


def normal(pkg: str) -> dict:
    return {"pkg": pkg, "dep_kinds": [{"kind": None, "target": None}]}


def kinds(pkg: str, *names: str | None) -> dict:
    return {"pkg": pkg, "dep_kinds": [{"kind": name, "target": None} for name in names]}


def package(pid: str, name: str, version: str) -> dict:
    return {"id": pid, "name": name, "version": version, "manifest_path": f"/registry/{name}-{version}/Cargo.toml"}


def fake_metadata() -> dict:
    """app -> a (normal), dev-only (dev), build-only (build), nogoji-core (own), dup 2 (dev and normal).

    a -> b -> a (a cycle); a -> dup 1; nogoji-core -> core-dep; build-only -> under-build.
    """
    packages = [
        package("app", "nogoji-app", "0.1.0"),
        package("core", "nogoji-core", "0.1.0"),
        package("a", "a", "1.0.0"),
        package("b", "b", "1.0.0"),
        package("dev", "dev-only", "1.0.0"),
        package("build", "build-only", "1.0.0"),
        package("under", "under-build", "1.0.0"),
        package("core-dep", "core-dep", "1.0.0"),
        package("dup1", "dup", "1.0.0"),
        package("dup2", "dup", "2.0.0"),
    ]
    deps = {
        "app": [normal("a"), kinds("dev", "dev"), kinds("build", "build"), normal("core"), kinds("dup2", "dev", None)],
        "a": [normal("b"), normal("dup1")],
        "b": [normal("a")],
        "core": [normal("core-dep")],
        "build": [normal("under")],
    }
    features = {"dup1": ["std"], "dup2": ["alloc"]}
    nodes = [{"id": p["id"], "deps": deps.get(p["id"], []), "features": features.get(p["id"], [])} for p in packages]
    return {"packages": packages, "resolve": {"nodes": nodes}}


class NormalGraphTest(unittest.TestCase):
    def test_only_normal_edges_are_walked_and_own_packages_skipped(self) -> None:
        graph = normal_graph(fake_metadata(), "nogoji-app", OWN)
        reached = [(p["name"], p["version"]) for p in graph.packages]
        self.assertEqual(
            reached,
            [("a", "1.0.0"), ("b", "1.0.0"), ("core-dep", "1.0.0"), ("dup", "1.0.0"), ("dup", "2.0.0")],
        )

    def test_features_are_kept_apart_for_two_versions_of_one_crate(self) -> None:
        graph = normal_graph(fake_metadata(), "nogoji-app", OWN)
        self.assertEqual(graph.features["dup1"], ["std"])
        self.assertEqual(graph.features["dup2"], ["alloc"])
        self.assertNotIn("dev", graph.features)

    def test_a_missing_root_fails(self) -> None:
        with self.assertRaisesRegex(NoticeError, "expected one other-app package, found 0"):
            normal_graph(fake_metadata(), "other-app", OWN)

    def test_metadata_of_the_wrong_shape_is_a_clean_error(self) -> None:
        with self.assertRaisesRegex(NoticeError, "unexpected shape"):
            normal_graph({"packages": []}, "nogoji-app", OWN)

    def test_output_that_is_not_json_is_a_clean_error(self) -> None:
        with self.assertRaisesRegex(NoticeError, "cargo metadata: not valid JSON"):
            parse_json("warning: something\n{", "cargo metadata")


class LicenseNameTest(unittest.TestCase):
    def test_license_files_are_recognised(self) -> None:
        for name in ("LICENSE", "LICENSE-MIT", "LICENSE.md", "COPYING", "UNLICENSE", "NOTICE", "Apache-2.0.txt", "MIT.md"):
            with self.subTest(name=name):
                self.assertTrue(is_license_name(name))

    def test_other_files_are_not(self) -> None:
        for name in (".license_template", "license.rs", "licenses.toml", "README.md", "Cargo.toml", "licensed.txt"):
            with self.subTest(name=name):
                self.assertFalse(is_license_name(name))

    def test_a_folder_that_cannot_be_listed_is_a_clean_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(NoticeError, "cannot list"):
                license_files(Path(tmp) / "gone", "gone 1.0.0")


class ExpressionTest(unittest.TestCase):
    def test_terms_of_an_expression(self) -> None:
        self.assertEqual(license_terms("(MIT OR Apache-2.0) AND Unicode-3.0"), {"MIT", "Apache-2.0", "Unicode-3.0"})
        self.assertEqual(license_terms("Apache-2.0 WITH LLVM-exception"), {"Apache-2.0", "LLVM-exception"})
        self.assertEqual(license_terms("MIT/Apache-2.0"), {"MIT", "Apache-2.0"})

    def test_and_groups(self) -> None:
        self.assertEqual(and_groups("(MIT OR Apache-2.0) AND Unicode-3.0"), 2)
        self.assertEqual(and_groups("BSD-3-Clause AND MIT"), 2)
        self.assertEqual(and_groups("MIT OR Apache-2.0"), 1)
        self.assertEqual(and_groups("MIT OR (Apache-2.0 AND ISC)"), 1)
        self.assertEqual(and_groups(""), 0)


class CommentBlockTest(unittest.TestCase):
    def test_the_block_without_comment_marks(self) -> None:
        source = "int x;\n// Copyright 2024 Example\n//   Permission is granted.\n// END OF NOTICE.\nint y;\n"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "a.c"
            path.write_text(source, encoding="utf-8")
            block = comment_block(path, "Copyright 2024", "END OF", "example")
            self.assertEqual(block, "Copyright 2024 Example\n  Permission is granted.\nEND OF NOTICE.")
            with self.assertRaisesRegex(NoticeError, "example: 'NOT THERE' not found in a.c"):
                comment_block(path, "Copyright 2024", "NOT THERE", "example")


class RenderTest(unittest.TestCase):
    def test_a_text_used_twice_is_printed_once_at_the_end(self) -> None:
        mit = "MIT License\n\nCopyright (c) X\n\nPermission is granted."
        mit_rewrapped = "MIT License\nCopyright (c) X\nPermission\nis granted."
        entries = (
            Entry("one 1.0.0", texts=[Text("LICENSE-MIT", mit)]),
            Entry("two 1.0.0", texts=[Text("LICENSE", mit_rewrapped), Text("NOTICE", "only here")]),
        )
        lines = render([Section("Crates", "intro", entries)]).split("\n")
        self.assertIn("--- LICENSE-MIT: shared text S1 (at the end) ---", lines)
        self.assertIn("--- LICENSE: shared text S1 (at the end) ---", lines)
        self.assertEqual(lines.count("Permission is granted."), 1)
        self.assertEqual(lines.count("--- NOTICE ---"), 1)
        self.assertEqual(lines.count("only here"), 1)
        self.assertEqual(lines.count("shared text S1"), 1)
        self.assertNotIn("shared text S2", lines)


class CrateTextsTest(unittest.TestCase):
    """rust_entries on crates in a temporary folder, with rules given by the test."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def crate(self, name: str, license_expr: str, files: dict[str, str]) -> dict:
        folder = self.root / name
        folder.mkdir()
        (folder / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
        for file_name, body in files.items():
            (folder / file_name).write_text(body, encoding="utf-8")
        return {"id": name, "name": name, "version": "1.0.0", "license": license_expr,
                "manifest_path": str(folder / "Cargo.toml")}

    def test_a_crate_with_its_license_file_gets_it(self) -> None:
        crate = self.crate("plain", "MIT", {"LICENSE-MIT": LONG, "README.md": "readme"})
        [entry] = rust_entries([crate], rules())
        self.assertEqual(entry.title, "plain 1.0.0")
        self.assertEqual([t.label for t in entry.texts], ["LICENSE-MIT"])

    def test_a_crate_without_a_license_file_fails_the_run(self) -> None:
        crates = [self.crate("bare", "MIT", {"README.md": "readme"}), self.crate("fine", "MIT", {"LICENSE": LONG})]
        with self.assertRaises(NoticeError) as caught:
            rust_entries(crates, rules())
        self.assertEqual(str(caught.exception), "no license text found for:\n  bare 1.0.0 (MIT)")

    def test_a_pointer_file_alone_fails(self) -> None:
        crate = self.crate("pointer", "MIT", {"LICENSE": "MIT, see https://example.org/license"})
        with self.assertRaisesRegex(NoticeError, r"pointer 1.0.0: every license file \(LICENSE\) is shorter than 300"):
            rust_entries([crate], rules())

    def test_a_pointer_file_passes_when_allowlisted(self) -> None:
        crate = self.crate("pointer", "MIT", {"LICENSE": "MIT, see https://example.org/license"})
        [entry] = rust_entries([crate], rules(short_ok={"pointer": "checked by hand"}))
        self.assertEqual(entry.title, "pointer 1.0.0")

    def test_an_and_license_needs_a_text_per_group(self) -> None:
        crate = self.crate("both", "BSD-3-Clause AND MIT", {"LICENSE": LONG})
        with self.assertRaisesRegex(NoticeError, "'BSD-3-Clause AND MIT' needs 2 texts, found 1"):
            rust_entries([crate], rules())

    def test_the_same_text_twice_counts_once_for_and(self) -> None:
        crate = self.crate("twice", "BSD-3-Clause AND MIT", {"LICENSE": LONG, "LICENSE-MIT": LONG.replace(" ", "\n")})
        with self.assertRaisesRegex(NoticeError, "needs 2 texts, found 1"):
            rust_entries([crate], rules())

    def test_an_and_license_with_two_texts_passes(self) -> None:
        crate = self.crate("both", "BSD-3-Clause AND MIT", {"LICENSE-BSD": OTHER_LONG, "LICENSE-MIT": LONG})
        [entry] = rust_entries([crate], rules())
        self.assertEqual(len(entry.texts), 2)

    def test_an_and_license_passes_when_allowlisted(self) -> None:
        crate = self.crate("both", "BSD-3-Clause AND MIT", {"LICENSE": LONG})
        [entry] = rust_entries([crate], rules(and_ok={"both": "one file holds both"}))
        self.assertEqual(entry.title, "both 1.0.0")

    def test_an_allowlist_entry_for_a_crate_not_in_the_graph_fails(self) -> None:
        crate = self.crate("plain", "MIT", {"LICENSE": LONG})
        with self.assertRaisesRegex(NoticeError, "SHORT_TEXTS_OK lists crates no longer in the graph: gone"):
            rust_entries([crate], rules(short_ok={"gone": "left"}))

    def test_an_allowlist_entry_for_a_crate_of_the_other_target_passes(self) -> None:
        crate = self.crate("plain", "MIT", {"LICENSE": LONG})
        [entry] = rust_entries([crate], rules(short_ok={"mac-only": "checked"}), graph_names={"plain", "mac-only"})
        self.assertEqual(entry.title, "plain 1.0.0")

    def test_a_fallback_for_a_crate_that_now_ships_a_file_fails(self) -> None:
        crate = self.crate("plain", "MIT", {"LICENSE": LONG})
        fallback = known.Fallback(crates=("plain",), reason="none published", spdx="MPL-2.0")
        with self.assertRaisesRegex(NoticeError, "plain: now ships a license file; remove it from FALLBACKS"):
            rust_entries([crate], rules(fallbacks=(fallback,)))


class UpstreamTextsTest(unittest.TestCase):
    """The objc2 files copied into tools/third_party/, chosen by each crate's declared license."""

    fallback = next(f for f in known.FALLBACKS if "objc2" in f.crates)

    def labels(self, license_expr: str) -> list[str]:
        crate = {"name": "objc2-x", "version": "0.3.2", "license": license_expr}
        return [t.label for t in upstream_texts(crate, self.fallback)]

    def test_an_mit_only_crate_gets_the_explanation_and_the_mit_text(self) -> None:
        self.assertEqual(self.labels("MIT"), ["LICENSE.md (repository)", "LICENSE-MIT.txt (repository)"])

    def test_a_trio_crate_gets_all_three_texts(self) -> None:
        self.assertEqual(
            self.labels("Zlib OR Apache-2.0 OR MIT"),
            [
                "LICENSE.md (repository)",
                "LICENSE-MIT.txt (repository)",
                "LICENSE-APACHE.txt (repository)",
                "LICENSE-ZLIB.txt (repository)",
            ],
        )

    def test_a_declared_term_without_a_copied_text_fails(self) -> None:
        with self.assertRaisesRegex(NoticeError, "objc2-x 0.3.2: no copied text for ISC"):
            self.labels("MIT OR ISC")

    def test_the_copied_mit_text_names_the_author(self) -> None:
        crate = {"name": "objc2", "version": "0.6.5", "license": "MIT"}
        mit = upstream_texts(crate, self.fallback)[1].body
        self.assertTrue(mit.startswith("Copyright 2026 Mads Marquart\n"))


class NoticeMarkTest(unittest.TestCase):
    def test_marks_are_found_in_any_case_and_in_undecodable_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "ggml" / "src").mkdir(parents=True)
            (root / "src").mkdir()
            files = {
                "src/latin1.c": b"/* \xa9 caf\xe9 COPYRIGHT 2020 Someone */\n",
                "src/year.c": b"// (C) 2021 Someone\n",
                "src/licensed.h": b"// Licensed under the MIT license\n",
                "src/call.c": b"#define cond_init(c) init(c)\n// (c) refresh the state\n",
                "ggml/src/plain.c": b"int main(void) { return 0; }\n",
            }
            for path, data in files.items():
                (root / path).write_bytes(data)
            self.assertEqual(marked_files(root), ["src/latin1.c", "src/licensed.h", "src/year.c"])

    def test_a_backend_folder_is_scanned_with_its_subfolders_only_when_given(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shaders = root / "ggml" / "src" / "ggml-vulkan" / "vulkan-shaders"
            shaders.mkdir(parents=True)
            (shaders / "rope.comp").write_bytes(b"// Copyright 2024 Someone\n")
            self.assertEqual(marked_files(root), [])
            self.assertEqual(
                marked_files(root, ("ggml/src/ggml-vulkan",)), ["ggml/src/ggml-vulkan/vulkan-shaders/rope.comp"]
            )

    def test_every_checked_feature_is_scanned_or_says_why_not(self) -> None:
        scanned, excused = set(known.LLAMA_SCAN_BY_FEATURE), set(known.LLAMA_FEATURES_WITHOUT_SCAN)
        self.assertEqual(scanned & excused, set())
        self.assertEqual(scanned | excused, set(known.LLAMA_CHECKED_FEATURES))

    def test_only_the_vulkan_feature_adds_a_folder(self) -> None:
        self.assertEqual(backend_folders({"vulkan", "metal", "common"}), ("ggml/src/ggml-vulkan",))
        self.assertEqual(backend_folders({"metal"}), ())

    def test_a_missing_backend_folder_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(NoticeError, "backend folders not found: ggml/src/ggml-vulkan"):
                marked_files(Path(tmp), ("ggml/src/ggml-vulkan",))


class LlamaFeatureScanTest(unittest.TestCase):
    """The features of llama-cpp-sys-2 in the graph decide which backend folders are scanned."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        crate = Path(self.tmp.name) / "llama-cpp-sys-2"
        llama = crate / known.LLAMA_DIR
        (llama / "vendor").mkdir(parents=True)
        (llama / "ggml" / "src" / "ggml-vulkan").mkdir(parents=True)
        (llama / "ggml" / "src" / "ggml-vulkan" / "new.comp").write_bytes(b"// Copyright 2025 Someone\n")
        self.package = {"id": "sys", "name": known.LLAMA_SYS_CRATE, "version": "1.0.0",
                        "manifest_path": str(crate / "Cargo.toml")}

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def error(self, features: list[str]) -> str:
        with self.assertRaises(NoticeError) as caught:
            vendored_entries(Graph([self.package], {"sys": features}))
        return str(caught.exception)

    def test_with_vulkan_on_its_folder_is_scanned(self) -> None:
        self.assertIn("ggml/src/ggml-vulkan/new.comp", self.error(["vulkan"]))

    def test_without_vulkan_its_folder_is_not(self) -> None:
        self.assertNotIn("ggml-vulkan", self.error([]))


class TargetTest(unittest.TestCase):
    """The two bundled files and the builds they describe."""

    @staticmethod
    def target(os_name: str) -> tool.Target:
        [found] = [t for t in tool.TARGETS if t.os_name == os_name]
        return found

    def test_macos_keeps_its_file_and_its_cargo_command(self) -> None:
        mac = self.target("macOS")
        self.assertEqual((mac.output.name, mac.triple, mac.features), ("THIRD_PARTY_NOTICES.txt", "aarch64-apple-darwin", ()))
        self.assertEqual(
            metadata_command(mac.triple, mac.features),
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "aarch64-apple-darwin"],
        )

    def test_windows_is_the_msvc_build_with_vulkan(self) -> None:
        windows = self.target("Windows")
        self.assertEqual(windows.output.name, "THIRD_PARTY_NOTICES.windows.txt")
        self.assertEqual((windows.triple, windows.features), ("x86_64-pc-windows-msvc", ("vulkan",)))
        self.assertEqual(metadata_command(windows.triple, windows.features)[-2:], ["--features", "vulkan"])

    def test_cargo_output_is_decoded_as_utf8_whatever_the_locale(self) -> None:
        done = subprocess.CompletedProcess(args=[], returncode=0, stdout="{}", stderr="")
        with mock.patch.object(notices_rust.subprocess, "run", return_value=done) as run:
            self.assertEqual(cargo_metadata(Path("."), "x86_64-pc-windows-msvc", ("vulkan",)), {})
        self.assertEqual(run.call_args.kwargs["encoding"], "utf-8")


class OutputFileTest(unittest.TestCase):
    """Both files are written as UTF-8 with LF, and --check compares their bytes."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.mac = Path(self.tmp.name) / "THIRD_PARTY_NOTICES.txt"
        self.windows = Path(self.tmp.name) / "THIRD_PARTY_NOTICES.windows.txt"

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_written_bytes_are_utf8_with_lf(self) -> None:
        tool.write_output(self.mac, "notices\n\u00e9\u65e5\n")
        self.assertEqual(self.mac.read_bytes(), "notices\n\u00e9\u65e5\n".encode("utf-8"))

    def test_both_files_are_checked(self) -> None:
        tool.write_output(self.mac, "mac\n")
        tool.write_output(self.windows, "old\n")
        self.assertEqual(tool.stale_outputs({self.mac: "mac\n", self.windows: "new\n"}), [self.windows])
        self.assertEqual(tool.stale_outputs({self.mac: "mac\n", self.windows: "old\n"}), [])

    def test_a_missing_file_or_crlf_line_ends_are_stale(self) -> None:
        self.mac.write_bytes(b"a\r\nb\r\n")
        self.assertEqual(tool.stale_outputs({self.mac: "a\nb\n", self.windows: "w\n"}), [self.mac, self.windows])


class LocalPathTest(unittest.TestCase):
    def test_personal_folders_of_either_os_are_rejected(self) -> None:
        for text in ("at /Users/someone/x", "at C:\\Users\\someone\\x", "at c:/users/someone", "D:\\USERS\\a"):
            with self.subTest(text=text):
                with self.assertRaisesRegex(NoticeError, "local path"):
                    check_no_local_paths(text, Path("/nowhere/repo"))

    def test_the_repository_in_either_separator_form_is_rejected(self) -> None:
        cases = ((Path("D:\\dev\\repo"), "see D:/dev/repo/tools"), (Path("/srv/repo"), "see \\srv\\repo\\tools"))
        for repo, text in cases:
            with self.subTest(text=text):
                with self.assertRaisesRegex(NoticeError, "local path"):
                    check_no_local_paths(text, repo)

    def test_the_word_users_alone_passes(self) -> None:
        check_no_local_paths("Users of the software, and C: drives", Path("/nowhere/repo"))


class SdkPartTest(unittest.TestCase):
    """Code from an SDK that a crate or llama.cpp links in, listed when its crate (and feature) is in the graph."""

    part = known.SdkPart(
        name="Example SDK headers",
        license="MIT",
        url="https://example.org/sdk",
        crate="sys-crate",
        feature="gpu",
        note="Compiled in from the SDK.",
        files=(known.SdkFile(file=known.MIT_BODY, label="MIT body"),),
        source="example.org, version 1",
    )

    def graph(self, features: list[str]) -> Graph:
        return Graph([package("sys", "sys-crate", "1.0.0")], {"sys": features})

    def test_listed_when_the_crate_has_the_feature(self) -> None:
        [entry] = sdk_entries(self.graph(["gpu"]), (self.part,))
        self.assertEqual(entry.title, "Example SDK headers")
        self.assertIn(("License", "MIT"), entry.fields)
        self.assertEqual([t.label for t in entry.texts], ["MIT body"])

    def test_left_out_without_the_feature(self) -> None:
        self.assertEqual(sdk_entries(self.graph([]), (self.part,)), [])

    def test_a_part_without_a_feature_needs_only_its_crate(self) -> None:
        part = dataclasses.replace(self.part, feature=None)
        self.assertEqual(len(sdk_entries(self.graph([]), (part,))), 1)
        self.assertEqual(sdk_entries(Graph([], {}), (part,)), [])

    def test_start_and_end_print_only_that_block(self) -> None:
        file = known.SdkFile(file="any", label="block", start="BEGIN", end="END")
        with mock.patch.object(notices_sdk, "data_text", return_value="before\nBEGIN a\nmiddle\nEND b\nEND c\n"):
            self.assertEqual(part_text(self.part, file), Text("block", "BEGIN a\nmiddle\nEND b"))

    def test_the_macos_graph_gets_no_sdk_section(self) -> None:
        llama = package("sys", known.LLAMA_SYS_CRATE, "0.1.0")
        mac_like = Graph([llama, package("objc", "objc2", "0.6.0")], {"sys": ["common", "default", "metal"]})
        self.assertEqual(tool.sdk_section(mac_like), [])

    def test_the_summary_names_sdk_parts_only_when_listed(self) -> None:
        first = "Licenses (Rust crates, llama.cpp parts{}, JS packages):"
        plain = summary([Section("Rust crates", "intro", ())], [])
        with_sdk = summary([Section(notices_sdk.SDK_HEADING, "intro", ())], [])
        self.assertEqual(plain.split("\n")[0], first.format(""))
        self.assertEqual(with_sdk.split("\n")[0], first.format(", SDK parts"))

    def test_a_part_in_no_target_fails(self) -> None:
        check_parts_used([self.graph([]), self.graph(["gpu"])], (self.part,))
        with self.assertRaisesRegex(NoticeError, "Example SDK headers: sys-crate .gpu. is in no target's graph"):
            check_parts_used([self.graph([])], (self.part,))


class RenderAllTest(unittest.TestCase):
    """render_all checks the rules against every target's crates together."""

    def graphs(self) -> list[Graph]:
        sdk_crates = [package("sys", known.LLAMA_SYS_CRATE, "0.1.0"), package("wv", "webview2-com-sys", "0.1.0")]
        mac = Graph([package("m", "mac-only", "1.0.0")], {})
        windows = Graph([*sdk_crates, package("w", "windows-only", "1.0.0")], {"sys": ["vulkan"]})
        return [mac, windows]

    def render(self, given: Rules) -> dict[Path, str]:
        sections = [Section("one", "intro", ()), Section("two", "intro", ())]
        with mock.patch.object(tool, "target_graph", side_effect=self.graphs()), \
                mock.patch.object(tool, "build_sections", return_value=sections), \
                contextlib.redirect_stdout(io.StringIO()):
            return tool.render_all(given)

    def test_a_rule_for_a_crate_of_one_target_passes(self) -> None:
        outputs = self.render(rules(short_ok={"mac-only": "checked", "windows-only": "checked"}))
        self.assertEqual(set(outputs), {t.output for t in tool.TARGETS})

    def test_a_rule_for_a_crate_of_no_target_fails(self) -> None:
        with self.assertRaisesRegex(NoticeError, "SHORT_TEXTS_OK lists crates no longer in the graph: gone"):
            self.render(rules(short_ok={"gone": "left"}))


if __name__ == "__main__":
    unittest.main()
