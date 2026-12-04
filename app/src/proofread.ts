import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { renderNotes, renderRows } from "./diff";
import { COMMAND, EVENT, errorMessage, requireElement, type ProofreadView } from "./ipc";
import { editorTexts, recordButtonLabel } from "./editor-texts";
import { osFrom } from "./os";
import { keyAction, type KeyAction } from "./proofread-keys";
import { recordRequest } from "./record-choice";
import { initRecordToggle, recordToggle, toggleProblem } from "./record-toggle";

const HINT_PROCESSING = "Esc: キャンセル";
const HINT_RESULT = "Enter: 置き換える　Esc: キャンセル";
const HINT_UNCHANGED = "Enter / Esc: 閉じる";
const HINT_NOTICE = "このウィンドウはすぐに閉じます";
const HINT_PROBLEM = "Enter / Esc: 閉じる";

const sections = {
  preparing: requireElement<HTMLElement>("view-preparing"),
  processing: requireElement<HTMLElement>("view-processing"),
  unchanged: requireElement<HTMLElement>("view-unchanged"),
  result: requireElement<HTMLElement>("view-result"),
  notice: requireElement<HTMLElement>("view-notice"),
  problem: requireElement<HTMLElement>("view-problem"),
};
const editorSection = requireElement<HTMLElement>("view-editor");
const editorGuide = requireElement<HTMLElement>("editor-guide");
const editorText = requireElement<HTMLTextAreaElement>("editor-text");
const editorError = requireElement<HTMLElement>("editor-error");
const recordButton = requireElement<HTMLButtonElement>("record-button");
const noticeText = requireElement<HTMLElement>("notice-text");
const problemText = requireElement<HTMLElement>("problem-text");
const diffRows = requireElement<HTMLElement>("diff-rows");
const resultNotes = requireElement<HTMLElement>("result-notes");
const unchangedNotes = requireElement<HTMLElement>("unchanged-notes");
const hint = requireElement<HTMLElement>("hint");

const OS = osFrom(navigator.userAgent);

let view: ProofreadView = { kind: "idle" };
let editing = false;
let recording = false;

/** The text the editor starts from, when a result is shown. */
function recordableOutput(current: ProofreadView): string | null {
  return current.kind === "result" || current.kind === "unchanged" ? current.output : null;
}

function render(next: ProofreadView): void {
  view = next;
  if (recordableOutput(next) === null) {
    // A new phase (closing, notice, …) ends any editing.
    leaveEditor();
  }
  for (const [kind, section] of Object.entries(sections)) {
    section.hidden = editing || next.kind !== kind;
  }
  // Text stays in the DOM only while it is shown.
  renderRows(diffRows, next.kind === "result" ? next.diff.rows : [], next.kind === "result" && next.diff.line_numbers);
  renderNotes(resultNotes, next.kind === "result" ? next.diff.notes : []);
  renderNotes(unchangedNotes, next.kind === "unchanged" ? next.notes : []);
  noticeText.textContent = next.kind === "notice" ? next.message : "";
  problemText.textContent = next.kind === "problem" ? next.message : "";
  recordButton.hidden = editing || recordableOutput(next) === null;
  const texts = editorTexts(recordToggle(), OS);
  editorGuide.textContent = texts.guide;
  hint.textContent = editing ? texts.hint : hintFor(next);
}

function hintFor(current: ProofreadView): string {
  switch (current.kind) {
    case "preparing":
    case "processing":
      return HINT_PROCESSING;
    case "result":
      return HINT_RESULT;
    case "unchanged":
      return HINT_UNCHANGED;
    case "notice":
      return HINT_NOTICE;
    case "problem":
      return HINT_PROBLEM;
    case "idle":
      return "";
  }
}

function showEditorError(message: string | null): void {
  editorError.hidden = message === null;
  editorError.textContent = message ?? "";
}

function enterEditor(): void {
  const output = recordableOutput(view);
  if (output === null) {
    return;
  }
  editing = true;
  editorText.value = output;
  showEditorError(toggleProblem());
  editorSection.hidden = false;
  render(view);
  editorText.focus();
}

function leaveEditor(): void {
  if (!editing) {
    return;
  }
  editing = false;
  // The text is the user's: do not keep it in the DOM.
  editorText.value = "";
  showEditorError(null);
  editorSection.hidden = true;
}

/**
 * ⌘Enter (Windows: Ctrl+Enter): paste, recording first if 「この修正を記録する」 is shown and checked.
 * Errors (e.g. too long) keep the editor open.
 */
function record(): void {
  if (recording) {
    return;
  }
  recording = true;
  invoke(COMMAND.proofreadRecord, { ...recordRequest(editorText.value, recordToggle()) })
    .catch((error: unknown) => showEditorError(errorMessage(error)))
    .finally(() => {
      recording = false;
    });
}

function send(command: string): void {
  invoke(command).catch((error: unknown) => {
    hint.textContent = `操作に失敗しました: ${errorMessage(error)}`;
  });
}

function perform(action: KeyAction): void {
  switch (action) {
    case "apply":
      send(COMMAND.proofreadApply);
      return;
    case "cancel":
      send(COMMAND.proofreadCancel);
      return;
    case "edit":
      enterEditor();
      return;
    case "record":
      record();
      return;
    case "leave-editor":
      leaveEditor();
      render(view);
      return;
  }
}

function onKeyDown(event: KeyboardEvent): void {
  const action = keyAction({ editing, recordable: recordableOutput(view) !== null }, event, OS);
  if (action === null) {
    return;
  }
  event.preventDefault();
  perform(action);
}

async function start(): Promise<void> {
  recordButton.textContent = recordButtonLabel(OS);
  window.addEventListener("keydown", onKeyDown);
  recordButton.addEventListener("click", () => {
    recordButton.blur();
    enterEditor();
  });
  // Not awaited: the window works while the checkbox loads (hidden,
  // unchecked and disabled until then). A failed load is handled inside.
  void initRecordToggle(() => render(view), showEditorError);
  await listen<ProofreadView>(EVENT.proofreadView, (event) => render(event.payload));
  // The window may have been shown before this script finished loading.
  render(await invoke<ProofreadView>(COMMAND.proofreadView));
}

start().catch((error: unknown) => {
  hint.textContent = `画面の初期化に失敗しました: ${errorMessage(error)}`;
});
