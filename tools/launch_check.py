#!/usr/bin/env python3
r"""Launch check: starts the debug nogoji binary on a scratch data folder and
reads its log. Stdlib only. See app/E2E.md (C).

    python3 tools/launch_check.py                  # build, then both scenarios
    python3 tools/launch_check.py --no-build       # use the binary as it is
    python3 tools/launch_check.py missing          # one scenario
    python3 tools/launch_check.py --keep present   # keep the scratch folder
    python3 tools/launch_check.py --no-build --binary PATH   # e.g. the binary in a built .app
    python3 tools/launch_check.py --models-dir DIR present   # the three files for present
    python3 tools/launch_check.py --system-dic PATH present  # only the dictionary
    python3 tools/launch_check.py --check-sources  # find and check the files; launch nothing

Scenarios:
- missing: an empty data folder. The first-run window waits (suppressed),
  nothing downloads, and the models folder is created empty and 0700.
  Needs none of the files below.
- present: the three files linked into the scratch models folder at their
  default names. No first-run window; the engine loads the models.

Files for present (each one is taken from the first that applies):
- system.dic only: --system-dic PATH, then NOGOJI_TEST_SYSTEM_DIC=PATH.
- all three: --models-dir DIR, then NOGOJI_TEST_MODELS_DIR=DIR. DIR is laid
  out like the app's models folder after its first-run download
  (zenz-v3.2-small-Q5_K_M.gguf, nogoji-proofread-v1-Q8_0.gguf, system.dic).
- optional developer fallback: REPO/models/ for the two models and the
  sudachidict_core copy in eval/.venv for the dictionary.
A given path is used as it is: when it is missing, the check says so and
does not fall back. All files are checked (regular file, expected size)
before anything is built or launched.

Safety:
- Always NOGOJI_NO_DIALOGS=1 (no modal dialog on screen) and NOGOJI_DATA_DIR
  set to a fresh folder from tempfile.mkdtemp (the system temp dir). The
  real data folder and ~/Library/LaunchAgents are never written: a debug
  build skips the login item at startup. A --models-dir in the real data
  folder is only read (the scratch folder links to its files). A release
  build rewrites the real login item when it is on and the binary is
  installed, so --binary refuses /Applications and ~/Applications, and a
  `login_item at startup: on, rewritten` line fails the check.
- Stops only the PID it started (SIGTERM, then SIGKILL after a grace).
- Removes only the scratch folders it created.

Windows (run it with `py -3`, from a shell where `cargo build` works):
- The binary is nogoji.exe; the real data folder is %APPDATA%\nogoji.
- The installed locations --binary refuses are the per-user installer's
  %LOCALAPPDATA%\nogoji and the program folders (%LOCALAPPDATA%\Programs,
  Program Files, Program Files (x86)): a release build there rewrites the
  real Run value when the sign-in item is on.
- present links the files in with a symbolic link when Windows allows one
  (Developer Mode), else with a hard link (same drive only); otherwise it
  says so and fails. A hard link is the source file itself: the app only
  reads the model files, and on 2026-12-10 the sources' icacls and SHA-256
  were the same before and after two present runs.
- The models folder's 0700 check is skipped: Windows has no mode bits (the
  app sets the folder's permissions itself).
- The app is stopped with `taskkill /PID <pid> /T /F` (its WebView2
  processes with it).
- present also reads the command line of the app's WebView2 browser
  process (msedgewebview2.exe, a child of nogoji.exe, without --type=)
  and fails when a switch in BROWSER_ARGS
  (app/src-tauri/src/platform/windows/webview.rs) is missing.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from pathlib import Path

WINDOWS = sys.platform == "win32"
REPO = Path(__file__).resolve().parent.parent
TAURI_DIR = REPO / "app" / "src-tauri"
DEFAULT_BINARY = TAURI_DIR / "target" / "debug" / ("nogoji.exe" if WINDOWS else "nogoji")
WEBVIEW_RS = TAURI_DIR / "src" / "platform" / "windows" / "webview.rs"
BROWSER_LOOK_TIMEOUT_S = 60
BROWSER_APPEAR_S = 10


def windows_folder(variable: str, fallback: Path) -> Path:
    """A folder from a Windows environment variable such as APPDATA."""
    value = os.environ.get(variable)
    return Path(value) if value else fallback


if WINDOWS:
    REAL_DATA_DIR = windows_folder("APPDATA", Path.home() / "AppData" / "Roaming") / "nogoji"
else:
    REAL_DATA_DIR = Path.home() / "Library" / "Application Support" / "nogoji"

READY = re.compile(r"^\[\d\d:\d\d:\d\d\.\d{3}Z\] ready hotkey=", re.M)
PANIC = re.compile(r"\] panic at ")
READY_TIMEOUT_S = 60.0
ENGINE_TIMEOUT_S = 120.0
# After the expected lines: long enough for an unwanted line to show up.
GRACE_S = 3.0
STOP_GRACE_S = 10.0
POLL_S = 0.2

# Lines shown under each verdict, so the output says what was seen.
SHOWN = ("ready hotkey=", "login_item at startup", "onboarding:", "dialog suppressed", "engine:", "download:", "panic at", "startup failed")
FIRST_RUN_SUPPRESSED = "dialog suppressed (NOGOJI_NO_DIALOGS): first-run window"
FILES_MISSING = re.compile(
    r"onboarding: files missing assets=3 bytes=1649142384; the model worker waits for the download"
)
MODELS_READY = re.compile(r"\] engine: models ready load_ms=\d+")
LOAD_FAILED = "engine: load failed"
# Added to the log when the app exits cleanly before `ready`. A release build
# does that when another nogoji is running (tauri-plugin-single-instance).
HANDOFF_HINT = "(launch_check: exited with status 0 before `ready`; another nogoji may be running)"
# A release build logs this when it rewrote the real login item (the
# ~/Library/LaunchAgents plist; the Run value on Windows). NOGOJI_DATA_DIR
# does not cover the login item.
LOGIN_ITEM_REWRITTEN = "login_item at startup: on, rewritten"
# Installed locations. A release binary there rewrites the real login item.
if WINDOWS:
    _LOCAL = windows_folder("LOCALAPPDATA", Path.home() / "AppData" / "Local")
    INSTALLED_ROOTS = (
        _LOCAL / "nogoji",
        _LOCAL / "Programs",
        windows_folder("ProgramFiles", Path("C:/Program Files")),
        windows_folder("ProgramFiles(x86)", Path("C:/Program Files (x86)")),
    )
    LOGIN_ITEM_PLACE = "the Run value"
    BUILT_BINARY_HINT = "Use nogoji.exe under target\\release instead."
else:
    INSTALLED_ROOTS = (Path("/Applications"), Path.home() / "Applications")
    LOGIN_ITEM_PLACE = "~/Library/LaunchAgents"
    BUILT_BINARY_HINT = "Use the binary in the built .app under target/ instead."


@dataclass(frozen=True)
class Expected:
    """A file the present scenario links in. `name` is the app's default
    file name in its models folder (config DEFAULT_*; download/assets.rs);
    `size` is its size on disk. `fallback` is a glob under the repo (the
    optional developer fallback)."""

    name: str
    size: int
    fallback: str


ZENZ_NAME = "zenz-v3.2-small-Q5_K_M.gguf"
PROOFREAD_NAME = "nogoji-proofread-v1-Q8_0.gguf"
SYSTEM_DIC_NAME = "system.dic"
EXPECTED = (
    Expected(ZENZ_NAME, 73_871_936, f"models/zenz/{ZENZ_NAME}"),
    Expected(PROOFREAD_NAME, 1_498_332_544, f"models/{PROOFREAD_NAME}"),
    # SudachiDict core 20261015 (the file the app extracts from its zip).
    Expected(SYSTEM_DIC_NAME, 202_236_003, "eval/.venv/lib/python3*/site-packages/sudachidict_core/resources/system.dic"),
)
MODELS_DIR_ENV = "NOGOJI_TEST_MODELS_DIR"
SYSTEM_DIC_ENV = "NOGOJI_TEST_SYSTEM_DIC"
FALLBACK_ORIGIN = "optional developer fallback"
SOURCES_HELP = (
    f"give the files with --models-dir DIR or {MODELS_DIR_ENV}=DIR, a folder laid out like the app's "
    f"models folder after its first-run download ({', '.join(e.name for e in EXPECTED)}; for example "
    f"~/Library/Application Support/nogoji/models, which is only read). Give the dictionary alone with "
    f"--system-dic PATH or {SYSTEM_DIC_ENV}=PATH. The URLs are in app/src-tauri/src/download/assets.rs; "
    f"see app/E2E.md (C). When none of these is given: the {FALLBACK_ORIGIN} (REPO/models, eval/.venv). "
    "The missing scenario alone needs none of them: launch_check.py missing"
)


@dataclass(frozen=True)
class Resolved:
    """Where one expected file is to come from. `path` is None when nothing
    gives it; `origin` says which option, variable or fallback chose it."""

    name: str
    size: int
    path: Path | None
    origin: str


@dataclass(frozen=True)
class Source:
    """A checked file to link into the scratch models folder."""

    name: str
    path: Path


def absolute(path: Path) -> Path:
    """`path` with ~ expanded, made absolute against the current folder.
    Symlinks are left in place (the check resolves them)."""
    return Path(os.path.abspath(path.expanduser()))


def given(option: Path | None, flag: str, env: Mapping[str, str], key: str) -> tuple[Path, str] | None:
    """The option if given, else the variable if set and not empty."""
    if option is not None:
        return absolute(option), flag
    value = env.get(key, "")
    if value:
        return absolute(Path(value)), key
    return None


def find_fallbacks(repo: Path) -> dict[str, Path | None]:
    """The optional developer fallback for each expected file: the first
    regular file (sorted) that matches its glob under `repo`, else None."""
    found: dict[str, Path | None] = {}
    for expected in EXPECTED:
        matches = sorted(path for path in repo.glob(expected.fallback) if path.is_file())
        found[expected.name] = matches[0] if matches else None
    return found


def resolve_sources(
    models_dir: Path | None,
    system_dic: Path | None,
    env: Mapping[str, str],
    fallbacks: Mapping[str, Path | None],
) -> tuple[Resolved, ...]:
    """Picks a path for each expected file, without looking at the disk.
    system.dic: --system-dic, then NOGOJI_TEST_SYSTEM_DIC. Every file:
    --models-dir, then NOGOJI_TEST_MODELS_DIR (DIR/<name>), then the
    fallback. A given path is kept even if it is missing, so the check
    names it instead of using another file."""
    models = given(models_dir, "--models-dir", env, MODELS_DIR_ENV)
    dic = given(system_dic, "--system-dic", env, SYSTEM_DIC_ENV)
    resolved = []
    for expected in EXPECTED:
        if expected.name == SYSTEM_DIC_NAME and dic is not None:
            path, origin = dic
        elif models is not None:
            path, origin = models[0] / expected.name, models[1]
        elif fallbacks.get(expected.name) is not None:
            path, origin = fallbacks[expected.name], FALLBACK_ORIGIN
        else:
            path, origin = None, "not given"
        resolved.append(Resolved(expected.name, expected.size, path, origin))
    return tuple(resolved)


def check_source(source: Resolved) -> tuple[Path | None, str | None]:
    """The real path of a regular file of the expected size, or a problem."""
    if source.path is None:
        return None, f"{source.name}: not given, and the {FALLBACK_ORIGIN} is not there"
    where = f"{source.path} (from {source.origin})"
    try:
        real = source.path.resolve()
        info = real.stat()
    except FileNotFoundError:
        return None, f"{source.name}: {where} does not exist"
    except (OSError, RuntimeError) as error:
        return None, f"{source.name}: {where} cannot be read ({error})"
    if not stat.S_ISREG(info.st_mode):
        return None, f"{source.name}: {where} is not a regular file"
    if info.st_size != source.size:
        return None, f"{source.name}: {where} is {info.st_size} bytes, expected {source.size}"
    return real, None


def check_sources(resolved: tuple[Resolved, ...]) -> tuple[tuple[Source, ...], list[str]]:
    """Checks every file; returns the files to link and all the problems."""
    sources, problems = [], []
    for source in resolved:
        real, problem = check_source(source)
        if problem is not None:
            problems.append(problem)
        elif real is not None:
            sources.append(Source(source.name, real))
    return tuple(sources), problems


def sources_failure(problems: list[str]) -> str:
    lines = ["FAIL: the files for the present scenario:", *(f"  - {problem}" for problem in problems)]
    return "\n".join([*lines, f"  {SOURCES_HELP}"])


@dataclass
class Result:
    name: str
    failures: list[str] = field(default_factory=list)
    log: str = ""

    def check(self, ok: bool, what: str) -> None:
        if not ok:
            self.failures.append(what)


def build() -> None:
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")
    print(f"building {DEFAULT_BINARY.relative_to(REPO)} …", flush=True)
    subprocess.run([cargo, "build", "-q", "--bin", "nogoji"], cwd=TAURI_DIR, check=True)


def child_env(data_dir: Path) -> dict[str, str]:
    """The caller's environment without any NOGOJI_* switch (a demo transform
    would skip the first-run gate), plus the two the check needs."""
    env = {key: value for key, value in os.environ.items() if not key.startswith("NOGOJI_")}
    env["NOGOJI_NO_DIALOGS"] = "1"
    env["NOGOJI_DATA_DIR"] = str(data_dir)
    return env


def wait_for(log_path: Path, process: subprocess.Popen, done, timeout: float) -> str:
    """Reads the log until `done(text)` is true, the process exits, a panic
    shows, or `timeout` passes. Returns the log so far."""
    deadline = time.monotonic() + timeout
    while True:
        text = log_path.read_text(encoding="utf-8", errors="replace")
        if done(text) or PANIC.search(text) or process.poll() is not None:
            return text
        if time.monotonic() >= deadline:
            return text
        time.sleep(POLL_S)


def stop(process: subprocess.Popen) -> None:
    """Stops the one process this script started, by its PID only."""
    if process.poll() is not None:
        return
    if WINDOWS:
        # By PID only; /T takes the app's WebView2 processes with it.
        subprocess.run(
            ["taskkill", "/PID", str(process.pid), "/T", "/F"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        process.wait(timeout=STOP_GRACE_S)
        return
    process.send_signal(signal.SIGTERM)
    try:
        process.wait(timeout=STOP_GRACE_S)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=STOP_GRACE_S)


def webview_switches(source: str) -> list[str]:
    """The switches in BROWSER_ARGS, name and value, one per string in its
    concat! (`\\"` read as `"`)."""
    marker = "pub const BROWSER_ARGS"
    if marker not in source:
        raise SystemExit(f"FAIL: `{marker}` not found in {WEBVIEW_RS}")
    body = source.split(marker, 1)[1].split(");", 1)[0]
    found = re.findall(r'^\s*" ?(--(?:[^"\\]|\\")+)",?\s*$', body, re.MULTILINE)
    return [switch.replace('\\"', '"') for switch in found]


def missing_switches(switches: list[str], command_line: str) -> list[str]:
    """The switches that are not in `command_line` as whole switches, value
    included."""
    return [
        s for s in switches if not re.search(r"(?<![\w-])" + re.escape(s) + r"(?=\s|$)", command_line)
    ]


def browser_line(stdout: str) -> str | None:
    """The browser process among WebView2's processes: the one without
    --type= (its renderers and helpers carry one)."""
    lines = [line for line in stdout.splitlines() if line.strip() and "--type=" not in line]
    return lines[0] if lines else None


def browser_command_line(pid: int) -> str | None:
    """Windows: the command line of the WebView2 browser process that `pid`
    started. Raises TimeoutExpired, OSError, or CalledProcessError when
    PowerShell does not answer."""
    script = (
        f"Get-CimInstance Win32_Process -Filter \"ParentProcessId={int(pid)} AND Name='msedgewebview2.exe'\" "
        "| ForEach-Object { $_.CommandLine }"
    )
    done = subprocess.run(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=BROWSER_LOOK_TIMEOUT_S,
        check=True,
    )
    return browser_line(done.stdout)


def run_app(binary: Path, data_dir: Path, log_path: Path, until, timeout: float, inspect=None) -> str:
    """Starts the binary, waits for `ready` and then for `until`, then a grace
    period, calls `inspect(pid)` when the app still runs, stops it and
    returns the whole log."""
    with log_path.open("wb") as log_file:
        process = subprocess.Popen(
            [str(binary)],
            env=child_env(data_dir),
            stdin=subprocess.DEVNULL,
            stdout=log_file,
            stderr=subprocess.STDOUT,
            cwd=data_dir,
        )
    try:
        text = wait_for(log_path, process, lambda t: READY.search(t) is not None, READY_TIMEOUT_S)
        if READY.search(text) and not PANIC.search(text):
            text = wait_for(log_path, process, until, timeout)
            time.sleep(GRACE_S)
            if inspect is not None and process.poll() is None:
                inspect(process.pid)
        exited = process.poll()
    finally:
        stop(process)
    text = log_path.read_text(encoding="utf-8", errors="replace")
    if exited is not None:
        if exited == 0 and READY.search(text) is None:
            text += f"\n{HANDOFF_HINT}\n"
        text += f"\n(launch_check: the app exited by itself with status {exited})\n"
    return text


def common_checks(result: Result, text: str) -> None:
    result.check(HANDOFF_HINT not in text, "no hand-off to a running copy: quit nogoji first")
    result.check(READY.search(text) is not None, "a `ready hotkey=…` line")
    result.check(PANIC.search(text) is None, "no `panic at` line")
    result.check("startup failed" not in text, "no `startup failed` line")
    result.check("(launch_check: the app exited by itself" not in text, "the app keeps running")
    result.check("data dir overridden by NOGOJI_DATA_DIR" in text, "the scratch data folder is used")
    result.check(LOGIN_ITEM_REWRITTEN not in text, f"no `{LOGIN_ITEM_REWRITTEN}` line (the real login item)")


def scenario_missing(scratch: Path, binary: Path) -> Result:
    result = Result("missing")
    data_dir = scratch / "data"
    data_dir.mkdir(mode=0o700)
    until = lambda t: FIRST_RUN_SUPPRESSED in t or LOAD_FAILED in t
    text = run_app(binary, data_dir, scratch / "app.log", until, READY_TIMEOUT_S)
    result.log = text
    common_checks(result, text)
    result.check(FILES_MISSING.search(text) is not None, "`onboarding: files missing assets=3 bytes=1649142384; …`")
    result.check(FIRST_RUN_SUPPRESSED in text, f"`{FIRST_RUN_SUPPRESSED}`")
    result.check("download: start" not in text, "no `download: start` line")
    result.check(LOAD_FAILED not in text, f"no `{LOAD_FAILED}` line")
    models = data_dir / "models"
    if models.is_dir() and not models.is_symlink():
        if not WINDOWS:
            mode = stat.S_IMODE(models.stat().st_mode)
            result.check(mode == 0o700, f"models folder is 0700 (it is {mode:o})")
        left = sorted(entry.name for entry in models.iterdir())
        result.check(left == [], f"models folder is empty (it has {left})")
    else:
        result.check(False, "a models folder was created")
    return result


def link_sources(models: Path, sources: tuple[Source, ...]) -> None:
    """Links the checked files in at their default names."""
    models.mkdir(mode=0o700)
    for source in sources:
        link = models / source.name
        try:
            link.symlink_to(source.path)
        except OSError:
            if not WINDOWS:
                raise
            # Windows allows symbolic links only in Developer Mode.
            try:
                os.link(source.path, link)
            except OSError as error:
                raise SystemExit(
                    f"FAIL: could not link {source.name} into the scratch folder ({error}). "
                    "Turn on Developer Mode (symbolic links), or keep the files on the same drive as %TEMP% (hard links)."
                ) from error


def scenario_present(scratch: Path, binary: Path, sources: tuple[Source, ...]) -> Result:
    """`sources` are checked already (check_sources)."""
    result = Result("present")
    data_dir = scratch / "data"
    data_dir.mkdir(mode=0o700)
    link_sources(data_dir / "models", sources)
    until = lambda t: MODELS_READY.search(t) is not None or LOAD_FAILED in t
    seen: list[BrowserLook] = []
    inspect = (lambda pid: seen.append(look_at_browser(pid))) if WINDOWS else None
    text = run_app(binary, data_dir, scratch / "app.log", until, ENGINE_TIMEOUT_S, inspect)
    result.log = text
    if WINDOWS:
        check_webview(result, seen[0] if seen else None)
    common_checks(result, text)
    result.check("onboarding:" not in text, "no `onboarding:` line")
    result.check(MODELS_READY.search(text) is not None, "`engine: models ready load_ms=…`")
    result.check(LOAD_FAILED not in text, f"no `{LOAD_FAILED}` line")
    result.check("dialog suppressed" not in text, "no suppressed dialog")
    result.check("download: start" not in text, "no `download: start` line")
    return result


@dataclass(frozen=True)
class BrowserLook:
    """What the look at the WebView2 browser process found: its command line
    (None when there is no such process), or that PowerShell did not answer."""

    command_line: str | None
    error: str | None = None


def look_at_browser(pid: int) -> BrowserLook:
    """Asks until the browser process shows, for up to BROWSER_APPEAR_S."""
    deadline = time.monotonic() + BROWSER_APPEAR_S
    while True:
        try:
            line = browser_command_line(pid)
        except subprocess.TimeoutExpired:
            return BrowserLook(None, error=f"PowerShell did not answer within {BROWSER_LOOK_TIMEOUT_S} s")
        except (OSError, subprocess.CalledProcessError) as error:
            detail = getattr(error, "stderr", None) or str(error)
            return BrowserLook(None, error=f"PowerShell failed: {detail.strip()[:300]}")
        if line is not None or time.monotonic() >= deadline:
            return BrowserLook(line)
        time.sleep(POLL_S)


def check_webview(result: Result, look: BrowserLook | None) -> None:
    """Windows: WebView2 started with every switch in BROWSER_ARGS, value
    included. `look` is None when the app was not looked at (it exited or
    never got ready; common_checks fails on that)."""
    switches = webview_switches(WEBVIEW_RS.read_text(encoding="utf-8"))
    result.check(bool(switches), f"switches found in {WEBVIEW_RS.relative_to(REPO)} BROWSER_ARGS")
    if look is None:
        return
    if look.error is not None:
        result.check(False, f"PowerShell answered when asked for the WebView2 browser process ({look.error})")
        return
    result.check(look.command_line is not None, "a WebView2 browser process (msedgewebview2.exe, a child of nogoji.exe)")
    if look.command_line is not None:
        missing = missing_switches(switches, look.command_line)
        result.check(
            not missing,
            f"the switches in {WEBVIEW_RS.relative_to(REPO).as_posix()} BROWSER_ARGS reached WebView2 "
            f"(missing: {', '.join(missing)}): check ui_windows::with_browser_args is used for every window",
        )


SCENARIOS = ("missing", "present")


def run_scenario(name: str, scenario: Callable[[Path], Result], keep: bool) -> Result:
    """Runs `scenario` on a fresh scratch folder, then removes the folder."""
    scratch = Path(tempfile.mkdtemp(prefix=f"nogoji-launch-check-{name}-")).resolve()
    if REAL_DATA_DIR.resolve() in (scratch, *scratch.parents):
        raise SystemExit(f"refusing: {scratch} is inside the real data folder")
    try:
        result = scenario(scratch)
    finally:
        if keep:
            print(f"  scratch kept: {scratch}")
        else:
            # Only the folder made above. rmtree unlinks the symlinks in it;
            # it never follows them to the files they point at.
            shutil.rmtree(scratch)
    return result


def report(result: Result) -> None:
    verdict = "PASS" if not result.failures else "FAIL"
    print(f"{verdict} {result.name}")
    for failure in result.failures:
        print(f"  expected: {failure}")
    lines = result.log.splitlines()
    shown = lines[-40:] if result.failures else [line for line in lines if any(key in line for key in SHOWN)]
    for line in shown:
        print(f"    {line}")


def report_sources(resolved: tuple[Resolved, ...]) -> int:
    """--check-sources: prints each file's path and origin; 0 if all pass."""
    for source in resolved:
        print(f"  {source.name}: {source.path or '-'} (from {source.origin})")
    _, problems = check_sources(resolved)
    if problems:
        print(sources_failure(problems))
        return 1
    print("PASS sources")
    return 0


