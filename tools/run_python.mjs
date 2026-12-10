// Runs a Python script with the first Python 3 that really works, on macOS and Windows.
//
//     node tools/run_python.mjs <script.py> [args...]
//
// Tries `python3`, then `py -3` (the Windows launcher), then `python`. A
// candidate counts only if it runs and reports Python 3.9 or newer: on
// Windows `python3` may be a shim that does not run, and `python` may be
// the Microsoft Store stub. Exits with the script's exit code. No packages.

import { spawnSync } from "node:child_process";

const CANDIDATES = [["python3"], ["py", "-3"], ["python"]];
const MIN_VERSION = [3, 9];
const PROBE = "import sys; print('%d.%d' % sys.version_info[:2])";
const PROBE_TIMEOUT_MS = 10_000;

// Why a candidate cannot be used, or null when it can.
function problem([command, ...prefix]) {
  const probe = spawnSync(command, [...prefix, "-c", PROBE], {
    stdio: ["ignore", "pipe", "ignore"],
    encoding: "utf8",
    timeout: PROBE_TIMEOUT_MS,
  });
  if (probe.error?.code === "ENOENT") return "not found";
  if (probe.error?.code === "ETIMEDOUT") return `timed out after ${PROBE_TIMEOUT_MS / 1000} s`;
  if (probe.error !== undefined) return `cannot start (${probe.error.code ?? probe.error.message})`;
  if (probe.status !== 0) return `exited with code ${probe.status ?? `signal ${probe.signal}`}`;
  const version = probe.stdout.trim();
  const [major, minor] = version.split(".").map(Number);
  if (Number.isNaN(major) || Number.isNaN(minor)) return `unreadable version (${version})`;
  const tooOld = major < MIN_VERSION[0] || (major === MIN_VERSION[0] && minor < MIN_VERSION[1]);
  return tooOld ? `too old (${version})` : null;
}

const args = process.argv.slice(2);
if (args.length === 0) {
  console.error("usage: node tools/run_python.mjs <script.py> [args...]");
  process.exit(2);
}
const failures = [];
const python = CANDIDATES.find((candidate) => {
  const why = problem(candidate);
  if (why !== null) failures.push(`  ${candidate.join(" ")}: ${why}`);
  return why === null;
});
if (python === undefined) {
  console.error(`error: no working Python ${MIN_VERSION.join(".")}+ found:\n${failures.join("\n")}`);
  console.error(
    "Node cannot start .bat/.cmd shims (such as pyenv-win's) without a shell; " +
      "a real python.exe or py.exe on PATH is needed.",
  );
  process.exit(1);
}
const [command, ...prefix] = python;
const run = spawnSync(command, [...prefix, ...args], { stdio: "inherit" });
if (run.error !== undefined) {
  console.error(`error: cannot run ${python.join(" ")}: ${run.error.message}`);
  process.exit(1);
}
process.exit(run.status ?? 1);
