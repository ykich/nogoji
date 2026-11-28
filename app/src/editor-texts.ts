// The editor's guide and hint, which follow the 「この修正を記録する」
// checkbox (and leave recording out when there is no checkbox). Pure: runs
// under node --test.

export interface EditorTexts {
  guide: string;
  hint: string;
}

/** The checkbox as the editor shows it (see `ToggleState`). */
export interface RecordChoice {
  /** The checkbox exists (`feedback_enabled = true` in config.toml). */
  shown: boolean;
  checked: boolean;
}

const GUIDE_START = "右側（修正後）の文を、正しい文に修正してください。";
const HINT_REPLACE = "⌘Enter: 置き換える　Esc: 戻る";

const RECORDING: EditorTexts = {
  guide: `${GUIDE_START}記録してから、この文で置き換えます。`,
  hint: "⌘Enter: 記録して置き換える　Esc: 戻る",
};

const NOT_RECORDING: EditorTexts = {
  guide: `${GUIDE_START}この文で置き換えます（記録はしません）。`,
  hint: HINT_REPLACE,
};

/** No checkbox: recording does not exist, so the texts do not mention it. */
const NO_RECORDING: EditorTexts = {
  guide: `${GUIDE_START}この文で置き換えます。`,
  hint: HINT_REPLACE,
};

export function editorTexts(choice: RecordChoice): EditorTexts {
  if (!choice.shown) {
    return NO_RECORDING;
  }
  return choice.checked ? RECORDING : NOT_RECORDING;
}
