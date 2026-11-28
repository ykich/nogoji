# nogoji 自動の確認（A・B・C）

人が画面を見なくても、変更が壊していないかを確かめるための 3 つの確認です。人が試す手順は `TESTING.md` にあります。

| | 何を確かめるか | コマンド | 時間 | ネットワーク |
|---|---|---|---|---|
| A | ウィンドウのページ（html）の表示と操作 | `cd app && pnpm -s e2e` | 約 10 秒 | 使わない |
| B | ダウンロードの仕組みを、本物の URL で通す | `cd app/src-tauri && cargo test -q real_network -- --ignored --nocapture` | 回線しだい（約 151 MB） | 使う |
| C | アプリを起動して、ログの行を確かめる | `python3 tools/launch_check.py`（リポジトリのルートで） | 約 20 秒 | 使わない |

A と C は、変更のたびに回してかまいません。B はネットワークを使うので、人が回します。

## A. ページの確認（Playwright）

ブラウザの中で、ウィンドウのページを開いて操作します。Rust の代わりに、偽の backend（Rust 側の役をする部分）が答えます。

- ブラウザは WebKit（アプリの WKWebView に近い）を、画面に出さずに動かします。
- `@playwright/test` は `1.62.1` に固定しています。入っているブラウザ（`~/Library/Caches/ms-playwright/webkit-2336`）に合う版です。版を上げるときは、ブラウザも合う版を入れます（`pnpm exec playwright install webkit`、約 100 MB）。
- ページは vite の開発サーバー（ポート 14291）から読みます。`pnpm tauri dev` の 1420 とは別なので、同時に動かせます。
- `pnpm test`（node --test）とは別のコマンドです。
- 失敗したときの記録は `node_modules/.cache/nogoji-e2e/` に出ます（git の対象外）。

### 偽の IPC の作り方

ページは `invoke` だけで Rust と話します。そこで、ページのスクリプトより前に 2 つのスクリプトを入れます（`e2e/fake-tauri.ts`）。

1. `@tauri-apps/api` の公式の `mockIPC`（`mocks.cjs` をそのまま読む）。`window.__TAURI_INTERNALS__` を作り、イベント（`listen`）も受けます。
2. 筋書きどおりに答える偽の backend。ページの中に置くので、Rust が返す `{ kind: … }` のエラーが、そのままの形でページに届きます。

テストは `page.evaluate` で、偽の backend の状態を変えたり、呼ばれたコマンドの記録を読んだりします。知らないコマンドが呼ばれたときや、ページでエラーが出たときは、テストを失敗にします。

### 確かめていること

| ファイル | 内容 |
|---|---|
| `e2e/onboarding-download.spec.ts` | 同意の部分（大きさ・ダウンロード元・ネットワークの一文）。押すまで `onboarding_start` を呼ばない。バーが 3 つのファイルと SudachiDict の取り出しを進む。終わったあとの「準備できました…」。終わって、読み込みが済み、許可があれば問い合わせ（polling）が止まる。「中止」→「もう一度」。「置き換えます」の行 |
| `e2e/onboarding-errors.spec.ts` | 止まった理由の日本語（接続の時間切れ・ハッシュ違い・ディスク不足の GB の数・保存先が安全でないときのフォルダ）。開始を断られたとき。アクセシビリティの状態が「まだ」から「許可されています」に変わる |
| `e2e/onboarding-polling.spec.ts` | 前にあるときは 500 ms ごと、ほかのアプリが前のときは 2 秒ごと、隠れている間は問い合わせない。失敗が続くと間をあける（1・2・4 秒…） |
| `e2e/pages.spec.ts` | 設定とライセンスのウィンドウが開き、主な部分が出る |
| `e2e/proofread-editor.spec.ts` | 「手で修正する」の編集欄（⌘E）。`feedback_enabled` がオフ（既定）なら「この修正を記録する」が出ず、案内に「記録」の語がなく、⌘Enter は `record: false` を送る。オンなら保存した状態でチェックが出て、⌘Enter はその状態を送り、外すと保存して案内が変わる |

