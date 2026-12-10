// What the first-run window 「nogoji の準備」 shows. Pure: runs under
// node --test. Rust owns the download (onboarding/ and download/); this page
// only asks for its state and turns it into Japanese text and buttons.

import { gb, messageFor, type DownloadError } from "./onboarding-messages.ts";
import { needsInputPermission, type Os } from "./os.ts";

/** Mirrors `download::assets::AssetId`. */
export type AssetId = "zenz" | "proofread" | "sudachi-dict";
/** Mirrors `download::progress::JobState`. */
export type JobState = "not-started" | "running" | "done" | "failed" | "cancelled";
/** Mirrors `download::progress::Stage`. */
export type Stage = "downloading" | "extracting";
/** Mirrors `download::progress::Snapshot`. */
export interface Snapshot {
  state: JobState;
  asset: AssetId | null;
  stage: Stage | null;
  asset_done: number;
  asset_total: number;
  overall_done: number;
  overall_total: number;
  error: DownloadError | null;
}

/** Mirrors `engine_state::EngineStatus`. */
export type EngineStatus =
  | { kind: "missing" }
  | { kind: "loading" }
  | { kind: "ready" }
  | { kind: "failed"; message: string }
  | { kind: "broken" }
  | { kind: "stopped" };

/** Mirrors `onboarding::commands::Status`. */
export interface Status {
  needed: boolean;
  assets: AssetId[];
  download_bytes: number;
  peak_disk_bytes: number;
  /** Files to fetch that replace a file already there (of the wrong size). */
  replaces: AssetId[];
  models_dir: string;
  hotkey: string;
}

/** Mirrors `onboarding::commands::Progress`. */
export interface Progress {
  download: Snapshot;
  engine: EngineStatus;
  /** The models run on the CPU: no GPU was found (Windows only), or config.toml turned it off. Absent counts as false. */
  cpu_only?: boolean;
  /** With `cpu_only`: the reason is `gpu_enabled = false` in config.toml. Absent counts as false. */
  gpu_off_in_config?: boolean;
}

/** Short names, for the progress line. */
export const ASSET_NAMES: Record<AssetId, string> = {
  zenz: "zenz-v3.2-small",
  proofread: "nogoji の修正用モデル",
  "sudachi-dict": "SudachiDict",
};

/** Where each file comes from, for the consent part. */
export const SOURCES: Record<AssetId, string> = {
  zenz: "Hugging Face: zenz-v3.2-small（作者: Miwa-Keita）",
  proofread: "Hugging Face: nogoji の修正用モデル",
  "sudachi-dict": "GitHub: SudachiDict（作者: Works Applications）",
};

export const INTRO = [
  "nogoji が文章を修正するには、モデルと辞書のファイルが必要です。",
  "はじめに 1 回だけダウンロードします。",
];
export const SOURCES_LEAD = "ダウンロード元は次のとおりです。";
export const NETWORK_NOTE = "nogoji がネットワークを使うのは、このダウンロードのときだけです。";
export const NOTHING_UNTIL_PRESSED = "「ダウンロードする」を押すまで、何もダウンロードしません。";
/** Where the tray icon is: the menu bar on macOS, the taskbar on Windows. */
export const LATER_NOTES: Readonly<Record<Os, string>> = {
  mac: "あとでダウンロードするときは、メニューバーのアイコンから「モデルをダウンロード…」を選びます。",
  windows:
    "あとでダウンロードするときは、タスクバーの右下（通知領域）の nogoji のアイコンから「モデルをダウンロード…」を選びます。",
};

/** The size lines of the consent part. */
export function sizeLines(status: Status): string[] {
  return [
    `ダウンロードする量は約 ${gb(status.download_bytes)} GB です。`,
    `ディスクの空きが約 ${gb(status.peak_disk_bytes, "ceil")} GB 必要です。`,
  ];
}

export function sourceLines(assets: AssetId[]): string[] {
  return assets.map((id) => SOURCES[id]);
}

/** One line per file that is there already and will be replaced. */
export const REPLACES: Record<AssetId, string> = {
  zenz: "すでにある zenz-v3.2-small のモデルは、置き換えます。",
  proofread: "すでにある nogoji の修正用モデルは、置き換えます。",
  "sudachi-dict": "すでにある SudachiDict の辞書は、置き換えます。",
};
export const REPLACES_LEAD = "大きさが予定と違うファイルがあります。";

