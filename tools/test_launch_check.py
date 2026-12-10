"""Tests for how launch_check.py finds and checks the files for the present
scenario. Stdlib only; nothing is built or launched.

    python3 -m unittest discover -s tools   # from the repository root
"""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path

from launch_check import (
    EXPECTED,
    FALLBACK_ORIGIN,
    MODELS_DIR_ENV,
    PROOFREAD_NAME,
    SYSTEM_DIC_ENV,
    SYSTEM_DIC_NAME,
    WEBVIEW_RS,
    BrowserLook,
    Result,
    browser_line,
    check_webview,
    ZENZ_NAME,
    Resolved,
    check_sources,
    find_fallbacks,
    missing_switches,
    resolve_sources,
    webview_switches,
)

NO_FALLBACKS = {expected.name: None for expected in EXPECTED}


def rooted(path: str) -> Path:
    """`path` as resolve_sources makes it: on Windows a path such as
    `/opt/models` gets the current drive."""
    return Path(os.path.abspath(path))


def by_name(resolved: tuple[Resolved, ...]) -> dict[str, Resolved]:
    return {source.name: source for source in resolved}


class ResolveSourcesTest(unittest.TestCase):
    def test_options_beat_variables(self) -> None:
        env = {MODELS_DIR_ENV: "/env/models", SYSTEM_DIC_ENV: "/env/system.dic"}
        found = by_name(resolve_sources(Path("/opt/models"), Path("/opt/dic"), env, NO_FALLBACKS))
        self.assertEqual(found[ZENZ_NAME].path, rooted("/opt/models") / ZENZ_NAME)
        self.assertEqual(found[ZENZ_NAME].origin, "--models-dir")
        self.assertEqual(found[SYSTEM_DIC_NAME].path, rooted("/opt/dic"))
        self.assertEqual(found[SYSTEM_DIC_NAME].origin, "--system-dic")

    def test_variables_are_used_without_options(self) -> None:
        env = {MODELS_DIR_ENV: "/env/models", SYSTEM_DIC_ENV: "/env/system.dic"}
        found = by_name(resolve_sources(None, None, env, NO_FALLBACKS))
        self.assertEqual(found[PROOFREAD_NAME].path, rooted("/env/models") / PROOFREAD_NAME)
        self.assertEqual(found[PROOFREAD_NAME].origin, MODELS_DIR_ENV)
        self.assertEqual(found[SYSTEM_DIC_NAME].path, rooted("/env/system.dic"))
        self.assertEqual(found[SYSTEM_DIC_NAME].origin, SYSTEM_DIC_ENV)

    def test_the_dictionary_variable_beats_the_models_dir_option(self) -> None:
        env = {SYSTEM_DIC_ENV: "/env/system.dic"}
        found = by_name(resolve_sources(Path("/opt/models"), None, env, NO_FALLBACKS))
        self.assertEqual(found[SYSTEM_DIC_NAME].path, rooted("/env/system.dic"))
        self.assertEqual(found[ZENZ_NAME].path, rooted("/opt/models") / ZENZ_NAME)

    def test_an_empty_variable_counts_as_unset(self) -> None:
        env = {MODELS_DIR_ENV: "", SYSTEM_DIC_ENV: ""}
        fallbacks = {name: Path("/repo") / name for name in NO_FALLBACKS}
        for source in resolve_sources(None, None, env, fallbacks):
            self.assertEqual(source.path, Path("/repo") / source.name)
            self.assertEqual(source.origin, FALLBACK_ORIGIN)

    def test_the_models_dir_gives_the_three_default_names(self) -> None:
        found = resolve_sources(Path("/m"), None, {}, NO_FALLBACKS)
        self.assertEqual(
            [source.path for source in found],
            [rooted("/m/zenz-v3.2-small-Q5_K_M.gguf"), rooted("/m/nogoji-proofread-v1-Q8_0.gguf"), rooted("/m/system.dic")],
        )

    def test_a_relative_path_is_made_absolute(self) -> None:
        found = by_name(resolve_sources(None, Path("dic/system.dic"), {}, NO_FALLBACKS))
        self.assertEqual(found[SYSTEM_DIC_NAME].path, Path(os.getcwd()) / "dic" / "system.dic")

    def test_nothing_given_and_no_fallback_is_none(self) -> None:
        for source in resolve_sources(None, None, {}, NO_FALLBACKS):
            self.assertIsNone(source.path)
        _, problems = check_sources(resolve_sources(None, None, {}, NO_FALLBACKS))
        self.assertEqual(len(problems), 3)


