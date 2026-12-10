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
    ZENZ_NAME,
    Resolved,
    check_sources,
    find_fallbacks,
    resolve_sources,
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


if __name__ == "__main__":
    unittest.main()