時間は Playwright の偽の時計で進めるので、間隔はぴったり測れて、待ち時間もかかりません。フォーカスと「隠れた」状態は、`blur`・`focus`・`visibilitychange` のイベントをテストから送って再現します（本物のウィンドウの切り替えではありません）。

## B. 本物のネットワークでのダウンロード（Rust）

`src-tauri/src/download/tests/real_network.rs` です。ふだんの `cargo test` では飛ばします（`#[ignore]`）。

- 本物の通信（HTTPS）とジョブで、`assets.rs` に固定した URL から 2 つだけ取ります。zenz（約 74 MB）と SudachiDict の zip（約 77 MB、中の `system.dic` を取り出す）です。
- 1.5 GB の修正用モデルは取りません。
- システムの一時フォルダに新しいフォルダを作り、終わったら消します。
- 確かめること:
  - ジョブが Done で終わる
  - 2 つのファイルが予定の大きさである（ハッシュはジョブが確かめ済み）
  - `.part` と zip が残っていない
  - もう一度計画すると、取るものがない

## C. 起動してログを読む

`tools/launch_check.py`（Python の標準ライブラリだけ）です。

1. `cargo build` で `app/src-tauri/target/debug/nogoji` を作る（`--no-build` で今あるものを使う）
2. システムの一時フォルダに、新しい data フォルダを作る
3. `NOGOJI_NO_DIALOGS=1` と `NOGOJI_DATA_DIR=<そのフォルダ>` を付けて起動する（ほかの `NOGOJI_*` は外す）
4. `ready` の行を待ち、そのあと場面ごとの行を待つ
5. 自分で起動した PID だけを止める（SIGTERM、10 秒で止まらなければ SIGKILL）
6. ログの行を確かめ、場面ごとに PASS / FAIL を出す。作ったフォルダだけを消す（`--keep` で残す）

| 場面 | 用意 | 期待する結果 |
|---|---|---|
| `missing` | 空の data フォルダ | `onboarding: files missing assets=3 bytes=1649142384; …`、`dialog suppressed (NOGOJI_NO_DIALOGS): first-run window`。`download: start` と `panic at` の行はない。`models` は空で 0700 |
| `present` | 一時の data フォルダの `models/` に、3 つのファイル（下の「`present` のファイル」）を既定の名前でシンボリックリンクする | `onboarding:` の行はない。`engine: models ready load_ms=…` が出る（最大 120 秒待つ）。`engine: load failed`・`panic at`・`dialog suppressed` の行はない |

注意:

- いつもの data フォルダ（`~/Library/Application Support/nogoji`）と `~/Library/LaunchAgents` には書き込みません。いつもの data フォルダを読むのは、`--models-dir` でそこを渡したときだけです。デバッグ版は、起動時にログイン項目を見ません（ログに `login_item at startup: skipped (debug build)`）。
- 起動している数秒の間、メニューバーにアイコンが出て、ショートカット（`⌃⌥X`）をこのアプリが持ちます。いつもの nogoji が動いていると、`registered=false` になることがあります（確かめの対象外）。
- WebKit 自身のキャッシュ（`~/Library/WebKit`・`~/Library/Caches`）は、`NOGOJI_DATA_DIR` では分けられません。この 2 つの場面では、ウィンドウを開きません。

### `present` のファイル

`present` は、次の 3 つのファイルが必要です。名前は、アプリが初めての起動でダウンロードしたあとの `models` フォルダと同じです。

| ファイル | 中身 | 大きさ（バイト） |
|---|---|---|
| `zenz-v3.2-small-Q5_K_M.gguf` | 段階1 のモデル | 73,871,936 |
| `nogoji-proofread-v1-Q8_0.gguf` | 段階2 のモデル | 1,498,332,544 |
| `system.dic` | 辞書（SudachiDict core 20261015） | 202,236,003 |