/** Said in the consent part, before anything is replaced; empty when nothing is. */
export function replaceLines(replaces: AssetId[]): string[] {
  return replaces.length === 0 ? [] : [REPLACES_LEAD, ...replaces.map((id) => REPLACES[id])];
}

/** 0–100, never more; 0 while the total is not known. */
export function percent(snapshot: Snapshot): number {
  if (snapshot.overall_total <= 0) {
    return 0;
  }
  return Math.min(100, Math.floor((snapshot.overall_done * 100) / snapshot.overall_total));
}

/** e.g. "いまのファイル: nogoji の修正用モデル（ダウンロード中）"; empty before the first file. */
export function currentFile(snapshot: Snapshot): string {
  if (snapshot.asset === null) {
    return "";
  }
  const stage = snapshot.stage === "extracting" ? "取り出し中" : "ダウンロード中";
  return `いまのファイル: ${ASSET_NAMES[snapshot.asset]}（${stage}）`;
}

export function engineLine(engine: EngineStatus, hotkey: string): string {
  switch (engine.kind) {
    case "missing":
      return "モデルを読み込む準備をしています…";
    case "loading":
      return "モデルを読み込んでいます…";
    case "ready":
      return `準備できました。文章を選んで ${hotkey} を押すと、修正できます。`;
    case "failed":
      return `モデルを読み込めませんでした。\n${engine.message}`;
    case "broken":
      return "内部エラーが起きました。nogoji を再起動してください。";
    case "stopped":
      return "nogoji を終了しています。";
    default:
      return "";
  }
}

/** Q129: without a GPU the models run on the CPU, and a correction is slow. */
export const NO_GPU_LINE = "GPU が見つからないため、文章の修正に数秒かかります。";

/** The same, when config.toml says `gpu_enabled = false` (any OS). */
export const GPU_OFF_LINE = "設定ファイルで GPU を使わないようにしているため、文章の修正に数秒かかります。";

/** Why the models run on the CPU, as sent by Rust (both windows). */
export interface CpuFields {
  cpu_only?: boolean;
  gpu_off_in_config?: boolean;
}

/** The line that says a correction is slow, with its reason; null when the models are not on the CPU. */
export function cpuLine(fields: CpuFields): string | null {
  if (fields.cpu_only !== true) {
    return null;
  }
  return fields.gpu_off_in_config === true ? GPU_OFF_LINE : NO_GPU_LINE;
}

/** The CPU line once the models are ready on the CPU; none otherwise. */
export function noGpuLines(progress: Progress): string[] {
  const line = progress.engine.kind === "ready" ? cpuLine(progress) : null;
  return line === null ? [] : [line];
}

export const ACCESSIBILITY_LINES = [
  "nogoji には、アクセシビリティの許可が必要です。",
  "選んだ文章をコピーして、修正した文章を貼り付けるためです。",
  "下のボタンで、システム設定を開きます。",
  "「アクセシビリティ」の一覧で、nogoji をオンにしてください。",
  "オンにしても修正できないときは、nogoji を起動し直してください。",
  "一覧の nogoji がオンなのに、下の「いまの状態」が許可されていないままのときは、「-」で一覧から消し、「+」で「アプリケーション」フォルダの nogoji を足し直してください。",
];

/** `null`: the state could not be read. */
export function accessibilityLine(trusted: boolean | null): string {
  if (trusted === null) {
    return "いまの状態: 確かめられませんでした";
  }
  return trusted ? "いまの状態: 許可されています" : "いまの状態: まだ許可されていません";
}

export const RUNNING_LINE = "ダウンロードしています…";
export const RUNNING_NOTE = "このウィンドウを閉じても、ダウンロードは続きます。";
export const CANCELLED_LINE = "ダウンロードを中止しました。";
export const RETRY_NOTE = "「もう一度」を押すと、残りだけをダウンロードします。終わったファイルはそのまま使います。";
export const DONE_LINE = "ダウンロードが終わりました。";

export type Phase = "consent" | "running" | "stopped" | "done";

export interface Buttons {
  download: boolean;
  cancel: boolean;
  retry: boolean;
  /** 「あとで」: hides the window. */
  later: boolean;
  /** 「閉じる」: hides the window (while running, or when done). */
  close: boolean;
}

