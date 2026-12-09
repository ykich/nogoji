// The Japanese messages of the first-run window for the reasons Rust gives
// (`download::error::DownloadError`, `onboarding::StateError`), and the GB
// numbers they quote. Pure: runs under node --test.

import { errorMessage } from "./outcome.ts";
import type { Os } from "./os.ts";

/** Mirrors `download::error::NetworkCause`. */
export type NetworkCause =
  | "timeout"
  | "dns"
  | "connect"
  | "tls"
  | "too-many-redirects"
  | "not-https"
  | "proxy"
  | "protocol"
  | "read"
  | "other";
/** Mirrors `download::error::UnsafeReason`. */
export type UnsafeReason = "symlink" | "not-file" | "replaced" | "folder" | "folder-chain" | "synced" | "no-owners";

/** Mirrors `download::error::DownloadError`. */
export type DownloadError =
  | { kind: "network"; cause: NetworkCause }
  | { kind: "http-status"; status: number }
  | { kind: "size-mismatch"; expected: number; actual: number }
  | { kind: "hash-mismatch" }
  | { kind: "too-large"; max: number }
  | { kind: "cancelled" }
  | { kind: "not-enough-disk"; needed: number; available: number }
  | { kind: "unsafe-destination"; reason: UnsafeReason }
  | { kind: "zip-entry-missing" }
  | { kind: "zip-entry-size"; expected: number; actual: number }
  | { kind: "zip-invalid" }
  | { kind: "disk-full" }
  | { kind: "unsupported-file-system" }
  | { kind: "already-running" }
  | { kind: "internal" }
  | { kind: "io"; op: string };

/** Mirrors `onboarding::StateError`. */
export type StateError = { kind: "not-running" };

const BYTES_PER_TENTH_GB = 100_000_000;

/** Decimal GB with one decimal, as Finder counts: `1649142384` -> `1.6`. */
export function gb(bytes: number, rounding: "round" | "ceil" | "floor" = "round"): string {
  return (Math[rounding](bytes / BYTES_PER_TENTH_GB) / 10).toFixed(1);
}

const RETRY = "「もう一度」を押してください。";
const CHECK_CONNECTION = `インターネットへの接続を確かめてから、${RETRY}`;
/** Q133: shown with the folder, not followed by "check the folder". */
const FOLDER_CHAIN =
  "モデルのフォルダか、その上のフォルダを、ほかのユーザーが置き換えられるため、保存しませんでした。別のフォルダを models_dir に指定してください。";
/** Q133: the folder is in a cloud sync root (Windows); shown with the folder. */
const SYNCED =
  "models_dir が OneDrive などの同期フォルダの中にあるため、使えません。同期されないフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。";
/** Q133: the drive ignores ownership (macOS) or is removable or on the
 * network (Windows); shown with the folder. */
const NO_OWNERS: Readonly<Record<Os, string>> = {
  mac: "models_dir のドライブは「所有権を無視」の設定になっていて、ほかのユーザーもモデルを置き換えられるため、使えません。Finder の「情報を見る」でこの設定を外すか、内蔵のディスクのフォルダを指定してください。",
  windows:
    "models_dir が外付けのドライブかネットワークの場所にあり、ほかの人もモデルを置き換えられるため、使えません。内蔵のディスクのフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。",
};
const NOT_AS_EXPECTED = `届いたファイルが、予定のものと違いました。そのファイルは使っていません。${RETRY}`;

function networkMessage(cause: NetworkCause): string {
  switch (cause) {
    case "timeout":
      return `ダウンロードが途中で止まりました。${CHECK_CONNECTION}`;
    case "proxy":
      return `プロキシを通して接続できませんでした。プロキシの設定と、インターネットへの接続を確かめてから、${RETRY}`;
    case "read":
      return `ダウンロードの途中で接続が切れました。${CHECK_CONNECTION}`;
    case "too-many-redirects":
    case "not-https":
      return `ダウンロード元の応答がおかしいので、止めました。${CHECK_CONNECTION}`;
    default:
      return `ダウンロード元に接続できませんでした。${CHECK_CONNECTION}`;
  }
}

function unsafeReason(reason: UnsafeReason): string {
  switch (reason) {
    case "symlink":
      return "保存先がシンボリックリンクになっているので、保存しませんでした。";
    case "not-file":
      return "保存先がファイルではない（フォルダなど）ので、保存しませんでした。";
    case "replaced":
      return "保存の途中で、ファイルがほかから置き換えられました。そのファイルは使っていません。";
    case "folder":
      return "モデルのフォルダがあなたのものでないか、ほかのユーザーも書き込めるので、保存しませんでした。";
    default:
      return "保存先が安全でないので、保存しませんでした。";
  }
}

function isKinded(error: unknown): error is { kind: string } {
  return typeof error === "object" && error !== null && typeof (error as { kind?: unknown }).kind === "string";
}

/**
 * The Japanese message for a reason from Rust (a `DownloadError`, a
 * `StateError`, or anything else thrown). `modelsDir` is shown where the
 * user must check the folder.
 */
export function messageFor(error: unknown, modelsDir: string, os: Os): string {
  if (!isKinded(error)) {
    return errorMessage(error);
  }
  const known = error as DownloadError | StateError;
  switch (known.kind) {
    case "network":
      return networkMessage(known.cause);
    case "http-status":
      return `ダウンロード元がファイルを渡しませんでした（HTTP ${known.status}）。時間をおいてから、${RETRY}`;
    case "size-mismatch":
    case "hash-mismatch":
    case "too-large":
    case "zip-entry-missing":
    case "zip-entry-size":
    case "zip-invalid":
      return NOT_AS_EXPECTED;
    case "cancelled":
      return "ダウンロードを中止しました。";
    case "not-enough-disk":
      return `ディスクの空きが足りません。約 ${gb(known.needed, "ceil")} GB 必要ですが、空きは約 ${gb(known.available, "floor")} GB です。空きを作ってから、${RETRY}`;
    case "unsafe-destination":
      if (known.reason === "folder-chain") {
        return `${FOLDER_CHAIN}いまのフォルダ: ${modelsDir}`;
      }
      if (known.reason === "synced") {
        return `${SYNCED}いまのフォルダ: ${modelsDir}`;
      }
      if (known.reason === "no-owners") {
        return `${NO_OWNERS[os]}いまのフォルダ: ${modelsDir}`;
      }
      return `${unsafeReason(known.reason)}モデルのフォルダを確かめてください: ${modelsDir}`;
    case "disk-full":
      return `保存の途中でディスクがいっぱいになりました。空きを作ってから、${RETRY}`;
    case "unsupported-file-system":
      // The volume cannot tell files apart (Windows: FAT32, exFAT).
      return `モデルのフォルダがあるドライブの形式（FAT32 や exFAT など）では、ファイルの入れ替わりに気づけません。そのため、保存しませんでした。config.toml の models_dir に、NTFS のドライブ（ふつうは C: ドライブ）のフォルダを指定してください。そこにはダウンロードしないので、モデルを自分で置いてください。書き換えたら nogoji を起動し直してください。いまのフォルダ: ${modelsDir}`;
    case "already-running":
      return "ダウンロードはもう始まっています。";
    case "not-running":
      return "ダウンロードは動いていません。";
    case "internal":
      return `内部エラーでダウンロードが止まりました。${RETRY}何度も止まるときは、nogoji を起動し直してください。`;
    case "io":
      return `ファイルを保存できませんでした。モデルのフォルダを確かめてください: ${modelsDir}\n${RETRY}`;
    default:
      return `ダウンロードできませんでした（${(known as { kind: string }).kind}）。${RETRY}`;
  }
}
