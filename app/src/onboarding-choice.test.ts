// Run with `pnpm test`. Byte counts are the real assets' (download/assets.rs).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  accessibilityLine,
  cpuLine,
  currentFile,
  engineLine,
  nextPoll,
  noGpuLines,
  pageView,
  replaceLines,
  percent,
  sizeLines,
  sourceLines,
  statusIsStale,
  CANCELLED_LINE,
  DONE_LINE,
  GPU_OFF_LINE,
  LATER_NOTES,
  NO_GPU_LINE,
  RETRY_NOTE,
  RUNNING_LINE,
  BACKGROUND_POLL_MS,
  MAX_BACKOFF_MS,
  POLL_MS,
  keepsActionError,
  type PollFacts,
  type Progress,
  type Snapshot,
  type Status,
} from "./onboarding-choice.ts";
import { messageFor } from "./onboarding-messages.ts";

const DIR = "/Users/u/Library/Application Support/nogoji/models";
/** zenz + the proofreading model + the dictionary zip. */
const DOWNLOAD_BYTES = 73_871_936 + 1_498_332_544 + 76_937_904;
/** The downloads, the extracted dictionary, and the 256 MiB margin. */
const PEAK_BYTES = DOWNLOAD_BYTES + 202_236_003 + 268_435_456;

function status(extra: Partial<Status> = {}): Status {
  return {
    needed: true,
    assets: ["zenz", "proofread", "sudachi-dict"],
    download_bytes: DOWNLOAD_BYTES,
    peak_disk_bytes: PEAK_BYTES,
    replaces: [],
    models_dir: DIR,
    hotkey: "⌃⌥X",
    ...extra,
  };
}

function snapshot(extra: Partial<Snapshot> = {}): Snapshot {
  return {
    state: "not-started",
    asset: null,
    stage: null,
    asset_done: 0,
    asset_total: 0,
    overall_done: 0,
    overall_total: 0,
    error: null,
    ...extra,
  };
}

function progress(download: Partial<Snapshot>, engine: Progress["engine"] = { kind: "missing" }): Progress {
  return { download: snapshot(download), engine };
}

test("the consent part states the download size and the disk needed", () => {
  assert.deepEqual(sizeLines(status()), [
    "ダウンロードする量は約 1.6 GB です。",
    "ディスクの空きが約 2.2 GB 必要です。",
  ]);
});

test("the sources list only the files still to fetch", () => {
  assert.deepEqual(sourceLines(["zenz", "proofread", "sudachi-dict"]), [
    "Hugging Face: zenz-v3.2-small（作者: Miwa-Keita）",
    "Hugging Face: nogoji の修正用モデル",
    "GitHub: SudachiDict（作者: Works Applications）",
  ]);
  assert.deepEqual(sourceLines(["sudachi-dict"]), ["GitHub: SudachiDict（作者: Works Applications）"]);
});

test("files already there are named before they are replaced, one line each", () => {
  assert.deepEqual(replaceLines([]), []);
  assert.deepEqual(replaceLines(["zenz", "sudachi-dict"]), [
    "大きさが予定と違うファイルがあります。",
    "すでにある zenz-v3.2-small のモデルは、置き換えます。",
    "すでにある SudachiDict の辞書は、置き換えます。",
  ]);
  assert.deepEqual(replaceLines(["proofread"])[1], "すでにある nogoji の修正用モデルは、置き換えます。");
});

test("the bar never passes 100 and is 0 before the total is known", () => {
  assert.equal(percent(snapshot()), 0);
  assert.equal(percent(snapshot({ overall_done: 1, overall_total: 3 })), 33);
  assert.equal(percent(snapshot({ overall_done: 5, overall_total: 3 })), 100);
});

test("the current file names the file and the stage", () => {
  assert.equal(currentFile(snapshot()), "");
  assert.equal(
    currentFile(snapshot({ asset: "proofread", stage: "downloading" })),
    "いまのファイル: nogoji の修正用モデル（ダウンロード中）",
  );
  assert.equal(
    currentFile(snapshot({ asset: "sudachi-dict", stage: "extracting" })),
    "いまのファイル: SudachiDict（取り出し中）",
  );
});

test("before the button nothing downloads: consent with 「ダウンロードする」 and 「あとで」", () => {
  const view = pageView(status(), progress({}), "mac");
  assert.equal(view.phase, "consent");
  assert.deepEqual(view.buttons, { download: true, cancel: false, retry: false, later: true, close: false });
  assert.equal(view.accessibility, false);
  assert.equal(view.bar, null);
});

test("while running: one bar, the current file, 「中止」, and the accessibility part", () => {
  const view = pageView(
    status(),
    progress({ state: "running", asset: "zenz", stage: "downloading", overall_done: 50, overall_total: 200 }),
    "mac",
  );
  assert.equal(view.phase, "running");
  assert.deepEqual(view.bar, { percent: 25, file: "いまのファイル: zenz-v3.2-small（ダウンロード中）" });
  assert.equal(view.lines[0], RUNNING_LINE);
  assert.equal(view.buttons.cancel, true);
  assert.equal(view.buttons.download, false);
  assert.equal(view.accessibility, true);
});

