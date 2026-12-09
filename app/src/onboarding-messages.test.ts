// Run with `pnpm test`. Byte counts are the real assets' (download/assets.rs).
import assert from "node:assert/strict";
import { test } from "node:test";

import { gb, messageFor, type DownloadError } from "./onboarding-messages.ts";

const DIR = "/Users/u/Library/Application Support/nogoji/models";
const DOWNLOAD_BYTES = 73_871_936 + 1_498_332_544 + 76_937_904;
const PEAK_BYTES = DOWNLOAD_BYTES + 202_236_003 + 268_435_456;

test("sizes are decimal GB with one decimal, rounded the safe way", () => {
  assert.equal(gb(DOWNLOAD_BYTES), "1.6");
  assert.equal(gb(PEAK_BYTES, "ceil"), "2.2");
  assert.equal(gb(2_119_813_843, "floor"), "2.1");
  assert.equal(gb(0), "0.0");
});

const EVERY_ERROR: DownloadError[] = [
  { kind: "network", cause: "timeout" },
  { kind: "http-status", status: 404 },
  { kind: "size-mismatch", expected: 2, actual: 1 },
  { kind: "hash-mismatch" },
  { kind: "too-large", max: 2 },
  { kind: "cancelled" },
  { kind: "not-enough-disk", needed: 2_119_813_843, available: 1_049_000_000 },
  { kind: "unsafe-destination", reason: "symlink" },
  { kind: "zip-entry-missing" },
  { kind: "zip-entry-size", expected: 2, actual: 1 },
  { kind: "zip-invalid" },
  { kind: "disk-full" },
  { kind: "unsupported-file-system" },
  { kind: "already-running" },
  { kind: "internal" },
  { kind: "io", op: "write" },
];

test("an odd answer from the server says so plainly", () => {
  assert.equal(
    messageFor({ kind: "network", cause: "not-https" }, DIR, "mac"),
    "ダウンロード元の応答がおかしいので、止めました。インターネットへの接続を確かめてから、「もう一度」を押してください。",
  );
});

test("a failed write names no internal step, only the folder", () => {
  assert.equal(
    messageFor({ kind: "io", op: "write" }, DIR, "mac"),
    `ファイルを保存できませんでした。モデルのフォルダを確かめてください: ${DIR}\n「もう一度」を押してください。`,
  );
});

test("every download error has a Japanese message, never the raw kind", () => {
  for (const error of EVERY_ERROR) {
    const message = messageFor(error, DIR, "mac");
    assert.ok(/[ぁ-ん]/.test(message), error.kind);
    assert.ok(!message.includes(`（${error.kind}）`), error.kind);
  }
  assert.equal(messageFor({ kind: "not-running" }, DIR, "mac"), "ダウンロードは動いていません。");
  assert.equal(messageFor({ kind: "already-running" }, DIR, "mac"), "ダウンロードはもう始まっています。");
});

test("not enough disk gives the needed and the free GB", () => {
  assert.equal(
    messageFor({ kind: "not-enough-disk", needed: 2_119_813_843, available: 1_049_000_000 }, DIR, "mac"),
    "ディスクの空きが足りません。約 2.2 GB 必要ですが、空きは約 1.0 GB です。空きを作ってから、「もう一度」を押してください。",
  );
});

test("network problems say to check the connection and retry", () => {
  for (const cause of ["timeout", "dns", "connect", "tls", "read", "other", "not-https"] as const) {
    const message = messageFor({ kind: "network", cause }, DIR, "mac");
    assert.ok(message.endsWith("インターネットへの接続を確かめてから、「もう一度」を押してください。"), cause);
  }
  assert.equal(
    messageFor({ kind: "network", cause: "timeout" }, DIR, "mac"),
    "ダウンロードが途中で止まりました。インターネットへの接続を確かめてから、「もう一度」を押してください。",
  );
  assert.ok(/^プロキシを通して接続できませんでした。.*「もう一度」/.test(messageFor({ kind: "network", cause: "proxy" }, DIR, "mac")));
});

