// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { askPort, errorMessage, settle } from "./outcome.ts";

test("a call that answers gives its value", async () => {
  assert.deepEqual(await settle(async () => 3), { ok: true, value: 3 });
});

test("a call that throws gives a failure with what it threw", async () => {
  const thrown = { kind: "missing" };
  assert.deepEqual(
    await settle(async () => {
      throw thrown;
    }),
    { ok: false, error: thrown },
  );
});

test("a port's own outcome is passed on, and a port that throws counts as a failure", async () => {
  assert.deepEqual(await askPort(async () => ({ ok: false, error: "no" })), { ok: false, error: "no" });
  const failed = await askPort(async () => {
    throw new Error("壊れた");
  });
  assert.equal(failed.ok, false);
  assert.equal(failed.ok ? "" : errorMessage(failed.error), "壊れた");
});

test("anything thrown becomes text", () => {
  assert.equal(errorMessage("壊れた"), "壊れた");
  assert.equal(errorMessage(new Error("壊れた")), "壊れた");
  assert.equal(errorMessage(42), "42");
});