def running_nogoji() -> bool:
    """True if a process named exactly `nogoji` runs. Read-only (pgrep -x;
    tasklist on Windows). Any status other than 0 (found) or 1 (none) is a
    failure."""
    if WINDOWS:
        listing = subprocess.run(
            ["tasklist", "/FI", "IMAGENAME eq nogoji.exe", "/FO", "CSV", "/NH"],
            capture_output=True,
            text=True,
            errors="replace",
        )
        if listing.returncode != 0:
            raise SystemExit(f"FAIL: tasklist exited with status {listing.returncode}")
        return '"nogoji.exe"' in listing.stdout.casefold()
    code = subprocess.run(["pgrep", "-x", "nogoji"], stdout=subprocess.DEVNULL).returncode
    if code not in (0, 1):
        raise SystemExit(f"FAIL: pgrep exited with status {code}")
    return code == 0


def installed_location(binary: Path) -> Path | None:
    """The installed folder that holds `binary` (resolved), if any. Compared
    without case (APFS and NTFS default), so it is wider than the app's own
    check."""
    target = str(binary).casefold()
    separator = os.sep
    for root in {path for root in INSTALLED_ROOTS for path in (root, root.resolve())}:
        if target.startswith(str(root).casefold().rstrip(separator) + separator):
            return root
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("scenarios", nargs="*", help=f"any of {', '.join(SCENARIOS)} (default: all)")
    parser.add_argument("--no-build", action="store_true", help="use the binary as it is")
    parser.add_argument("--keep", action="store_true", help="keep the scratch folders")
    parser.add_argument(
        "--binary",
        type=Path,
        default=DEFAULT_BINARY,
        help="the binary to launch (default: the debug binary); implies the build is skipped",
    )
    parser.add_argument(
        "--models-dir",
        type=Path,
        help=f"a folder with the three files at the app's default names (default: ${MODELS_DIR_ENV})",
    )
    parser.add_argument(
        "--system-dic",
        type=Path,
        help=f"system.dic for present; overrides the one in the models dir (default: ${SYSTEM_DIC_ENV})",
    )
    parser.add_argument(
        "--check-sources",
        action="store_true",
        help="find and check the files for present, print where each comes from, and exit (no build, no launch)",
    )
    args = parser.parse_args()
    unknown = [name for name in args.scenarios if name not in SCENARIOS]
    if unknown:
        parser.error(f"unknown scenario: {', '.join(unknown)}")
    if args.check_sources and args.scenarios:
        parser.error("--check-sources takes no scenario")
    resolved = resolve_sources(args.models_dir, args.system_dic, dict(os.environ), find_fallbacks(REPO))
    if args.check_sources:
        return report_sources(resolved)
    names = args.scenarios or list(SCENARIOS)
    sources: tuple[Source, ...] = ()
    if "present" in names:
        sources, problems = check_sources(resolved)
        if problems:
            print(sources_failure(problems))
            return 1
    binary = args.binary.resolve()
    is_default = binary == DEFAULT_BINARY.resolve()
    installed = installed_location(binary)
    if installed is not None:
        print(
            f"FAIL: refusing --binary inside {installed}. A release build there rewrites the real login item "
            f"({LOGIN_ITEM_PLACE}) when it is on. {BUILT_BINARY_HINT}"
        )
        return 1
    if is_default and not args.no_build:
        build()
    if not binary.is_file():
        hint = "build it, or drop --no-build" if is_default else "check the --binary path"
        print(f"FAIL: {binary} not found ({hint})")
        return 1
    if not is_default and running_nogoji():
        print("FAIL: nogoji is running. Quit nogoji first: a release build hands the launch to the running copy and exits.")
        return 1
    scenarios: dict[str, Callable[[Path], Result]] = {
        "missing": lambda scratch: scenario_missing(scratch, binary),
        "present": lambda scratch: scenario_present(scratch, binary, sources),
    }
    results = [run_scenario(name, scenarios[name], args.keep) for name in names]
    for result in results:
        report(result)
    return 0 if all(not result.failures for result in results) else 1


if __name__ == "__main__":
    sys.exit(main())
