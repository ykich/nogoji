// The editor's guide and hint, which follow the 「この修正を記録する」
// checkbox. Pure: runs under node --test.

export interface EditorTexts {
  guide: string;
  hint: string;
}

const GUIDE_START = "右側（修正後）の文を、正しい文に修正してください。";

const RECORDING: EditorTexts = {
  guide: `${GUIDE_START}記録してから、この文で置き換えます。`,
  hint: "⌘Enter: 記録して置き換える　Esc: 戻る",
};

const NOT_RECORDING: EditorTexts = {
  guide: `${GUIDE_START}この文で置き換えます（記録はしません）。`,
  hint: "⌘Enter: 置き換える　Esc: 戻る",
};

export function editorTexts(record: boolean): EditorTexts {
  return record ? RECORDING : NOT_RECORDING;
}
