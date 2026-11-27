// The 「英語のまま残す語」 section: the words of words.txt, one per row with
// a 「削除」 button, and an input to add one (what is typed there also filters the list). Rust validates and rewrites the
// file; the order of loads and changes is `wordsController`
// (user-words-choice.ts). Words are drawn with textContent only.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, requireElement } from "./ipc";
import { type Outcome, settle } from "./outcome";
import { wordsController, type WordList, type WordsView } from "./user-words-choice";

const listBox = requireElement<HTMLUListElement>("user-words-list");
const emptyNote = requireElement<HTMLElement>("user-words-empty");
const input = requireElement<HTMLInputElement>("user-words-input");
const addButton = requireElement<HTMLButtonElement>("user-words-add");
const countBox = requireElement<HTMLElement>("user-words-count");
const skippedBox = requireElement<HTMLElement>("user-words-skipped");
const errorBox = requireElement<HTMLElement>("user-words-error");

/** The words as last drawn, to find the neighbour of a removed row. */
let shownWords: readonly string[] = [];

function row(word: string, locked: boolean): HTMLLIElement {
  const item = document.createElement("li");
  const label = document.createElement("span");
  label.className = "word-text";
  label.textContent = word;
  const remove = document.createElement("button");
  remove.type = "button";
  remove.textContent = "削除";
  remove.disabled = locked;
  remove.setAttribute("aria-label", `${word} を削除`);
  remove.addEventListener("click", () => {
    void removeWord(word);
  });
  item.append(label, remove);
  return item;
}

function removeButtons(): HTMLButtonElement[] {
  return Array.from(listBox.querySelectorAll<HTMLButtonElement>("button"));
}

function render(view: WordsView): void {
  // Only the list is redrawn: the input element (and its focus and text)
  // stays. A focused 「削除」 button is found again by its position unless the
  // list is locked (a disabled button cannot hold focus).
  const focusedAt = removeButtons().indexOf(document.activeElement as HTMLButtonElement);
  const focusedWord = focusedAt >= 0 ? shownWords[focusedAt] : undefined;
  shownWords = view.entries;
  listBox.replaceChildren(...view.entries.map((word) => row(word, view.locked)));
  if (focusedWord !== undefined && !view.locked) {
    removeButtons()[view.entries.indexOf(focusedWord)]?.focus();
  }
  listBox.hidden = view.entries.length === 0;
  emptyNote.hidden = view.emptyNote === null || view.count === "";
  emptyNote.textContent = view.emptyNote ?? "";
  countBox.textContent = view.count;
  skippedBox.hidden = view.skippedNote === null;
  skippedBox.textContent = view.skippedNote ?? "";
  errorBox.hidden = view.error === null;
  errorBox.textContent = view.error ?? "";
  // The input keeps what is being typed; only the buttons follow the lock.
  addButton.disabled = view.locked;
}

function call(command: string, args?: Record<string, unknown>): Promise<Outcome<WordList>> {
  return settle(() => invoke<WordList>(command, args));
}

const controller = wordsController({
  list: () => call(COMMAND.settingsUserWords),
  add: (word) => call(COMMAND.settingsAddUserWord, { word }),
  remove: (word) => call(COMMAND.settingsRemoveUserWord, { word }),
  render,
});

/** Reads words.txt again; on open and on focus. Never throws. */
export function loadUserWords(): Promise<void> {
  return controller.load();
}

/** True if nothing the user is using holds focus: the page, or a removed row's button. */
function focusIsFree(): boolean {
  const active = document.activeElement;
  return active === null || active === document.body || !active.isConnected;
}

/**
 * After a delete: the 「削除」 of the row that followed the deleted word (among the rows
 * shown now, the filter may have changed during the save), else the last one, else the
 * input. Focus moves only if the user has not moved it somewhere else meanwhile.
 */
async function removeWord(word: string): Promise<void> {
  const before = shownWords;
  const removed = await controller.remove(word);
  if (!removed || !focusIsFree()) {
    return;
  }
  const following = before.slice(before.indexOf(word) + 1);
  const next = shownWords.findIndex((shown) => following.includes(shown));
  const buttons = removeButtons();
  const target = next >= 0 ? buttons[next] : buttons[buttons.length - 1];
  (target ?? input).focus();
}

async function addTyped(): Promise<void> {
  const typed = input.value;
  if (await controller.add(typed)) {
    if (input.value === typed) {
      input.value = ""; // the controller dropped the filter too: the full list shows
    }
    listBox.lastElementChild?.scrollIntoView({ block: "nearest" });
  }
  input.focus();
}

export function initUserWords(): void {
  // The typed text also narrows the list; re-drawing the list leaves the input alone.
  input.addEventListener("input", () => {
    controller.setFilter(input.value);
  });
  controller.setFilter(input.value);
  addButton.addEventListener("click", () => {
    void addTyped();
  });
  input.addEventListener("keydown", (event) => {
    // Enter that confirms an input method's text is not an add.
    if (event.key !== "Enter" || event.isComposing || event.keyCode === 229) {
      return;
    }
    event.preventDefault();
    void addTyped();
  });
}
