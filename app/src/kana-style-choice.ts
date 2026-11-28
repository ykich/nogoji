// What the 「ひらがなで書くのがふつうの語を、ひらがなにする」 checkbox shows
// before and after a save. Pure: runs under node --test.
//
// Rust writes config.toml (`kana_style`) and tells the worker; the next
// proofread uses the new value, whatever 修正の強さ is.

export interface KanaStyleState {
  /** The value config.toml holds; shown again if a save fails. */
  saved: boolean;
  checked: boolean;
  /** Shown under the checkbox while set. */
  error: string | null;
}

export type SaveResult = { ok: true; value: boolean } | { ok: false; message: string };

/** The state for a value read from `settings_get` (or just saved). */
export function shown(saved: boolean): KanaStyleState {
  return { saved, checked: saved, error: null };
}

/** Only a change from the saved value is sent to Rust. */
export function needsSave(saved: boolean, wanted: boolean): boolean {
  return saved !== wanted;
}

/** Rust keeps the old value when the save fails. */
export function afterSave(saved: boolean, result: SaveResult): KanaStyleState {
  if (result.ok) {
    return shown(result.value);
  }
  return { ...shown(saved), error: result.message };
}
