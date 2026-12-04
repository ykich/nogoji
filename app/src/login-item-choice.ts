// What the 「ログイン時に起動する」 checkbox shows after loading and saving.
// Pure: runs under node --test. The OS login item is the source of truth,
// so a failed save puts the box back (there is no privacy reason to keep it).
// A failed read disables the box: without the OS state, a click could not be
// put back correctly.

import type { Os } from "./os.ts";

/** The checkbox's label and the line under it, per OS. */
export interface LoginTexts {
  label: string;
  /** What a login does. */
  note: string;
}

/** Windows calls it signing in (サインイン), macOS logging in (ログイン). */
export const LOGIN_TEXTS: Readonly<Record<Os, LoginTexts>> = {
  mac: { label: "ログイン時に起動する", note: "Mac にログインすると、nogoji がメニューバーに出ます。" },
  windows: {
    label: "サインイン時に起動する",
    note: "Windows にサインインすると、nogoji がタスクバーの右下（通知領域）に出ます。",
  },
};

/** Mirrors `login_item::LoginItemSetting`. */
export interface LoginItemSetting {
  /** False in dev builds: the box is disabled. */
  available: boolean;
  enabled: boolean;
  /** Why the box is disabled. */
  note: string | null;
}

export type Result<T> = { ok: true; value: T } | { ok: false; message: string };

export interface LoginItemBox {
  checked: boolean;
  disabled: boolean;
  note: string | null;
  error: string | null;
}

export function boxAfterLoad(result: Result<LoginItemSetting>): LoginItemBox {
  if (!result.ok) {
    return { checked: false, disabled: true, note: null, error: result.message };
  }
  const { available, enabled, note } = result.value;
  return { checked: enabled, disabled: !available, note, error: null };
}

export function boxWhileSaving(chosen: boolean): LoginItemBox {
  return { checked: chosen, disabled: true, note: null, error: null };
}

/** `previous` is what the box showed before the click. */
export function boxAfterSave(previous: boolean, result: Result<boolean>): LoginItemBox {
  if (!result.ok) {
    return { checked: previous, disabled: false, note: null, error: result.message };
  }
  return { checked: result.value, disabled: false, note: null, error: null };
}

export interface LoginItemPorts {
  load: () => Promise<Result<LoginItemSetting>>;
  save: (enabled: boolean) => Promise<Result<boolean>>;
  render: (box: LoginItemBox) => void;
}

export interface LoginItemController {
  /** Reads the OS state; drawn only if nothing newer started meanwhile. */
  load: () => Promise<void>;
  /** Saves a click; ignored while another save is running. */
  choose: (enabled: boolean) => Promise<void>;
}

/** `ports.save` should not throw; if it does, it counts as a failed save. */
async function saveResult(ports: LoginItemPorts, enabled: boolean): Promise<Result<boolean>> {
  try {
    return await ports.save(enabled);
  } catch (error) {
    return { ok: false, message: error instanceof Error ? error.message : String(error) };
  }
}

export function loginItemController(ports: LoginItemPorts): LoginItemController {
  /** What the box showed before the click being saved; restored on failure. */
  let shown = false;
  let saving = false;
  /**
   * Bumped by every load and every click. A load draws only if no load or
   * click started after it: an older OS state never covers a newer one.
   */
  let generation = 0;

  const render = (box: LoginItemBox): void => {
    shown = box.checked;
    ports.render(box);
  };

  const load = async (): Promise<void> => {
    if (saving) {
      return;
    }
    const mine = ++generation;
    const result = await ports.load();
    if (!saving && mine === generation) {
      render(boxAfterLoad(result));
    }
  };

  const choose = async (enabled: boolean): Promise<void> => {
    if (saving) {
      return;
    }
    saving = true;
    ++generation;
    const previous = shown;
    try {
      ports.render(boxWhileSaving(enabled));
      render(boxAfterSave(previous, await saveResult(ports, enabled)));
    } finally {
      saving = false;
    }
  };

  return { load, choose };
}