test("a file that is not the expected one was not used", () => {
  for (const kind of ["hash-mismatch", "size-mismatch", "too-large", "zip-invalid"] as const) {
    const error = { kind, expected: 2, actual: 1, max: 2 } as DownloadError;
    assert.equal(
      messageFor(error, DIR, "mac"),
      "届いたファイルが、予定のものと違いました。そのファイルは使っていません。「もう一度」を押してください。",
    );
  }
});

test("an unsafe destination names the reason and shows the models folder", () => {
  for (const reason of ["symlink", "not-file", "replaced", "folder"] as const) {
    const message = messageFor({ kind: "unsafe-destination", reason }, DIR, "mac");
    assert.ok(message.endsWith(`モデルのフォルダを確かめてください: ${DIR}`), reason);
  }
  assert.ok(messageFor({ kind: "unsafe-destination", reason: "symlink" }, DIR, "mac").startsWith("保存先がシンボリックリンク"));
});

test("a folder above the models folder that others can replace asks for another models_dir", () => {
  assert.equal(
    messageFor({ kind: "unsafe-destination", reason: "folder-chain" }, DIR, "mac"),
    `モデルのフォルダか、その上のフォルダを、ほかのユーザーが置き換えられるため、保存しませんでした。別のフォルダを models_dir に指定してください。いまのフォルダ: ${DIR}`,
  );
});

test("a models folder in a sync root asks for a folder that is not synced", () => {
  assert.equal(
    messageFor({ kind: "unsafe-destination", reason: "synced" }, DIR, "mac"),
    `models_dir が OneDrive などの同期フォルダの中にあるため、使えません。同期されないフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。いまのフォルダ: ${DIR}`,
  );
});

test("a drive that ignores ownership is named, with the Finder setting as the way out", () => {
  assert.equal(
    messageFor({ kind: "unsafe-destination", reason: "no-owners" }, DIR, "mac"),
    `models_dir のドライブは「所有権を無視」の設定になっていて、ほかのユーザーもモデルを置き換えられるため、使えません。Finder の「情報を見る」でこの設定を外すか、内蔵のディスクのフォルダを指定してください。いまのフォルダ: ${DIR}`,
  );
});

test("on Windows a removable or network drive is named, with an internal disk as the way out", () => {
  const dir = "C:\\Users\\u\\AppData\\Local\\nogoji\\models";
  assert.equal(
    messageFor({ kind: "unsafe-destination", reason: "no-owners" }, dir, "windows"),
    `models_dir が外付けのドライブかネットワークの場所にあり、ほかの人もモデルを置き換えられるため、使えません。内蔵のディスクのフォルダ（既定は %LOCALAPPDATA%\\nogoji\\models）を指定してください。いまのフォルダ: ${dir}`,
  );
  // The other texts do not depend on the OS.
  assert.equal(
    messageFor({ kind: "unsafe-destination", reason: "synced" }, dir, "windows"),
    messageFor({ kind: "unsafe-destination", reason: "synced" }, dir, "mac"),
  );
});

test("a drive that cannot tell files apart is named by its format, with NTFS as the way out", () => {
  const message = messageFor({ kind: "unsupported-file-system" }, DIR, "mac");
  assert.ok(message.includes("FAT32 や exFAT"), message);
  assert.ok(message.includes("ファイルの入れ替わりに気づけません。"), message);
  assert.ok(message.includes("NTFS のドライブ"), message);
  assert.ok(message.includes("そこにはダウンロードしないので、モデルを自分で置いてください。"), message);
  assert.ok(message.includes("書き換えたら nogoji を起動し直してください。"), message);
  assert.ok(message.endsWith(`いまのフォルダ: ${DIR}`), message);
});

test("anything else thrown is shown as it is", () => {
  assert.equal(messageFor("window gone", DIR, "mac"), "window gone");
  assert.equal(messageFor(new Error("boom"), DIR, "mac"), "boom");
});