test("a failure shows its message and 「もう一度」, keeping the finished files", () => {
  const view = pageView(
    status({ assets: ["proofread"], download_bytes: 1_498_332_544 }),
    progress({ state: "failed", error: { kind: "network", cause: "timeout" } }),
    "mac",
  );
  assert.equal(view.phase, "stopped");
  assert.equal(view.error, messageFor({ kind: "network", cause: "timeout" }, DIR, "mac"));
  assert.deepEqual(view.lines, [RETRY_NOTE, "残りは約 1.5 GB です。"]);
  assert.equal(view.buttons.retry, true);
  assert.equal(view.buttons.later, true);
});

test("after 「中止」 the page says so, with 「もう一度」 and no error", () => {
  const view = pageView(status(), progress({ state: "cancelled" }), "mac");
  assert.equal(view.lines[0], CANCELLED_LINE);
  assert.equal(view.error, null);
  assert.equal(view.buttons.retry, true);
});

test("a finished job while files are still missing offers the download again", () => {
  const view = pageView(status(), progress({ state: "done" }, { kind: "missing" }), "mac");
  assert.equal(view.phase, "consent");
  assert.equal(view.buttons.download, true);
});

test("when done the engine's state is shown with 「閉じる」", () => {
  const loading = pageView(status({ needed: false }), progress({ state: "done" }, { kind: "loading" }), "mac");
  assert.equal(loading.phase, "done");
  assert.deepEqual(loading.lines, [DONE_LINE, "モデルを読み込んでいます…"]);
  assert.deepEqual(loading.buttons, { download: false, cancel: false, retry: false, later: false, close: true });
  const ready = pageView(status({ needed: false }), progress({ state: "done" }, { kind: "ready" }), "mac");
  assert.equal(ready.lines[1], "準備できました。文章を選んで ⌃⌥X を押すと、修正できます。");
});

test("the engine lines cover every status", () => {
  assert.equal(engineLine({ kind: "missing" }, "⌃⌥X"), "モデルを読み込む準備をしています…");
  assert.equal(engineLine({ kind: "loading" }, "⌃⌥X"), "モデルを読み込んでいます…");
  assert.equal(engineLine({ kind: "failed", message: "理由" }, "⌃⌥X"), "モデルを読み込めませんでした。\n理由");
  assert.ok(engineLine({ kind: "broken" }, "⌃⌥X").includes("再起動"));
  assert.equal(engineLine({ kind: "stopped" }, "⌃⌥X"), "nogoji を終了しています。");
});

test("models ready on the CPU: the done part says a correction takes seconds", () => {
  const ready = progress({ state: "done" }, { kind: "ready" });
  const cpu = pageView(status({ needed: false }), { ...ready, cpu_only: true }, "windows");
  assert.deepEqual(cpu.lines, [DONE_LINE, "準備できました。文章を選んで ⌃⌥X を押すと、修正できます。", NO_GPU_LINE]);
  assert.equal(NO_GPU_LINE, "GPU が見つからないため、文章の修正に数秒かかります。");
  // With a GPU, or when the field is absent (macOS never sets it), nothing.
  for (const view of [
    pageView(status({ needed: false }), { ...ready, cpu_only: false }, "windows"),
    pageView(status({ needed: false }), ready, "mac"),
  ]) {
    assert.equal(view.lines.includes(NO_GPU_LINE), false);
  }
  // Only once the models are ready: before that it is not known.
  assert.deepEqual(noGpuLines({ ...progress({ state: "done" }, { kind: "loading" }), cpu_only: true }), []);
});

test("GPU turned off in config.toml: the CPU line says so, not that no GPU was found", () => {
  assert.equal(GPU_OFF_LINE, "設定ファイルで GPU を使わないようにしているため、文章の修正に数秒かかります。");
  assert.equal(cpuLine({ cpu_only: true, gpu_off_in_config: true }), GPU_OFF_LINE);
  assert.equal(cpuLine({ cpu_only: true, gpu_off_in_config: false }), NO_GPU_LINE);
  // Older payloads without the field: today's text.
  assert.equal(cpuLine({ cpu_only: true }), NO_GPU_LINE);
  // Not on the CPU (or not known yet): no line, whatever the other field says.
  assert.equal(cpuLine({ cpu_only: false, gpu_off_in_config: true }), null);
  assert.equal(cpuLine({}), null);

  const ready = progress({ state: "done" }, { kind: "ready" });
  for (const os of ["mac", "windows"] as const) {
    const view = pageView(status({ needed: false }), { ...ready, cpu_only: true, gpu_off_in_config: true }, os);
    assert.deepEqual(view.lines, [DONE_LINE, "準備できました。文章を選んで ⌃⌥X を押すと、修正できます。", GPU_OFF_LINE]);
  }
  assert.deepEqual(
    noGpuLines({ ...progress({ state: "done" }, { kind: "loading" }), cpu_only: true, gpu_off_in_config: true }),
    [],
  );
});

