// The first-run window 「nogoji の準備」. Rust runs the download; this page
// only calls the onboarding_* commands (it fetches nothing itself) and polls
// the progress and the Accessibility permission. What is shown is decided
// in onboarding-choice.ts.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, requireElement } from "./ipc";
import { closesWindow } from "./licenses-choice";
import {
  ACCESSIBILITY_LINES,
  INTRO,
  LATER_NOTES,
  NETWORK_NOTE,
  NOTHING_UNTIL_PRESSED,
  SOURCES_LEAD,
  accessibilityLine,
  engineSettled,
  keepsActionError,
  nextPoll,
  pageView,
  replaceLines,
  sizeLines,
  sourceLines,
  statusIsStale,
  type JobState,
  type PageView,
  type Phase,
  type Progress,
  type Status,
} from "./onboarding-choice";
import { clipboardHistoryLines, needsInputPermission, osFrom } from "./os";
import { messageFor } from "./onboarding-messages";
import { settle } from "./outcome";

/** The permission is read on every second round (once a second). */
const ACCESSIBILITY_EVERY = 2;
const OS = osFrom(navigator.userAgent);

const el = {
  consent: requireElement<HTMLElement>("consent"),
  intro: requireElement<HTMLUListElement>("consent-intro"),
  sizes: requireElement<HTMLUListElement>("consent-sizes"),
  replaces: requireElement<HTMLUListElement>("consent-replaces"),
  sourcesLead: requireElement<HTMLElement>("sources-lead"),
  sources: requireElement<HTMLUListElement>("sources"),
  notes: requireElement<HTMLUListElement>("consent-notes"),
  stateLines: requireElement<HTMLUListElement>("state-lines"),
  barBlock: requireElement<HTMLElement>("bar-block"),
  bar: requireElement<HTMLProgressElement>("bar"),
  barText: requireElement<HTMLElement>("bar-text"),
  error: requireElement<HTMLElement>("error"),
  download: requireElement<HTMLButtonElement>("download"),
  retry: requireElement<HTMLButtonElement>("retry"),
  cancel: requireElement<HTMLButtonElement>("cancel"),
  later: requireElement<HTMLButtonElement>("later"),
  close: requireElement<HTMLButtonElement>("close"),
  laterNote: requireElement<HTMLElement>("later-note"),
  accessibility: requireElement<HTMLElement>("accessibility"),
  accessibilityLines: requireElement<HTMLUListElement>("accessibility-lines"),
  openAccessibility: requireElement<HTMLButtonElement>("open-accessibility"),
  accessibilityState: requireElement<HTMLElement>("accessibility-state"),
  accessibilityError: requireElement<HTMLElement>("accessibility-error"),
  clipboardHistory: requireElement<HTMLElement>("clipboard-history"),
  clipboardHistoryLines: requireElement<HTMLUListElement>("clipboard-history-lines"),
};

let status: Status | null = null;
let lastState: JobState | null = null;
let lastView: PageView | null = null;
/**
 * A refused start or cancel; cleared by the next button press, or when the
 * download's state changes (`keepsActionError`).
 */
let actionError: string | null = null;
/** A failed poll or status; cleared by the next one that works. */
let pollError: string | null = null;
let failures = 0;
/** Already true where the OS has no such permission (Windows). */
let trusted: boolean | null = needsInputPermission(OS) ? null : true;
let rounds = 0;
/** False while the window is hidden: no polling. */
let visible = !document.hidden;
/** False while another app is in front: slower polling. */
let focused = document.hasFocus();
/**
 * Bumped by every (re)start and stop. A round carries the number it began
 * with and drops its answer when that is no longer current, so an old reply
 * (e.g. a consent page from before 「ダウンロードする」) cannot stop or
 * overwrite a newer round.
 */
let generation = 0;
let timer: number | undefined;

function fillLines(list: HTMLUListElement, lines: string[]): void {
  list.replaceChildren(
    ...lines.map((line) => {
      const item = document.createElement("li");
      item.textContent = line;
      return item;
    }),
  );
}

