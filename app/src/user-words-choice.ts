// What the 「英語のまま残す語」 section shows (the words of words.txt).
// Pure: runs under node --test. words.txt is the source of truth: Rust reads
// it again for every list, add and remove, so the window never writes its own
// copy. The list is read again when the window regains focus (the file may be
// edited by hand) and after each change; a failed change also lists again,
// because the file may have changed meanwhile.

import { askPort, errorMessage, type Outcome } from "./outcome.ts";

/** A reason from Rust. Mirrors `user_words::edit::EditError`. */
export type WordsError =
  | { kind: "empty" }
  | { kind: "control" }
  | { kind: "comment" }
  | { kind: "too-short"; min: number }
  | { kind: "too-long"; max: number }
  | { kind: "bad-chars" }
  | { kind: "particle" }
  | { kind: "duplicate" }
  | { kind: "full"; max: number }
  | { kind: "would-be-too-large"; max_bytes: number }
  | { kind: "not-found" }
  | { kind: "symlink" }
  | { kind: "not-file" }
  | { kind: "too-large"; max_bytes: number }
  | { kind: "changed" }
  | { kind: "unsupported-file-system" }
  | { kind: "read" }
  | { kind: "write" };

/** Mirrors `user_words::edit::WordList`. */
export interface WordList {
  entries: string[];
  /** Lines the reader skips; counted, never shown. */
  skipped: number;
  max_entries: number;
  /** Set when the list can be read but not changed from the window. */
  blocked: WordsError | null;
}

export interface WordsView {
  /** The rows to draw: all entries, or those that match the filter. */
  entries: string[];
  /** e.g. "登録 3 語（上限 2000 語）", or "登録 3 語のうち 2 語を表示（上限 2000 語）" while filtering; empty until a list was read. */
  count: string;
  /** Shown instead of the list when it has no rows; null otherwise. */
  emptyNote: string | null;
  /** About the unusable lines, or null when there are none. */
  skippedNote: string | null;
  error: string | null;
  /** Adding and deleting are off (saving, or the file cannot be changed). */
  locked: boolean;
}

const KIB = 1024;

function kib(bytes: number): number {
  return Math.round(bytes / KIB);
}

const FIX_BY_HAND = "ファイルを直接直してください。";

function isWordsError(error: unknown): error is WordsError {
  return typeof error === "object" && error !== null && typeof (error as { kind?: unknown }).kind === "string";
}

/** The Japanese message for a reason from Rust (or anything else thrown). */
export function messageFor(error: unknown): string {
  if (!isWordsError(error)) {
    return errorMessage(error);
  }
  switch (error.kind) {
    case "empty":
      return "語を入れてください。";
    case "control":
      return "改行やタブは入れられません。1 回に 1 語ずつ追加してください。";
    case "comment":
      return "「#」で始まる語は注釈になるので、追加できません。";
    case "too-short":
      return `1 語は ${error.min} 字以上にしてください。`;
    case "too-long":
      return `1 語は ${error.max} 字までです。`;
    case "bad-chars":
      return "この語は使えません。英字だけの語、英字の語を空白 1 つでつないだ名前（Hono Router）、記号・数字を含む名前（Hono.js、Vue3）が書けます。";
    case "particle":
      return "助詞と同じ綴りの語（de、kara など）は追加できません。";
    case "duplicate":
      return "この語はもう一覧にあります（大文字・小文字は区別しません）。";
    case "full":
      return `語は ${error.max} 語までです。使わない語を削除してから追加してください。`;
    case "would-be-too-large":
      return `words.txt が大きくなりすぎるので追加できません（${kib(error.max_bytes)} KiB まで）。注釈や使わない行を減らしてください。`;
    case "not-found":
      return "この語は words.txt にもうありません。一覧を読み直しました。";
    case "symlink":
      return `words.txt がシンボリックリンクなので、この画面からは変えられません。${FIX_BY_HAND}`;
    case "not-file":
      return `words.txt が普通のファイルではないので、この画面からは読めず、変えられません。${FIX_BY_HAND}`;
    case "too-large":
      return `words.txt が大きすぎて（${kib(error.max_bytes)} KiB まで）、この画面からは読めず、変えられません。${FIX_BY_HAND}`;
    case "changed":
      return "保存の途中で words.txt がほかから書き換えられたので、変えませんでした。一覧を読み直したので、もう一度試してください。";
    case "unsupported-file-system":
      // The volume cannot tell files apart (Windows: FAT32, exFAT). Only the
      // developer override (NOGOJI_DATA_DIR) moves the folder, so the user
      // is told what to check, not to move the file.
      return "words.txt があるドライブの形式（FAT32 や exFAT など）では、ファイルの入れ替わりに気づけません。そのため、この画面からは読めず、変えられません。words.txt のあるフォルダ（%APPDATA%\\nogoji）が NTFS のドライブにあるか確かめてください。NTFS でなければ、この画面では words.txt を変えられません。";
    case "read":
      return "words.txt を読めませんでした。";
    case "write":
      return "words.txt に書き込めませんでした。元のままです。";
    default:
      return "words.txt を変えられませんでした。";
  }
}

