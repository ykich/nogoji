// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  LOGIN_TEXTS,
  boxAfterLoad,
  boxAfterSave,
  boxWhileSaving,
  loginItemController,
  type LoginItemBox,
  type LoginItemSetting,
  type Result,
} from "./login-item-choice.ts";

const ON: Result<LoginItemSetting> = { ok: true, value: { available: true, enabled: true, note: null } };
const OFF: Result<LoginItemSetting> = { ok: true, value: { available: true, enabled: false, note: null } };

test("the state the OS reports is shown and the box is usable", () => {
  assert.deepEqual(boxAfterLoad(ON), { checked: true, disabled: false, note: null, error: null });
});

test("a dev build shows the box unchecked and disabled, with the note from Rust", () => {
  const note = "開発用の起動では使えません。";
  assert.deepEqual(boxAfterLoad({ ok: true, value: { available: false, enabled: false, note } }), {
    checked: false,
    disabled: true,
    note,
    error: null,
  });
});

test("a failed read leaves the box unchecked and disabled, with the reason", () => {
  assert.deepEqual(boxAfterLoad({ ok: false, message: "読めない" }), {
    checked: false,
    disabled: true,
    note: null,
    error: "読めない",
  });
});

test("while saving, the box shows the choice and cannot be clicked again", () => {
  assert.deepEqual(boxWhileSaving(true), { checked: true, disabled: true, note: null, error: null });
});

test("a saved change shows what the OS now reports", () => {
  assert.deepEqual(boxAfterSave(false, { ok: true, value: true }), {
    checked: true,
    disabled: false,
    note: null,
    error: null,
  });
});

test("a failed save puts the box back and shows the reason", () => {
  assert.deepEqual(boxAfterSave(false, { ok: false, message: "できない" }), {
    checked: false,
    disabled: false,
    note: null,
    error: "できない",
  });
  assert.equal(boxAfterSave(true, { ok: false, message: "できない" }).checked, true);
});

/** A promise the test resolves by hand. */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function harness(loads: Result<LoginItemSetting>[]) {
  const rendered: LoginItemBox[] = [];
  const saves: boolean[] = [];
  let pendingSave = deferred<Result<boolean>>();
  const controller = loginItemController({
    load: async () => loads.shift() ?? OFF,
    save: (enabled) => {
      saves.push(enabled);
      return pendingSave.promise;
    },
    render: (box) => rendered.push(box),
  });
  const finishSave = (result: Result<boolean>) => {
    pendingSave.resolve(result);
    pendingSave = deferred();
  };
  return { controller, rendered, saves, finishSave };
}

test("a reload while saving does not touch the box, and a failed save goes back to the old state", async () => {
  const { controller, rendered, finishSave } = harness([OFF, ON]);
  await controller.load();
  const saving = controller.choose(true);
  // The window is reopened mid-save: the OS may already say ON.
  await controller.load();
  assert.equal(rendered.length, 2, "only the first load and the saving state were drawn");
  assert.deepEqual(rendered[1], boxWhileSaving(true));
  finishSave({ ok: false, message: "できない" });
  await saving;
  assert.deepEqual(rendered.at(-1), { checked: false, disabled: false, note: null, error: "できない" });
});

test("a second choice while saving is ignored", async () => {
  const { controller, saves, finishSave } = harness([OFF]);
  await controller.load();
  const first = controller.choose(true);
  await controller.choose(false);
  finishSave({ ok: true, value: true });
  await first;
  assert.deepEqual(saves, [true]);
});

test("after a save, reloading works again", async () => {
  const { controller, rendered, finishSave } = harness([OFF, ON]);
  await controller.load();
  const saving = controller.choose(true);
  finishSave({ ok: true, value: true });
  await saving;
  await controller.load();
  assert.deepEqual(rendered.at(-1), boxAfterLoad(ON));
});

test("a save that throws puts the box back, shows the reason and ends the saving state", async () => {
  const rendered: LoginItemBox[] = [];
  const controller = loginItemController({
    load: async () => OFF,
    save: async () => {
      throw new Error("壊れた");
    },
    render: (box) => rendered.push(box),
  });
  await controller.load();
  await controller.choose(true);
  assert.deepEqual(rendered.at(-1), { checked: false, disabled: false, note: null, error: "壊れた" });
  await controller.load();
  assert.deepEqual(rendered.at(-1), boxAfterLoad(OFF));
});

test("a load that started before a save does not draw its older result after the save", async () => {
  const rendered: LoginItemBox[] = [];
  const read = deferred<Result<LoginItemSetting>>();
  const loads = [async () => OFF, () => read.promise];
  const controller = loginItemController({
    load: () => (loads.shift() ?? (async () => OFF))(),
    save: async (enabled) => ({ ok: true, value: enabled }),
    render: (box) => rendered.push(box),
  });
  await controller.load();
  // load starts → choose starts → choose finishes → load finishes.
  const reading = controller.load();
  await controller.choose(true);
  read.resolve(OFF);
  await reading;
  assert.deepEqual(rendered.at(-1), { checked: true, disabled: false, note: null, error: null });
});

test("of two overlapping loads, only the newer one is drawn", async () => {
  const rendered: LoginItemBox[] = [];
  const first = deferred<Result<LoginItemSetting>>();
  const second = deferred<Result<LoginItemSetting>>();
  const loads = [() => first.promise, () => second.promise];
  const controller = loginItemController({
    load: () => (loads.shift() ?? (async () => OFF))(),
    save: async (enabled) => ({ ok: true, value: enabled }),
    render: (box) => rendered.push(box),
  });
  const older = controller.load();
  const newer = controller.load();
  second.resolve(ON);
  await newer;
  first.resolve(OFF);
  await older;
  assert.deepEqual(rendered, [boxAfterLoad(ON)]);
});

test("the label and the line under the checkbox name each OS's login and tray place", () => {
  assert.deepEqual(LOGIN_TEXTS.mac, {
    label: "ログイン時に起動する",
    note: "Mac にログインすると、nogoji がメニューバーに出ます。",
  });
  assert.deepEqual(LOGIN_TEXTS.windows, {
    label: "サインイン時に起動する",
    note: "Windows にサインインすると、nogoji がタスクバーの右下（通知領域）に出ます。",
  });
});
