// Names shared with the Rust side (src-tauri/src/commands.rs, onboarding/commands.rs,
// session/mod.rs, ui_windows.rs).

export const COMMAND = {
  proofreadView: "proofread_view",
  proofreadApply: "proofread_apply",
  proofreadCancel: "proofread_cancel",
  proofreadRecord: "proofread_record",
  proofreadRecordEdits: "proofread_record_edits",
  proofreadSetRecordEdits: "proofread_set_record_edits",
  settingsGet: "settings_get",
  settingsSetHotkey: "settings_set_hotkey",
  settingsSetStrength: "settings_set_strength",
  settingsSetSelectAll: "settings_set_select_all",
  settingsSetKanaStyle: "settings_set_kana_style",
  settingsLoginItem: "settings_login_item",
  settingsSetLoginItem: "settings_set_login_item",
  settingsUserWords: "settings_user_words",
  settingsAddUserWord: "settings_add_user_word",
  settingsRemoveUserWord: "settings_remove_user_word",
  settingsShowLicenses: "settings_show_licenses",
  settingsClose: "settings_close",
  licensesText: "licenses_text",
  licensesClose: "licenses_close",
  onboardingStatus: "onboarding_status",
  onboardingStart: "onboarding_start",
  onboardingProgress: "onboarding_progress",
  onboardingCancel: "onboarding_cancel",
  onboardingAccessibility: "onboarding_accessibility",
  onboardingOpenAccessibility: "onboarding_open_accessibility",
  onboardingClose: "onboarding_close",
} as const;

export const EVENT = {
  proofreadView: "proofread:view",
  settingsOpened: "settings:opened",
} as const;

/** `[start, end)` in UTF-16 code units (Rust converts). Mirrors `diffview::Utf16Range`. */
export interface Utf16Range {
  start: number;
  end: number;
}

/** One side-by-side row. Mirrors `diffview::ViewRow`. */
export type DiffRow =
  | { kind: "unchanged"; left_line: number; right_line: number; text: string }
  | {
      kind: "changed";
      left_line: number;
      right_line: number;
      left: string;
      right: string;
      left_ranges: Utf16Range[];
      right_ranges: Utf16Range[];
    }
  | { kind: "removed"; left_line: number; text: string }
  | { kind: "added"; right_line: number; text: string }
  | { kind: "collapsed"; lines: number };

/** Mirrors `diffview::DiffView`. */
export interface DiffView {
  rows: DiffRow[];
  notes: string[];
  /** Show left_line / right_line (texts of two lines or more). */
  line_numbers: boolean;
}

/** What the proofread window shows. Mirrors `session::View`. */
export type ProofreadView =
  | { kind: "idle" }
  | { kind: "preparing" }
  | { kind: "processing" }
  | { kind: "unchanged"; notes: string[]; output: string }
  | { kind: "result"; diff: DiffView; output: string }
  | { kind: "notice"; message: string }
  | { kind: "problem"; message: string };

/** 修正の強さ. Mirrors `strength::Strength` (lowercase names). */
export type Strength = "conservative" | "strong";

/** Mirrors `commands::Settings`. */
export interface Settings {
  hotkey: HotkeySetting;
  strength: Strength;
  select_all_when_empty: boolean;
  /** 「ひらがなで書くのがふつうの語を、ひらがなにする」. */
  kana_style: boolean;
  /** The models run on the CPU: no GPU was found (Windows only), or config.toml turned it off. Absent counts as false. */
  cpu_only?: boolean;
  /** With `cpu_only`: the reason is `gpu_enabled = false` in config.toml. Absent counts as false. */
  gpu_off_in_config?: boolean;
}

/** Mirrors `commands::HotkeySetting`. */
export interface HotkeySetting {
  /** Form stored in config.toml, e.g. "Ctrl+Option+X". */
  hotkey: string;
  /** Form shown to the user, e.g. "⌃⌥X". */
  label: string;
}

export function requireElement<T extends HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (element === null) {
    throw new Error(`missing element #${id}`);
  }
  return element as T;
}

export { errorMessage } from "./outcome";