export function countLabel(list: WordList): string {
  return `登録 ${list.entries.length} 語（上限 ${list.max_entries} 語）`;
}

/** Full-width letters (typed with the input method) match plain ones: NFKC first, then lower case. */
function fold(text: string): string {
  return text.normalize("NFKC").toLowerCase();
}

/** The entries that contain the filter (trimmed, case-insensitive, full-width folded); all of them if it is blank. */
export function filterEntries(entries: string[], filter: string): string[] {
  const needle = fold(filter.trim());
  return needle === "" ? entries : entries.filter((entry) => fold(entry).includes(needle));
}

const NO_WORDS = "まだ語がありません。";
const NO_MATCH = "一致する語はありません。";

function skippedNote(list: WordList): string | null {
  if (list.skipped === 0) {
    return null;
  }
  return `使えない行が ${list.skipped} 行あります（一覧には出ません。words.txt を直接直してください）。`;
}

export function viewOfList(list: WordList, error: string | null = null, filter = ""): WordsView {
  const blocked = list.blocked === null ? null : messageFor(list.blocked);
  const filtering = filter.trim() !== "";
  const entries = filterEntries(list.entries, filter);
  return {
    entries,
    count: filtering
      ? `登録 ${list.entries.length} 語のうち ${entries.length} 語を表示（上限 ${list.max_entries} 語）`
      : countLabel(list),
    emptyNote: entries.length > 0 ? null : list.entries.length === 0 ? NO_WORDS : NO_MATCH,
    skippedNote: skippedNote(list),
    error: error ?? blocked,
    locked: list.blocked !== null,
  };
}

/** A list that could not be read: nothing to show, nothing to change. */
export function viewOfFailedList(error: unknown): WordsView {
  return { entries: [], count: "", emptyNote: null, skippedNote: null, error: messageFor(error), locked: true };
}

export interface WordsPorts {
  list: () => Promise<Outcome<WordList>>;
  add: (word: string) => Promise<Outcome<WordList>>;
  remove: (word: string) => Promise<Outcome<WordList>>;
  render: (view: WordsView) => void;
}

export interface WordsController {
  /** Reads the list; drawn only if nothing newer started meanwhile. */
  load: () => Promise<void>;
  /** True if the word was added. The filter is dropped only if the text is unchanged since the call started. */
  add: (word: string) => Promise<boolean>;
  /** True if the word was removed (focus can move on). */
  remove: (word: string) => Promise<boolean>;
  /** Narrows the drawn list to the entries that contain the text; "" shows all. */
  setFilter: (text: string) => void;
}

/** Before the first list: nothing to show, nothing to change yet. */
const NOT_LOADED: WordsView = { entries: [], count: "", emptyNote: null, skippedNote: null, error: null, locked: true };

export function wordsController(ports: WordsPorts): WordsController {
  let shown = NOT_LOADED;
  let saving = false;
  /** Bumped by every load and change; an older list never covers a newer one. */
  let generation = 0;
  /** The list as last read or written, so the filter can redraw it. Null until one was read. */
  let lastList: WordList | null = null;
  let filter = "";

  const render = (view: WordsView): void => {
    shown = view;
    ports.render(view);
  };

  const listAndRender = async (error: string | null): Promise<void> => {
    const mine = ++generation;
    const result = await askPort(ports.list);
    if (mine !== generation) {
      return;
    }
    if (result.ok) {
      lastList = result.value;
      render(viewOfList(result.value, error, filter));
    } else {
      lastList = null;
      render(viewOfFailedList(result.error));
    }
  };

  const change = async (call: () => Promise<Outcome<WordList>>, isAdd: boolean): Promise<boolean> => {
    if (saving || shown.locked) {
      return false;
    }
    saving = true;
    ++generation;
    const filterAtStart = filter;
    try {
      render({ ...shown, error: null, locked: true });
      const result = await askPort(call);
      if (result.ok) {
        lastList = result.value;
        if (isAdd && filter === filterAtStart) {
          filter = ""; // the new word shows with the rest; text typed meanwhile keeps its filter
        }
        render(viewOfList(result.value, null, filter));
        return true;
      }
      // The file may have changed (or be gone): show it as it is now.
      await listAndRender(messageFor(result.error));
      return false;
    } finally {
      saving = false;
    }
  };

  return {
    load: async () => (saving ? undefined : listAndRender(null)),
    add: (word) => change(() => ports.add(word), true),
    setFilter: (text) => {
      const changed = text !== filter;
      filter = text;
      if (lastList === null) {
        return;
      }
      // A message about an earlier text goes when the text changes (a file that is blocked stays explained).
      render({ ...viewOfList(lastList, changed ? null : shown.error, filter), locked: shown.locked });
    },
    remove: (word) => change(() => ports.remove(word), false),
  };
}