function showText(element: HTMLElement, text: string | null): void {
  element.hidden = text === null || text === "";
  element.textContent = text ?? "";
}

function modelsDir(): string {
  return status?.models_dir ?? "";
}

function renderStatus(current: Status): void {
  fillLines(el.sizes, sizeLines(current));
  fillLines(el.replaces, replaceLines(current.replaces));
  el.replaces.hidden = current.replaces.length === 0;
  fillLines(el.sources, sourceLines(current.assets));
}

function renderErrors(): void {
  const errors = [lastView?.error ?? null, actionError, pollError].filter(
    (text): text is string => text !== null,
  );
  showText(el.error, errors.length === 0 ? null : errors.join("\n"));
}

function render(view: PageView): void {
  lastView = view;
  el.consent.hidden = view.phase !== "consent";
  fillLines(el.stateLines, view.lines);
  el.barBlock.hidden = view.bar === null;
  el.bar.value = view.bar?.percent ?? 0;
  el.barText.textContent = view.bar === null ? "" : `${view.bar.percent}%　${view.bar.file}`;
  el.download.hidden = !view.buttons.download;
  el.retry.hidden = !view.buttons.retry;
  el.cancel.hidden = !view.buttons.cancel;
  el.later.hidden = !view.buttons.later;
  el.close.hidden = !view.buttons.close;
  showText(el.laterNote, view.buttons.later ? LATER_NOTES[OS] : null);
  el.accessibility.hidden = !view.accessibility;
  renderErrors();
}

/**
 * Asks for the sizes. Dropped when `round` is no longer current, so a
 * stale answer never overwrites a newer one. False when it failed.
 */
async function loadStatus(round: number): Promise<boolean> {
  const result = await settle(() => invoke<Status>(COMMAND.onboardingStatus));
  if (round !== generation) {
    return true;
  }
  if (!result.ok) {
    pollError = messageFor(result.error, modelsDir(), OS);
    renderErrors();
    return false;
  }
  status = result.value;
  pollError = null;
  renderStatus(status);
  return true;
}

async function readAccessibility(): Promise<void> {
  if (!needsInputPermission(OS)) {
    // Nothing to allow (Windows): never ask.
    return;
  }
  const result = await settle(() => invoke<boolean>(COMMAND.onboardingAccessibility));
  trusted = result.ok ? result.value : null;
  el.accessibilityState.textContent = accessibilityLine(trusted);
}

/** What one round saw; null when it failed or its answer is stale. */
interface Seen {
  phase: Phase;
  settled: boolean;
}

/** A failed round: counts toward the backoff and shows why. */
function failed(error: unknown): null {
  failures += 1;
  pollError = messageFor(error, modelsDir(), OS);
  renderErrors();
  return null;
}

/**
 * Asks for the progress (and the sizes when `withStatus`, or when a
 * download has just stopped) and renders it, unless `round` is stale by
 * then.
 */
async function poll(round: number, withStatus: boolean): Promise<Seen | null> {
  const result = await settle(() => invoke<Progress>(COMMAND.onboardingProgress));
  if (round !== generation) {
    return null;
  }
  if (!result.ok) {
    return failed(result.error);
  }
  const state = result.value.download.state;
  if (withStatus || status === null || statusIsStale(lastState, state)) {
    if (!(await loadStatus(round))) {
      failures += 1;
      return null;
    }
  }
  if (round !== generation || status === null) {
    return null;
  }
  failures = 0;
  pollError = null;
  if (!keepsActionError(lastState, state)) {
    actionError = null;
  }
  lastState = state;
  const view = pageView(status, result.value, OS);
  render(view);
  return { phase: view.phase, settled: engineSettled(result.value.engine) };
}

