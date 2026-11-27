# nogoji-core

nogoji の、モデルに依存しない部品です。Python の試作（`eval/nogoji_eval`）と同じ結果を出します。

| 部品 | 公開している関数 | 元にした Python |
| --- | --- | --- |
| 保護範囲（コードブロック・インラインコード・URL） | `protected_spans` | `zenz_text.protected_spans` |
| 入力の分割（全文・行・文） | `split_pieces` / `split_sentence_spans` | `text_split` |
| 変更の取り出しと当てはめ | `changes` / `apply_edits` | `scoring.changes` / `zenz_text.apply_edits` |
| 段階2 の出力の絞り込み | `final_output`（`normalize_output` → `is_wrapped_output` → `filter_edits`） | `stage2_filter` / `pipeline.final_output` |
| 読み（strict の絞り込み用） | `Reading` / `SudachiReading` | `zenz_reading.Analyzer.reading` |
| 形態素（段階1 の zenz 用。nogoji-model が使う） | `SudachiReading::tokenize` → `Morpheme` | `zenz_reading.Analyzer.tokenize` |
| 辞書の引き（romaji 段階の、隣の漢字語の別の読み） | `SudachiReading::lookup` → (表記, 読み) の並び | SudachiPy の `Dictionary.lookup`（`romaji_fix.ReadingLookup`） |
| 左右に並べる差分の表示用モデル | `side_by_side` | なし（新規） |

## 位置の単位

位置は、すべて **文字（Unicode スカラー値）の番号** です。Python の `str` の添字と同じです。
UTF-8 のバイト位置でも、JavaScript の文字列の添字（UTF-16）でもありません。
例えば `"😀あ"` の「あ」は、Rust・Python では 1 番目、JavaScript の `"😀あ".indexOf("あ")` では 2 番目です。

Rust 側では UTF-16 の位置を返しません。TypeScript 側で、次のどちらかの方法で扱ってください。

```ts
// 1. 文字の配列にしてから切り出す（いちばん簡単）
const chars = Array.from(line);               // コードポイントごとに分かれる
const changed = chars.slice(range.start, range.end).join("");

// 2. UTF-16 の位置に直す（DOM の Range や selection に渡すとき）
function toUtf16(line: string, scalarIndex: number): number {
  let utf16 = 0;
  let scalar = 0;
  for (const ch of line) {                      // for...of もコードポイントごとに回る
    if (scalar === scalarIndex) break;
    utf16 += ch.length;                         // サロゲートペアなら 2
    scalar += 1;
  }
  return utf16;
}
```

## 本番の設定

`FilterOptions::default()` が本番の設定です（1か所の変更は 2 文字まで、strict なし）。
Python の `q_infer.py --filtered-out` と同じです。この設定では、読み（Sudachi）は使いません。

`final_output` の結果が `Stage2Status::Empty`（出力が空）か `Stage2Status::Wrapped`（前置きなどの付け足しあり）のとき、
`text` は選り分けていない出力のままです（Python と同じ）。アプリでは `accepted_text()` が `None` なら、段階1 の出力を使ってください。

## 左右に並べる差分（`side_by_side`）

`side_by_side(修正前, 修正後)` は `SideBySideDiff` を返します。serde で JSON にでき、各行は `kind` で種類が分かります。

| 欄 | 意味 |
| --- | --- |
| `rows` | 表示する行。`unchanged` / `changed` / `removed` / `added` / `collapsed`（たたんだ行） |
| `total_lines` | たたむ前の行数（左右に並べた行の数） |
| `collapsed` | `total_lines` が 20 を超えたので、変更のない行をたたんだか |
| `trailing_newline_changed` | 末尾の改行の有無だけが左右で違うか（行には出ない。CRLF と LF の違いは数えない） |

- `changed` の行の `left_ranges` と `right_ranges` は同じ長さで、同じ番号どうしが組です。
- 行の中で挿入だけ・削除だけのところは、反対側に長さ 0 の範囲（`start == end`）が入ります。
  例: `side_by_side("ab", "abc")` は `left_ranges: [{start: 2, end: 2}]`、`right_ranges: [{start: 2, end: 3}]`。
  UI では、長さ 0 の範囲の位置にカーソル幅の印を描きます。
- 20 行を超えると、変更のある行と前後 1 行だけを残します。隠した行は `collapsed`（`lines` に行数）1行にまとまります。

### 「変更なし」の見分け方

`rows` が空かどうかでは見分けられません。20 行を超える同じ文どうしでは、`rows` は `collapsed` 1行だけになるからです。

```rust
let text = (1..=40).map(|n| format!("{n}行目")).collect::<Vec<_>>().join("\n");
let diff = side_by_side(&text, &text);
// diff.rows == [Collapsed { lines: 40 }]、diff.total_lines == 40、diff.collapsed == true
```

変更がないことは、次の両方で判定してください。

- `rows` に `changed` / `removed` / `added` が1つもない
- `trailing_newline_changed` が `false`

## 読み（Sudachi）の使い方

- 辞書は `SudachiReading::open` で **アプリの起動時に1回だけ** 開きます。開くのに時間とメモリ（約 200MB）がかかるためです。
- 開いたものは `Arc<SudachiReading>`（または `Arc<dyn Reading>`）にして、アプリの状態に持ちます。
  `Reading` は `Send + Sync` なので、スレッドをまたいで共有できます。
