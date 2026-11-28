// What the 「この修正を記録する」 checkbox means for ⌘Enter and after the
// saved state is loaded. Pure: runs under node --test.
//
// The checkbox exists only with `feedback_enabled = true` in config.toml
// (Rust says so through `proofread_record_edits`). Without it nothing is
// recorded, and Rust refuses to write feedback.jsonl even if asked.

/** What `proofread_record_edits` returns. Mirrors `commands::RecordSetting`. */
export interface RecordSetting {
  /** `feedback_enabled` in config.toml: the editor offers 「この修正を記録する」. */
  enabled: boolean;
  /** The checkbox as last left; always false when not `enabled`. */
  checked: boolean;
}

/** Arguments of `proofread_record`: the text and the checkbox as shown. */
export interface RecordRequest {
  gold: string;
  record: boolean;
}

export type LoadResult = { ok: true; value: RecordSetting } | { ok: false; message: string };

export interface ToggleState {
  /** The checkbox is in the editor (feedback is enabled). */
  shown: boolean;
  checked: boolean;
  disabled: boolean;
  /** Shown in the editor while set. */
  problem: string | null;
}

/** A hidden checkbox never records, whatever its `checked` says. */
export function recordRequest(gold: string, toggle: ToggleState): RecordRequest {
  return { gold, record: toggle.shown && toggle.checked };
}

const LOAD_FAILED = "編集欄の設定を読み込めませんでした。この文で置き換えることはできます。";

/**
 * A failed load leans to no checkbox and no recording: it is not known
 * whether recording is enabled at all.
 */
export function toggleAfterLoad(result: LoadResult): ToggleState {
  if (!result.ok) {
    return { shown: false, checked: false, disabled: true, problem: `${LOAD_FAILED}\n${result.message}` };
  }
  if (!result.value.enabled) {
    return { shown: false, checked: false, disabled: true, problem: null };
  }
  return { shown: true, checked: result.value.checked, disabled: false, problem: null };
}
