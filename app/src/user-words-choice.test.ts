// Run with `pnpm test`. The words (Zenn, Hono, Kibako) are made up for these tests.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  countLabel,
  filterEntries,
  messageFor,
  viewOfFailedList,
  viewOfList,
  wordsController,
  type WordList,
  type WordsView,
} from "./user-words-choice.ts";
import type { Outcome } from "./outcome.ts";

function list(entries: string[], extra: Partial<WordList> = {}): WordList {
  return { entries, skipped: 0, max_entries: 2000, blocked: null, ...extra };
}

const ok = <T>(value: T): Outcome<T> => ({ ok: true, value });
const fail = (error: unknown): Outcome<WordList> => ({ ok: false, error });

test("the count shows entries out of the limit", () => {
  assert.equal(countLabel(list(["Zenn", "Hono", "Hono.js"])), "登録 3 語（上限 2000 語）");
});

test("a list shows its entries, and unusable lines only as a count", () => {
  assert.deepEqual(viewOfList(list(["Zenn"], { skipped: 2 })), {
    entries: ["Zenn"],
    count: "登録 1 語（上限 2000 語）",
    emptyNote: null,
    skippedNote: "使えない行が 2 行あります（一覧には出ません。words.txt を直接直してください）。",
    error: null,
    locked: false,
  });
});

test("a symlinked file is listed but locked, with the reason", () => {
  const view = viewOfList(list(["Zenn"], { blocked: { kind: "symlink" } }));
  assert.equal(view.locked, true);
  assert.equal(
    view.error,
    "words.txt がシンボリックリンクなので、この画面からは変えられません。ファイルを直接直してください。",
  );
});

test("a list that cannot be read shows the reason and locks the section", () => {
  assert.deepEqual(viewOfFailedList({ kind: "not-file" }), {
    entries: [],
    count: "",
    emptyNote: null,
    skippedNote: null,
    error: messageFor({ kind: "not-file" }),
    locked: true,
  });
});

test("every reason from Rust has its own Japanese message, with the limits it carries", () => {
  const kinds = [
    { kind: "empty" },
    { kind: "control" },
    { kind: "comment" },
    { kind: "too-short", min: 2 },
    { kind: "too-long", max: 64 },
    { kind: "bad-chars" },
    { kind: "particle" },
    { kind: "duplicate" },
    { kind: "full", max: 2000 },
    { kind: "would-be-too-large", max_bytes: 262144 },
    { kind: "not-found" },
    { kind: "symlink" },
    { kind: "not-file" },
    { kind: "too-large", max_bytes: 262144 },
    { kind: "changed" },
    { kind: "unsupported-file-system" },
    { kind: "read" },
    { kind: "write" },
  ];
  const messages = kinds.map(messageFor);
  assert.equal(new Set(messages).size, kinds.length, "no two kinds share a message");
  assert.equal(messageFor({ kind: "too-short", min: 2 }), "1 語は 2 字以上にしてください。");
  assert.equal(messageFor({ kind: "too-long", max: 64 }), "1 語は 64 字までです。");
  assert.ok(messageFor({ kind: "full", max: 2000 }).includes("2000 語まで"));
  assert.ok(messageFor({ kind: "would-be-too-large", max_bytes: 262144 }).includes("256 KiB"));
});

test("a drive that cannot tell files apart gives the same reason as the download, and the folder to check", () => {
  const message = messageFor({ kind: "unsupported-file-system" });
  assert.ok(message.includes("FAT32 や exFAT"), message);
  assert.ok(message.includes("ファイルの入れ替わりに気づけません。"), message);
  assert.ok(message.includes("%APPDATA%\\nogoji"), message);
  assert.ok(message.includes("NTFS のドライブ"), message);
});

test("an unknown kind or a plain string still gives a message", () => {
  assert.equal(messageFor({ kind: "new-kind" }), "words.txt を変えられませんでした。");
  assert.equal(messageFor("壊れた"), "壊れた");
  assert.equal(messageFor(new Error("壊れた")), "壊れた");
});

/** A promise the test resolves by hand. */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

interface Harness {
  rendered: WordsView[];
  calls: string[];
}

function harness(ports: {
  list?: () => Promise<Outcome<WordList>>;
  add?: (word: string) => Promise<Outcome<WordList>>;
  remove?: (word: string) => Promise<Outcome<WordList>>;
}) {
  const state: Harness = { rendered: [], calls: [] };
  const controller = wordsController({
    list: ports.list ?? (async () => ok(list([]))),
    add: async (word) => {
      state.calls.push(`add ${word}`);
      return (ports.add ?? (async () => ok(list([word]))))(word);
    },
    remove: async (word) => {
      state.calls.push(`remove ${word}`);
      return (ports.remove ?? (async () => ok(list([]))))(word);
    },
    render: (view) => state.rendered.push(view),
  });
  return { controller, ...state };
}

