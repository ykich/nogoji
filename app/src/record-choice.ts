// What the 「この修正を記録する」 checkbox means for ⌘Enter and after the
// saved state is loaded. Pure: runs under node --test.

/** Arguments of `proofread_record`: the text and the checkbox as shown. */
export interface RecordRequest {
  gold: string;
  record: boolean;
}

export function recordRequest(gold: string, checked: boolean): RecordRequest {
  return { gold, record: checked };
}

export type LoadResult = { ok: true; value: boolean } | { ok: false; message: string };

export interface ToggleState {
  checked: boolean;
  disabled: boolean;
  /** Shown in the editor while set. */
  problem: string | null;
}

const LOAD_FAILED = "「この修正を記録する」の設定を読み込めませんでした。チェックを外しています。";

/** A failed load leans to not recording; the user can still check the box. */
export function toggleAfterLoad(result: LoadResult): ToggleState {
  if (result.ok) {
    return { checked: result.value, disabled: false, problem: null };
  }
  return { checked: false, disabled: false, problem: `${LOAD_FAILED}\n${result.message}` };
}