class FindFallbacksTest(unittest.TestCase):
    def test_a_missing_fallback_is_none(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(find_fallbacks(Path(tmp)), NO_FALLBACKS)

    def test_the_dictionary_is_found_under_any_python3(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            dic = repo / "eval/.venv/lib/python3.99/site-packages/sudachidict_core/resources/system.dic"
            dic.parent.mkdir(parents=True)
            dic.write_bytes(b"")
            (repo / "models" / "zenz").mkdir(parents=True)
            (repo / "models" / "zenz" / ZENZ_NAME).write_bytes(b"")
            found = find_fallbacks(repo)
        self.assertEqual(found[SYSTEM_DIC_NAME], dic)
        self.assertEqual(found[ZENZ_NAME], repo / "models" / "zenz" / ZENZ_NAME)
        self.assertIsNone(found[PROOFREAD_NAME])


class CheckSourcesTest(unittest.TestCase):
    def test_a_given_missing_path_is_reported_not_replaced(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fallback = root / "fallback.dic"
            fallback.write_bytes(b"")
            fallbacks = {**NO_FALLBACKS, SYSTEM_DIC_NAME: fallback}
            missing = root / "nowhere" / "system.dic"
            found = by_name(resolve_sources(None, missing, {}, fallbacks))
            self.assertEqual(found[SYSTEM_DIC_NAME].path, missing)
            _, problems = check_sources((found[SYSTEM_DIC_NAME],))
        self.assertEqual(len(problems), 1)
        self.assertIn(str(missing), problems[0])
        self.assertIn("does not exist", problems[0])
        self.assertIn("--system-dic", problems[0])

    def test_a_missing_file_in_the_models_dir_does_not_fall_back(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fallbacks = {name: root / name for name in NO_FALLBACKS}
            found = resolve_sources(root / "empty", None, {}, fallbacks)
            _, problems = check_sources(found)
        self.assertEqual([source.origin for source in found], ["--models-dir"] * 3)
        self.assertEqual(len(problems), 3)

    def test_every_problem_is_reported_together(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            models = Path(tmp)
            (models / ZENZ_NAME).write_bytes(b"short")
            (models / PROOFREAD_NAME).mkdir()
            found = resolve_sources(models, None, {}, NO_FALLBACKS)
            sources, problems = check_sources(found)
        self.assertEqual(sources, ())
        self.assertEqual(len(problems), 3)
        self.assertIn("is 5 bytes, expected 73871936", problems[0])
        self.assertIn("is not a regular file", problems[1])
        self.assertIn("does not exist", problems[2])

    def test_a_symlink_to_a_file_of_the_right_size_passes(self) -> None:
        sizes = {expected.name: expected.size for expected in EXPECTED}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            real = root / "real.dic"
            with real.open("wb") as file:
                file.truncate(sizes[SYSTEM_DIC_NAME])  # sparse, no disk space used
            link = root / "link.dic"
            try:
                link.symlink_to(real)
            except OSError as error:
                if os.name != "nt":
                    raise
                self.skipTest(f"Windows allows symbolic links only in Developer Mode ({error.winerror})")
            found = by_name(resolve_sources(None, link, {}, NO_FALLBACKS))
            sources, problems = check_sources((found[SYSTEM_DIC_NAME],))
            self.assertEqual(problems, [])
            self.assertEqual([(source.name, source.path) for source in sources], [(SYSTEM_DIC_NAME, real.resolve())])


class WebviewSwitchesTest(unittest.TestCase):
    """The Windows check of WebView2's command line (check_webview)."""

    def test_reads_every_switch_in_browser_args_with_its_value(self) -> None:
        switches = webview_switches(WEBVIEW_RS.read_text(encoding="utf-8"))
        self.assertEqual(len(switches), 9)
        self.assertEqual(switches[0], "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection")
        self.assertIn('--host-resolver-rules="MAP * ~NOTFOUND, EXCLUDE localhost"', switches)
        self.assertEqual(len(switches), len(set(switches)))

    def test_a_source_without_browser_args_stops_the_check(self) -> None:
        with self.assertRaises(SystemExit):
            webview_switches('const OTHER: &str = " --no-pings";')

    def test_a_switch_counts_only_whole_with_its_value(self) -> None:
        line = (
            'msedgewebview2.exe --disable-sync-x --x--no-pings --disable-features=msWebOOUI '
            '--host-resolver-rules="MAP * ~NOTFOUND" --no-proxy-server'
        )
        wanted = [
            "--disable-sync",
            "--no-pings",
            "--disable-features=msWebOOUI,msPdfOOUI",
            '--host-resolver-rules="MAP * ~NOTFOUND"',
            "--no-proxy-server",
        ]
        self.assertEqual(missing_switches(wanted, line), wanted[:3])
        self.assertEqual(missing_switches(["--no-pings"], ""), ["--no-pings"])

    def test_the_browser_is_the_process_without_a_type(self) -> None:
        stdout = "x.exe --type=renderer --a\n\nx.exe --embedded-browser-webview=1 --b\nx.exe --type=gpu-process\n"
        self.assertEqual(browser_line(stdout), "x.exe --embedded-browser-webview=1 --b")
        self.assertIsNone(browser_line("x.exe --type=renderer\n"))
        self.assertIsNone(browser_line(""))

    def test_check_webview_tells_an_error_from_no_process_and_missing_switches(self) -> None:
        def failures(look: BrowserLook) -> list[str]:
            result = Result("present")
            check_webview(result, look)
            return result.failures

        error = failures(BrowserLook(None, error="PowerShell did not answer within 60 s"))
        self.assertEqual(len(error), 1)
        self.assertIn("did not answer", error[0])
        no_process = failures(BrowserLook(None))
        self.assertEqual(len(no_process), 1)
        self.assertIn("a WebView2 browser process", no_process[0])
        missing = failures(BrowserLook("msedgewebview2.exe --no-pings"))
        self.assertEqual(len(missing), 1)
        self.assertIn("with_browser_args", missing[0])
        self.assertIn("--disable-sync", missing[0])
        self.assertEqual(failures(BrowserLook(" ".join(webview_switches(WEBVIEW_RS.read_text(encoding="utf-8"))))), [])


if __name__ == "__main__":
    unittest.main()
