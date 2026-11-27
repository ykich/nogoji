// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { licensesMessage, licensesShower, nameLine, type LicensesView } from "./about-choice.ts";
import type { Outcome } from "./outcome.ts";

test("the name line shows the version read from the app", () => {
  assert.equal(nameLine({ ok: true, value: "0.1.0" }), "nogoji 0.1.0");
});

test("a version that cannot be read is said so, not left blank", () => {
  assert.equal(nameLine({ ok: false, error: new Error("denied") }), "nogoji（バージョンを読み取れませんでした）");
});

test("a window that cannot be shown is said so, with Rust's reason on the next line", () => {
  assert.equal(licensesMessage("a webview with label `licenses` already exists"), "ライセンスのウィンドウを開けませんでした。\na webview with label `licenses` already exists");
  assert.equal(licensesMessage(new Error("壊れた")), "ライセンスのウィンドウを開けませんでした。\n壊れた");
});

test("a failure without a reason still gives the message", () => {
  assert.equal(licensesMessage(""), "ライセンスのウィンドウを開けませんでした。");
});

/** A promise the test resolves by hand. */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function shower(show: () => Promise<Outcome<void>>) {
  const rendered: LicensesView[] = [];
  let calls = 0;
  const click = licensesShower({
    show: () => {
      calls += 1;
      return show();
    },
    render: (view) => rendered.push(view),
  });
  return { click, rendered, calls: () => calls };
}

test("a window that was shown leaves no message", async () => {
  const { click, rendered } = shower(async () => ({ ok: true, value: undefined }));
  assert.equal(await click(), true);
  assert.deepEqual(rendered, [
    { busy: true, error: null },
    { busy: false, error: null },
  ]);
});

test("a window that cannot be shown shows the reason under the button", async () => {
  const { click, rendered } = shower(async () => ({ ok: false, error: "a webview with label `licenses` already exists" }));
  assert.equal(await click(), false);
  assert.deepEqual(rendered.at(-1), { busy: false, error: "ライセンスのウィンドウを開けませんでした。\na webview with label `licenses` already exists" });
});

test("a port that throws counts as a failure and frees the button", async () => {
  const { click, rendered } = shower(async () => {
    throw new Error("壊れた");
  });
  assert.equal(await click(), false);
  assert.deepEqual(rendered.at(-1), { busy: false, error: "ライセンスのウィンドウを開けませんでした。\n壊れた" });
});

test("a second click while Rust is asked is ignored", async () => {
  const pending = deferred<Outcome<void>>();
  const { click, calls } = shower(() => pending.promise);
  const first = click();
  assert.equal(await click(), false);
  pending.resolve({ ok: true, value: undefined });
  assert.equal(await first, true);
  assert.equal(calls(), 1);
});

test("an earlier message goes when the button is pressed again", async () => {
  const results: Outcome<void>[] = [
    { ok: false, error: "a webview with label `licenses` already exists" },
    { ok: true, value: undefined },
  ];
  const { click, rendered } = shower(async () => results.shift() ?? { ok: true, value: undefined });
  await click();
  await click();
  assert.deepEqual(rendered.at(-2), { busy: true, error: null });
  assert.deepEqual(rendered.at(-1), { busy: false, error: null });
});