test("an added word shows the list Rust wrote, and the input can be cleared", async () => {
  const { controller, rendered } = harness({ add: async () => ok(list(["Zenn", "Kibako"])) });
  await controller.load();
  assert.equal(await controller.add("Kibako"), true);
  assert.deepEqual(rendered.at(-1), viewOfList(list(["Zenn", "Kibako"])));
});

test("while saving, the section is locked and a second change is ignored", async () => {
  const pending = deferred<Outcome<WordList>>();
  const { controller, rendered, calls } = harness({ add: () => pending.promise });
  await controller.load();
  const first = controller.add("Zenn");
  assert.equal(rendered.at(-1)?.locked, true);
  assert.equal(await controller.add("Hono"), false);
  assert.equal(await controller.remove("Zenn"), false);
  pending.resolve(ok(list(["Zenn"])));
  assert.equal(await first, true);
  assert.deepEqual(calls, ["add Zenn"]);
  assert.equal(rendered.at(-1)?.locked, false);
});

test("a refused word shows the reason over the list as it is now, and keeps the input", async () => {
  const lists = [ok(list(["Zenn"])), ok(list(["Zenn", "Hono"]))];
  const { controller, rendered } = harness({
    list: async () => lists.shift() ?? ok(list([])),
    add: async () => fail({ kind: "duplicate" }),
  });
  await controller.load();
  assert.equal(await controller.add("zenn"), false);
  // The hand edit (Hono) made meanwhile shows up together with the reason.
  assert.deepEqual(rendered.at(-1), viewOfList(list(["Zenn", "Hono"]), messageFor({ kind: "duplicate" })));
});

test("a removed word that is already gone lists again", async () => {
  const lists = [ok(list(["Zenn"])), ok(list([]))];
  const { controller, rendered } = harness({
    list: async () => lists.shift() ?? ok(list([])),
    remove: async () => fail({ kind: "not-found" }),
  });
  await controller.load();
  assert.equal(await controller.remove("Zenn"), false);
  assert.deepEqual(rendered.at(-1)?.entries, []);
  assert.equal(rendered.at(-1)?.error, messageFor({ kind: "not-found" }));
});

test("a port that throws counts as a failure and ends the saving state", async () => {
  const { controller, rendered } = harness({
    add: async () => {
      throw new Error("壊れた");
    },
  });
  await controller.load();
  assert.equal(await controller.add("Zenn"), false);
  assert.equal(rendered.at(-1)?.error, "壊れた");
  assert.equal(rendered.at(-1)?.locked, false);
});

test("nothing can be changed until a list was read, or while the file is blocked", async () => {
  const { controller, calls } = harness({ list: async () => ok(list(["Zenn"], { blocked: { kind: "symlink" } })) });
  assert.equal(await controller.add("Hono"), false);
  await controller.load();
  assert.equal(await controller.add("Hono"), false);
  await controller.remove("Zenn");
  assert.deepEqual(calls, []);
});

test("a reload on focus while saving does not cover the saved list", async () => {
  const pending = deferred<Outcome<WordList>>();
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn"])),
    add: () => pending.promise,
  });
  await controller.load();
  const adding = controller.add("Hono");
  await controller.load();
  pending.resolve(ok(list(["Zenn", "Hono"])));
  await adding;
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn", "Hono"]);
});

test("of two overlapping loads, only the newer one is drawn", async () => {
  const first = deferred<Outcome<WordList>>();
  const second = deferred<Outcome<WordList>>();
  const loads = [() => first.promise, () => second.promise];
  const { controller, rendered } = harness({ list: () => (loads.shift() ?? (async () => ok(list([]))))() });
  const older = controller.load();
  const newer = controller.load();
  second.resolve(ok(list(["Hono"])));
  await newer;
  first.resolve(ok(list(["Zenn"])));
  await older;
  assert.deepEqual(rendered, [viewOfList(list(["Hono"]))]);
});

test("the filter keeps entries that contain the trimmed text, ignoring case", () => {
  const entries = ["Zenn", "Hono", "Hono.js", "Kibako"];
  assert.deepEqual(filterEntries(entries, "hono"), ["Hono", "Hono.js"]);
  assert.deepEqual(filterEntries(entries, "  NN \t"), ["Zenn"]);
  assert.deepEqual(filterEntries(entries, "o.j"), ["Hono.js"]);
  assert.deepEqual(filterEntries(entries, "xyz"), []);
});

test("an empty or blank filter keeps every entry", () => {
  const entries = ["Zenn", "Hono"];
  assert.deepEqual(filterEntries(entries, ""), entries);
  assert.deepEqual(filterEntries(entries, "   "), entries);
});

test("a filtered view counts shown out of all, and names the limit", () => {
  const view = viewOfList(list(["Zenn", "Hono", "Hono.js"]), null, "hono");
  assert.deepEqual(view.entries, ["Hono", "Hono.js"]);
  assert.equal(view.count, "登録 3 語のうち 2 語を表示（上限 2000 語）");
  assert.equal(view.emptyNote, null);
  assert.equal(viewOfList(list(["Zenn"]), null, " ").count, "登録 1 語（上限 2000 語）");
});