test("Windows never shows the accessibility part, in any phase", () => {
  const running = progress({ state: "running", asset: "zenz", stage: "downloading", overall_done: 1, overall_total: 2 });
  const views = [
    pageView(status(), progress({}), "windows"),
    pageView(status(), running, "windows"),
    pageView(status(), progress({ state: "cancelled" }), "windows"),
    pageView(status({ needed: false }), progress({ state: "done" }, { kind: "ready" }), "windows"),
  ];
  assert.deepEqual(
    views.map((view) => view.accessibility),
    [false, false, false, false],
  );
  // Everything else is the same as on macOS.
  assert.deepEqual({ ...views[1], accessibility: true }, pageView(status(), running, "mac"));
});

test("the accessibility status reads 許可されています or まだ", () => {
  assert.equal(accessibilityLine(true), "いまの状態: 許可されています");
  assert.equal(accessibilityLine(false), "いまの状態: まだ許可されていません");
  assert.equal(accessibilityLine(null), "いまの状態: 確かめられませんでした");
});

test("the sizes are asked for again when a download stops", () => {
  assert.equal(statusIsStale("running", "failed"), true);
  assert.equal(statusIsStale("running", "cancelled"), true);
  assert.equal(statusIsStale("running", "running"), false);
  assert.equal(statusIsStale(null, "not-started"), false);
});

function facts(extra: Partial<PollFacts> = {}): PollFacts {
  return { phase: "running", visible: true, focused: true, settled: false, trusted: false, failures: 0, ...extra };
}

test("polling goes on while a download runs", () => {
  assert.deepEqual(nextPoll(facts()), { kind: "wait", ms: POLL_MS });
  assert.deepEqual(nextPoll(facts({ phase: "stopped" })), { kind: "wait", ms: POLL_MS });
});

test("polling stops while the window is hidden", () => {
  assert.deepEqual(nextPoll(facts({ visible: false })), { kind: "stop" });
  assert.deepEqual(nextPoll(facts({ visible: false, failures: 3 })), { kind: "stop" });
});

test("polling slows down, but goes on, while another app is in front", () => {
  assert.deepEqual(nextPoll(facts({ focused: false })), { kind: "wait", ms: BACKGROUND_POLL_MS });
  assert.deepEqual(nextPoll(facts({ phase: "done", focused: false, settled: false, trusted: true })), {
    kind: "wait",
    ms: BACKGROUND_POLL_MS,
  });
  assert.equal(BACKGROUND_POLL_MS, 2_000);
});

test("polling stops on the consent part, where nothing changes by itself", () => {
  assert.deepEqual(nextPoll(facts({ phase: "consent" })), { kind: "stop" });
});

test("polling stops once done, the worker settled and the permission granted", () => {
  assert.deepEqual(nextPoll(facts({ phase: "done", settled: true, trusted: true })), { kind: "stop" });
  assert.deepEqual(nextPoll(facts({ phase: "done", settled: false, trusted: true })), { kind: "wait", ms: POLL_MS });
  assert.deepEqual(nextPoll(facts({ phase: "done", settled: true, trusted: false })), { kind: "wait", ms: POLL_MS });
  assert.deepEqual(nextPoll(facts({ phase: "done", settled: true, trusted: null })), { kind: "wait", ms: POLL_MS });
});

test("failed rounds back off, up to a limit", () => {
  assert.deepEqual(nextPoll(facts({ phase: null, failures: 1 })), { kind: "wait", ms: 1_000 });
  assert.deepEqual(nextPoll(facts({ phase: null, failures: 2 })), { kind: "wait", ms: 2_000 });
  assert.deepEqual(nextPoll(facts({ phase: null, failures: 10 })), { kind: "wait", ms: MAX_BACKOFF_MS });
});

test("a refusal stays until the download's state changes", () => {
  assert.equal(keepsActionError(null, "running"), true);
  assert.equal(keepsActionError("running", "running"), true);
  assert.equal(keepsActionError("not-started", "not-started"), true);
  for (const now of ["done", "failed", "cancelled"] as const) {
    assert.equal(keepsActionError("running", now), false, now);
  }
  assert.equal(keepsActionError("not-started", "running"), false);
});

test("「あとで」 says where the tray icon is on each OS", () => {
  assert.equal(
    LATER_NOTES.mac,
    "あとでダウンロードするときは、メニューバーのアイコンから「モデルをダウンロード…」を選びます。",
  );
  assert.equal(
    LATER_NOTES.windows,
    "あとでダウンロードするときは、タスクバーの右下（通知領域）の nogoji のアイコンから「モデルをダウンロード…」を選びます。",
  );
});
