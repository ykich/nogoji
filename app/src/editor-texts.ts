// The editor's guide and hint, which follow the 「この修正を記録する」
// checkbox (and leave recording out when there is no checkbox). Pure: runs
// under node --test.

import { KEY_LABELS, type Os } from "./os.ts";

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
const HINT_LEAVE = "　Esc: 戻る";

/** The 「手で修正する…」 button, with its shortcut. */
export function recordButtonLabel(os: Os): string {
  return `手で修正する…（${KEY_LABELS[os].edit}）`;
}

export function editorTexts(choice: RecordChoice, os: Os): EditorTexts {
  const confirm = KEY_LABELS[os].confirm;
  if (!choice.shown) {
    // No checkbox: recording does not exist, so the texts do not mention it.
    return { guide: `${GUIDE_START}この文で置き換えます。`, hint: `${confirm}: 置き換える${HINT_LEAVE}` };
  }
  if (choice.checked) {
    return {
      guide: `${GUIDE_START}記録してから、この文で置き換えます。`,
      hint: `${confirm}: 記録して置き換える${HINT_LEAVE}`,
    };
  }
  return {
    guide: `${GUIDE_START}この文で置き換えます（記録はしません）。`,
    hint: `${confirm}: 置き換える${HINT_LEAVE}`,
  };
}