/** One round, then the next one as `nextPoll` decides. */
async function pollRound(round: number, withStatus = false): Promise<void> {
  const seen = await poll(round, withStatus);
  if (seen !== null && seen.phase !== "consent" && rounds % ACCESSIBILITY_EVERY === 0) {
    await readAccessibility();
  }
  rounds += 1;
  if (round !== generation) {
    return;
  }
  const next = nextPoll({
    phase: seen?.phase ?? null,
    visible,
    focused,
    settled: seen?.settled ?? false,
    trusted,
    failures,
  });
  if (next.kind === "wait") {
    timer = window.setTimeout(() => void pollRound(round), next.ms);
  }
}

function stopPolling(): void {
  generation += 1;
  window.clearTimeout(timer);
}

/** `withStatus`: ask for the sizes too (the files may have changed). */
function restartPolling(withStatus = false): void {
  stopPolling();
  void pollRound(generation, withStatus);
}

/** Runs a button's command; a refusal is shown until the next press. */
async function press(button: HTMLButtonElement, command: string): Promise<void> {
  actionError = null;
  button.disabled = true;
  const result = await settle(() => invoke<unknown>(command));
  button.disabled = false;
  if (!result.ok) {
    actionError = messageFor(result.error, modelsDir(), OS);
  }
  restartPolling();
}

async function closeWindow(): Promise<void> {
  visible = false;
  stopPolling();
  const result = await settle(() => invoke<void>(COMMAND.onboardingClose));
  if (!result.ok) {
    // Still on screen: say why, and keep it up to date.
    visible = true;
    actionError = messageFor(result.error, modelsDir(), OS);
    restartPolling();
  }
}

async function openAccessibility(): Promise<void> {
  showText(el.accessibilityError, null);
  const result = await settle(() => invoke<void>(COMMAND.onboardingOpenAccessibility));
  if (!result.ok) {
    showText(el.accessibilityError, messageFor(result.error, modelsDir(), OS));
  }
}

/**
 * Shown again (menu, hotkey: `window::open` shows the window and gives it
 * focus) or back from another app. Both the page's `visibilitychange` and
 * `focus` lead here, so a show after a Rust-side `hide()` restarts polling
 * even if one of the two does not fire.
 */
function becameVisible(): void {
  const wasPolling = visible;
  visible = true;
  focused = document.hasFocus();
  // The files on disk may have changed meanwhile: ask for the sizes again
  // (unless a download runs: then they change only when it stops).
  restartPolling(!wasPolling || lastState !== "running");
}

function becameHidden(): void {
  visible = false;
  stopPolling();
}

fillLines(el.intro, INTRO);
showText(el.sourcesLead, SOURCES_LEAD);
fillLines(el.notes, [NETWORK_NOTE, NOTHING_UNTIL_PRESSED]);
fillLines(el.accessibilityLines, ACCESSIBILITY_LINES);
// Q135: Windows only, in every phase; macOS keeps no clipboard history.
const historyLines = clipboardHistoryLines(OS);
fillLines(el.clipboardHistoryLines, historyLines);
el.clipboardHistory.hidden = historyLines.length === 0;

el.download.addEventListener("click", () => void press(el.download, COMMAND.onboardingStart));
el.retry.addEventListener("click", () => void press(el.retry, COMMAND.onboardingStart));
el.cancel.addEventListener("click", () => void press(el.cancel, COMMAND.onboardingCancel));
el.later.addEventListener("click", () => void closeWindow());
el.close.addEventListener("click", () => void closeWindow());
el.openAccessibility.addEventListener("click", () => void openAccessibility());
window.addEventListener("keydown", (event) => {
  if (closesWindow(event)) {
    event.preventDefault();
    void closeWindow();
  }
});
window.addEventListener("focus", becameVisible);
// Behind another app's window: still on screen, so keep polling, slower.
window.addEventListener("blur", () => {
  focused = false;
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    becameHidden();
  } else {
    becameVisible();
  }
});
// The first round shows the consent part (and stops there), or the state of
// a download started from an earlier showing of the window.
restartPolling(true);