test("the empty-list note differs for an empty file and for no match", () => {
  assert.equal(viewOfList(list([])).emptyNote, "まだ語がありません。");
  assert.equal(viewOfList(list([]), null, "zenn").emptyNote, "まだ語がありません。");
  const none = viewOfList(list(["Zenn"]), null, "hono");
  assert.deepEqual(none.entries, []);
  assert.equal(none.emptyNote, "一致する語はありません。");
  assert.equal(none.count, "登録 1 語のうち 0 語を表示（上限 2000 語）");
});

test("a word already in the list stays visible when typed in another case", () => {
  assert.deepEqual(viewOfList(list(["Zenn", "Hono"]), null, "ZENN").entries, ["Zenn"]);
});

test("setting the filter redraws the last list without reading it again", async () => {
  let reads = 0;
  const { controller, rendered } = harness({
    list: async () => {
      reads += 1;
      return ok(list(["Zenn", "Hono"]));
    },
  });
  await controller.load();
  controller.setFilter(" hon ");
  assert.equal(reads, 1);
  assert.deepEqual(rendered.at(-1)?.entries, ["Hono"]);
  controller.setFilter("");
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn", "Hono"]);
});

test("a reload and a refused add keep the filter; a deleted word keeps it too", async () => {
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn", "Hono"])),
    add: async () => fail({ kind: "duplicate" }),
    remove: async () => ok(list(["Zenn"])),
  });
  await controller.load();
  controller.setFilter("n");
  await controller.load();
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn", "Hono"]);
  controller.setFilter("zen");
  await controller.load();
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn"]);
  assert.equal(await controller.add("zenn"), false);
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn"]);
  assert.equal(rendered.at(-1)?.error, messageFor({ kind: "duplicate" }));
  assert.equal(await controller.remove("Hono"), true);
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn"]);
});

test("a successful add clears the filter so the new word shows with the rest", async () => {
  const { controller, rendered } = harness({ add: async () => ok(list(["Zenn", "Hono", "Kibako"])) });
  await controller.load();
  controller.setFilter("zen");
  assert.equal(await controller.add("Kibako"), true);
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn", "Hono", "Kibako"]);
  assert.equal(rendered.at(-1)?.count, "登録 3 語（上限 2000 語）");
});

test("typing while saving keeps the section locked", async () => {
  const pending = deferred<Outcome<WordList>>();
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn", "Hono"])),
    add: () => pending.promise,
  });
  await controller.load();
  const adding = controller.add("Kibako");
  controller.setFilter("zen");
  assert.equal(rendered.at(-1)?.locked, true);
  assert.deepEqual(rendered.at(-1)?.entries, ["Zenn"]);
  pending.resolve(ok(list(["Zenn", "Hono", "Kibako"])));
  await adding;
  assert.equal(rendered.at(-1)?.locked, false);
});

test("the filter set before the first list applies to it", async () => {
  const { controller, rendered } = harness({ list: async () => ok(list(["Zenn", "Hono"])) });
  controller.setFilter("hono");
  assert.equal(rendered.length, 0);
  await controller.load();
  assert.deepEqual(rendered.at(-1)?.entries, ["Hono"]);
});

test("full-width letters typed with an input method match the same word", () => {
  const entries = ["Zenn", "Hono", "Ｋｉｂａｋｏ"];
  assert.deepEqual(filterEntries(entries, "ＺＥＮＮ"), ["Zenn"]);
  assert.deepEqual(filterEntries(entries, "kibako"), ["Ｋｉｂａｋｏ"]);
});

test("text typed while an add is saving keeps its filter after the add succeeds", async () => {
  const pending = deferred<Outcome<WordList>>();
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn", "Hono"])),
    add: () => pending.promise,
  });
  await controller.load();
  controller.setFilter("Kibako");
  const adding = controller.add("Kibako");
  controller.setFilter("hon"); // the user kept typing
  pending.resolve(ok(list(["Zenn", "Hono", "Kibako"])));
  assert.equal(await adding, true);
  assert.deepEqual(rendered.at(-1)?.entries, ["Hono"]);
});

test("a stale error goes when the filter text changes, but not when it is set to the same text", async () => {
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn", "Hono"])),
    add: async () => fail({ kind: "duplicate" }),
  });
  await controller.load();
  controller.setFilter("zenn");
  assert.equal(await controller.add("zenn"), false);
  controller.setFilter("zenn");
  assert.equal(rendered.at(-1)?.error, messageFor({ kind: "duplicate" }));
  controller.setFilter("zen");
  assert.equal(rendered.at(-1)?.error, null);
});

test("clearing a stale error keeps the reason the file is blocked", async () => {
  const { controller, rendered } = harness({
    list: async () => ok(list(["Zenn"], { blocked: { kind: "symlink" } })),
  });
  await controller.load();
  controller.setFilter("z");
  assert.equal(rendered.at(-1)?.error, messageFor({ kind: "symlink" }));
});