- ビルドと起動の前に、3 つをまとめて確かめます。ないファイル・ふつうのファイルでないもの・大きさの違うファイルがあれば、全部を 1 つの FAIL にまとめて出します。このときは、何もビルドも起動もしません。
- `missing` だけなら、ファイルは要りません（`python3 tools/launch_check.py missing`）。
- ファイルの場所は、次の順に決めます。先に当てはまったものを使います。
  1. 辞書だけ: `--system-dic <パス>`。なければ環境変数 `NOGOJI_TEST_SYSTEM_DIC=<パス>`
  2. 3 つとも: `--models-dir <フォルダ>`。なければ環境変数 `NOGOJI_TEST_MODELS_DIR=<フォルダ>`。フォルダの中の、上の表の名前のファイルを使います
  3. どれも指定しないとき（開発用で、なくてもよい）: リポジトリの `models/` にある 2 つのモデルと、`eval/.venv` の `sudachidict_core` にある辞書
- 例えば `--models-dir` と `NOGOJI_TEST_SYSTEM_DIC` の両方があれば、モデルは `--models-dir` から、辞書は `NOGOJI_TEST_SYSTEM_DIC` から取ります。
- 指定したパスにファイルがないときは、FAIL にします。ほかの場所のファイルで代わりにしません。
- `--check-sources` を付けると、ファイルを探して確かめるだけで終わります。ビルドも起動もしません。ファイルごとに、パスと、どの指定から来たかを出します。そろっていれば終了コード 0、足りなければ 1 です。`tools/release_build.sh` は、ビルドの前にこれを回します。
  ```sh
  python3 tools/launch_check.py --check-sources --models-dir <フォルダ>
  ```

### ファイルの手に入れ方

公開のリポジトリには、`models/` と `eval/` がありません。次のどちらかで用意します。

- アプリを初めて起動して、ダウンロードを済ませる。そのあと、data フォルダの `models` を渡します。
  ```sh
  python3 tools/launch_check.py --models-dir ~/Library/Application\ Support/nogoji/models
  ```
  このフォルダは読むだけです。一時フォルダの中に、ここのファイルへのシンボリックリンクを作るだけで、ファイルを書き換えたり消したりしません。`config.toml` でファイルの名前を変えていると、上の表の名前では見つかりません。
- `app/src-tauri/src/download/assets.rs` にある URL から、自分でダウンロードする。1 つのフォルダに、上の表の名前で置きます。

  | assets.rs の定数 | ダウンロードされるもの | 置く名前 |
  |---|---|---|
  | `ZENZ` | `ggml-model-Q5_K_M.gguf` | `zenz-v3.2-small-Q5_K_M.gguf`（名前を変える） |
  | `PROOFREAD` | `nogoji-proofread-v1-Q8_0.gguf` | そのまま |
  | `SUDACHI_DICT` | `sudachi-dictionary-20261015-core.zip` | zip の中の `sudachi-dictionary-20261015/system_core.dic` を取り出し、`system.dic` に名前を変える |

  中身は `shasum -a 256 <ファイル>` で確かめられます。正しい値は assets.rs の `sha256` です。辞書の値は `zip_entry` の中の `sha256` です（zip そのものの値ではありません）。

辞書だけを別に持っているときは、`--system-dic` で渡せます。例えば `pip install sudachidict_core==20261015` で入る `sudachidict_core/resources/system.dic` や、zip の中の `system_core.dic` です。名前は変えなくてかまいません（リンクは `system.dic` の名前で作ります）。

## 人が確かめること

次のことは、A・B・C では確かめられません。`TESTING.md` の手順で、人が試します。

| こと | 理由 | 手順 |
|---|---|---|
| ほかのアプリでショートカットを押したときの動き | 本物のキー入力と、最前面のアプリが要る | 4.2、4.9 |
| アクセシビリティの許可 | システム設定で人がオンにする | 2、4.16 の FR12 |
| メニューバーのメニュー | 本物のメニューの操作が要る | 4.1、4.16 の FR2・FR3 |
| 1.5 GB を含む、本物のダウンロード全体 | 時間と通信量がかかる | 4.16 の FR5〜FR10 |
| 本物のウィンドウの切り替え（前・後ろ・閉じる） | A はイベントを送って再現しているだけ | 4.16 の FR9 |
