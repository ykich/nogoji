// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { closeMessage, closesWindow, textLoader, type KeyPress, type LicensesPage } from "./licenses-choice.ts";
import type { Outcome } from "./outcome.ts";

/** A promise the test resolves by hand. */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function loader(load: () => Promise<Outcome<unknown>>) {
  const rendered: LicensesPage[] = [];
  let calls = 0;
  const show = textLoader({
    load: () => {
      calls += 1;
      return load();
    },
    render: (page) => rendered.push(page),
  });
  return { show, rendered, calls: () => calls };
}

test("the text is shown once, and not asked for again", async () => {
  const { show, rendered, calls } = loader(async () => ({ ok: true, value: "nogoji: third-party notices\n…" }));
  assert.equal(await show(), true);
  assert.equal(await show(), true);
  assert.deepEqual(rendered, [{ kind: "text", text: "nogoji: third-party notices\n…" }]);
  assert.equal(calls(), 1);
});

test("a failure is said in the page, with Rust's reason on the next line", async () => {
  const { show, rendered } = loader(async () => ({ ok: false, error: "not allowed" }));
  assert.equal(await show(), false);
  assert.deepEqual(rendered, [{ kind: "error", message: "ライセンスの全文を読み込めませんでした。\nnot allowed" }]);
});

test("a port that throws counts as a failure", async () => {
  const { show, rendered } = loader(async () => {
    throw new Error("壊れた");
  });
  assert.equal(await show(), false);
  assert.deepEqual(rendered, [{ kind: "error", message: "ライセンスの全文を読み込めませんでした。\n壊れた" }]);
});

test("an answer that is not text counts as a failure", async () => {
  const { show, rendered } = loader(async () => ({ ok: true, value: 42 }));
  assert.equal(await show(), false);
  assert.deepEqual(rendered, [
    { kind: "error", message: "ライセンスの全文を読み込めませんでした。\nunexpected answer: number" },
  ]);
});

test("after a failure the next showing asks again", async () => {
  const results: Outcome<unknown>[] = [
    { ok: false, error: "" },
    { ok: true, value: "全文" },
  ];
  const { show, rendered, calls } = loader(async () => results.shift() ?? { ok: true, value: "全文" });
  assert.equal(await show(), false);
  assert.equal(await show(), true);
  assert.equal(await show(), true);
  assert.deepEqual(rendered, [
    { kind: "error", message: "ライセンスの全文を読み込めませんでした。" },
    { kind: "text", text: "全文" },
  ]);
  assert.equal(calls(), 2);
});

test("a showing while the text is asked for is ignored, and says the text is not there yet", async () => {
  const pending = deferred<Outcome<unknown>>();
  const { show, rendered, calls } = loader(() => pending.promise);
  const first = show();
  assert.equal(await show(), false);
  pending.resolve({ ok: true, value: "全文" });
  assert.equal(await first, true);
  assert.equal(calls(), 1);
  assert.deepEqual(rendered, [{ kind: "text", text: "全文" }]);
});

test("an Esc that did not close the window is said so, with Rust's reason on the next line", () => {
  assert.equal(closeMessage("not allowed"), "ウィンドウを閉じられませんでした。\nnot allowed");
  assert.equal(closeMessage(new Error("壊れた")), "ウィンドウを閉じられませんでした。\n壊れた");
  assert.equal(closeMessage(""), "ウィンドウを閉じられませんでした。");
});

const ESC: KeyPress = { key: "Escape", repeat: false, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false };

test("Esc on its own closes the window", () => {
  assert.equal(closesWindow(ESC), true);
});

test("Esc with a modifier, a held Esc, or another key does not close it", () => {
  assert.equal(closesWindow({ ...ESC, metaKey: true }), false);
  assert.equal(closesWindow({ ...ESC, ctrlKey: true }), false);
  assert.equal(closesWindow({ ...ESC, altKey: true }), false);
  assert.equal(closesWindow({ ...ESC, shiftKey: true }), false);
  assert.equal(closesWindow({ ...ESC, repeat: true }), false);
  assert.equal(closesWindow({ ...ESC, key: " " }), false);
  assert.equal(closesWindow({ ...ESC, key: "PageDown" }), false);
});