export interface PageView {
  phase: Phase;
  /** Lines of the progress part: what is happening, notes. */
  lines: string[];
  /** The bar and the current file; null when no bar is shown. */
  bar: { percent: number; file: string } | null;
  error: string | null;
  buttons: Buttons;
  /**
   * Part 2 (Accessibility): shown once a download has been started, on an
   * OS that has the permission (never on Windows).
   */
  accessibility: boolean;
}

const NO_BUTTONS: Buttons = { download: false, cancel: false, retry: false, later: false, close: false };

function remainingLine(status: Status): string[] {
  return status.needed && status.download_bytes > 0 ? [`残りは約 ${gb(status.download_bytes)} GB です。`] : [];
}

/** What the page shows for the last status and progress it got. */
export function pageView(status: Status, progress: Progress, os: Os): PageView {
  const download = progress.download;
  const base = { bar: null, error: null, accessibility: needsInputPermission(os) };
  // Done only once the worker has been started (Rust shows a finished job
  // with files still missing as not started, and so does this page).
  if (progress.engine.kind !== "missing" || !status.needed) {
    return {
      ...base,
      phase: "done",
      lines: [DONE_LINE, engineLine(progress.engine, status.hotkey), ...noGpuLines(progress)],
      buttons: { ...NO_BUTTONS, close: true },
    };
  }
  switch (download.state) {
    case "running":
      return {
        ...base,
        phase: "running",
        lines: [RUNNING_LINE, RUNNING_NOTE],
        bar: { percent: percent(download), file: currentFile(download) },
        buttons: { ...NO_BUTTONS, cancel: true, close: true },
      };
    case "failed":
    case "cancelled":
      return {
        ...base,
        phase: "stopped",
        lines: [...(download.state === "cancelled" ? [CANCELLED_LINE] : []), RETRY_NOTE, ...remainingLine(status)],
        error: download.state === "failed" ? messageFor(download.error, status.models_dir, os) : null,
        buttons: { ...NO_BUTTONS, retry: true, later: true },
      };
    default:
      return {
        ...base,
        phase: "consent",
        lines: [],
        accessibility: false,
        buttons: { ...NO_BUTTONS, download: true, later: true },
      };
  }
}

/** Whether the worker has settled (nothing left to watch on its side). */
export function engineSettled(engine: EngineStatus): boolean {
  return engine.kind !== "missing" && engine.kind !== "loading";
}

/** While the window has the keyboard. */
export const POLL_MS = 500;
/** While it is on screen behind another app's window. */
export const BACKGROUND_POLL_MS = 2_000;
export const MAX_BACKOFF_MS = 8_000;

/** What the polling loop knows after one round. */
export interface PollFacts {
  /** The phase shown; null when the round failed. */
  phase: Phase | null;
  /** The window is on screen (polling stops while it is hidden). */
  visible: boolean;
  /** It has the keyboard (polls faster). */
  focused: boolean;
  /** The worker has settled (see `engineSettled`). */
  settled: boolean;
  /** The Accessibility permission, null when unknown. */
  trusted: boolean | null;
  /** Failed rounds in a row. */
  failures: number;
}

export type NextPoll = { kind: "stop" } | { kind: "wait"; ms: number };

/**
 * When to poll again. Stops while hidden, on the consent part (nothing
 * changes there by itself), and once everything is finished: done, the
 * worker settled and the permission granted. Slower while another app is
 * in front; backs off after failures.
 */
export function nextPoll(facts: PollFacts): NextPoll {
  if (!facts.visible) {
    return { kind: "stop" };
  }
  if (facts.failures > 0) {
    return { kind: "wait", ms: Math.min(POLL_MS * 2 ** facts.failures, MAX_BACKOFF_MS) };
  }
  if (facts.phase === "consent") {
    return { kind: "stop" };
  }
  if (facts.phase === "done" && facts.settled && facts.trusted === true) {
    return { kind: "stop" };
  }
  return { kind: "wait", ms: facts.focused ? POLL_MS : BACKGROUND_POLL_MS };
}

/**
 * A refusal from a button (e.g. 「ダウンロードはもう始まっています。」)
 * stays until the next press, or until the download's state changes: it
 * must not outlive the run it was about.
 */
export function keepsActionError(before: JobState | null, now: JobState): boolean {
  return before === null || before === now;
}

/** The status (sizes left) is asked for again whenever a download stops. */
export function statusIsStale(before: JobState | null, now: JobState): boolean {
  return before === "running" && now !== "running";
}