- strict の絞り込みは、漢字が絡む変更1か所ごとに、**文全体を 2 回解析** します（変更後の文と元の文）。
  最後に、残った変更をまとめて当てた文でも、もう 2 回解析します。変更が多い長い文では遅くなります。
- sudachi.rs は、**49,149 バイト（UTF-8）を超える入力** を解析できません（`InputTooLong`）。
  日本語だけなら約 16,000 文字です。この長さを超えると読みがエラーになり、漢字が絡む変更はすべて `reading_error` で戻ります。
  SudachiPy も同じ sudachi.rs を使うので、Python でも同じ結果です。
- 読みのエラー（`ReadingError`）は、元のエラーを `std::error::Error::source()` で返します。

## Sudachi の辞書

`SudachiReading::open(path)` に、SudachiDict の `system.dic` のパスを渡します。辞書（約 200MB）はリポジトリに入れません。
検証で使った辞書は `sudachidict-core 20261015`（SudachiPy 0.7.0）です。場所は次のコマンドで分かります。

```sh
cd eval && uv run --group zenz python -c "import sudachidict_core, os; print(os.path.join(os.path.dirname(sudachidict_core.__file__), 'resources', 'system.dic'))"
```

sudachi.rs は v0.7.0（コミット `5de0410`）に固定しています。`sudachi` フィーチャー（既定で有効）を外すと、Sudachi なしでビルドできます。

## テスト

```sh
. "$HOME/.cargo/env"
cargo test -p nogoji-core                                   # 普通のテスト（辞書も data/ も要らない）
cargo test -p nogoji-core -- --include-ignored --nocapture  # 下の2つも含めて全部
```

`--nocapture` を付けると、Python との一致件数（例: `changes: 2897/2897 identical`）が表示されます。

| テスト | 何を比べるか | 普通の `cargo test` で動くか |
| --- | --- | --- |
| `tests/golden.rs` | 乱数で作った文字列と手書きのデータセットに対する Python の入出力（`tests/fixtures/`） | 動く |
| `tests/golden_private.rs` | モデルの実際の出力に対する Python の入出力（`data/golden/`） | 動かない（`#[ignore]`） |
| `tests/sudachi_parity.rs` | sudachi.rs の読みと、SudachiPy の読みの記録 | 動かない（`#[ignore]`） |
| `tests/sudachi_morphemes.rs` | sudachi.rs の形態素（表層・読み・文字位置・品詞）と辞書の引き（`tests/fixtures/lookups.json`）を、SudachiPy の記録（手書き・乱数は `tests/fixtures/morphemes.json`、dev の文は `data/golden/morphemes.json`） | 動かない（`#[ignore]`。辞書が要る） |
| `tests/property.rs` | 乱数の入力で、つなぐと元に戻る・panic しない、などの性質 | 動く |
| `tests/filter_behaviour.rs` | 段階2 の絞り込みの個別の振る舞い（上限 0 はエラー、など） | 動く |
| `tests/performance.rs` | 保護範囲がたくさんある長い入力（インラインコード 2 万個）でも、分割がすぐ終わる | 動く |
| `tests/side_by_side.rs` | 左右に並べる差分（行の組み方・行の中の範囲・20 行を超えたときのたたみ方） | 動く |

- `data/golden/` は非公開の評価用データの文を含むので、**コミットしません**（`.gitignore` の `data/` で除外済み）。
  場所を変えるときは、環境変数 `NOGOJI_GOLDEN_DIR` で渡します。
- 辞書の場所は、環境変数 `NOGOJI_SUDACHI_DICT` で渡します。省くと、`eval/.venv` の中の辞書を使います。
- strict の絞り込みは、普通の `cargo test` でも Python と比べています。Python が SudachiPy に尋ねた文と読みを
  `readings.json` に記録してあり、Rust 側はその記録を読みとして使います。

### 記録の作り直し

Python 側を変えたら、記録を作り直します。Unicode の表を Python 3.12（Unicode 15.0）にそろえるため、必ず `uv` 経由で動かします。

```sh
cd eval && uv run --group zenz python -m nogoji_eval.export_golden   # tests/fixtures/ と data/golden/ を書き出す
cd .. && python3 crates/nogoji-core/tools/gen_unicode_tables.py      # src/unicode_tables.rs を作り直す
cd eval && uv run --group zenz python ../crates/nogoji-core/tools/export_morphemes.py   # 形態素の記録（public と data/golden/）
```

## Python と合わせるために、Rust の標準機能を使っていないところ

- 空白・英数字・記号の判定は、Python（3.12 / Unicode 15.0）の分類を表にして持っています（`src/unicode_tables.rs`）。
  Rust の `char::is_whitespace` などは、Python と一致しない文字があるためです（例: U+001C〜U+001F は Python では空白）。
- 差分は、`difflib.SequenceMatcher(autojunk=False)` を書き写したものです（`src/difflib.rs`）。
  Python 側はすべての呼び出しで `autojunk=False` を渡しているので、200 個を超える列での省略（autojunk）は実装していません。
- 保護範囲は、正規表現3つを文字の位置で書き下したものです（`src/protected.rs`）。

## 既知の制限

- 差分（`difflib` の書き写し）の計算量は、おおよそ「修正前の文字数 × 修正後の文字数」です。
  長い入力をそのまま渡すと遅くなります。アプリでは、分割した単位（行・文）ごとに処理してください。
- 読みは、49,149 バイトを超える文では求められません（上の「読み（Sudachi）の使い方」を参照）。
