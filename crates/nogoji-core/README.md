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
| ひらがなで書くのがふつうの語を、ひらがなにする | `kana_style_edits` / `apply_kana_style`（形態素を受け取る） | なし（新規。Rust だけ） |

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
| `tests/kana_style.rs` | ひらがなにする語の表。語ごとに、ひらがなにする文と残す文（`tests/kana_cases/mod.rs`）を、記録した形態素（`tests/fixtures/kana_style_morphemes.json`）で | 動く |
| `tests/kana_style_sudachi.rs` | 同じ文を本物の Sudachi で解析して試し、記録が今の辞書と同じかも確かめる（`NOGOJI_WRITE_KANA_FIXTURE=1` で記録を書き直す） | 動かない（`#[ignore]`。辞書が要る） |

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

## ひらがなにする語（`kana_style`）

語と条件は `src/kana_style/table.rs` の表です。どれも、本物の Sudachi（同梱の SudachiDict、分割単位 C）の解析を見て決めました。

| 語 | ひらがな | 条件 |
| --- | --- | --- |
| 殆ど（殆んど）・予め・敢えて（敢て）・概ね・暫く・沢山・丁度・勿論・漸く・寧ろ・折角・流石・何故・即ち・或いは・然し・且つ | ほとんど など | 1 語としてそのまま出たとき（「危殆」「概要」「漸次」などの別の語は、別の形態素なので変えない） |
| 先ず | まず | 副詞 |
| 尚 | なお | 接続詞か副詞（「時期尚早」「尚更」は別の語） |
| 宜しい・宜しく・宜しければ | よろしい など | 形容詞か副詞 |
| 迄 | まで | 助詞（「今迄」は 1 語の名詞なので残る） |
| 筈・為 | はず・ため | 名詞（「為替」「行為」「為す」は残す） |
| 因み | ちなみ | すぐ後が「に」 |
| 但し | ただし | 接続詞（「但書」は残す） |
| 又 | また | 接続詞か副詞で、すぐ後が「は」でない（「又は」「又貸し」「又聞き」は残す） |
| 従っ（て） | したがっ | 文の頭（文の初め・句点・開き括弧の後）で、すぐ後が「て」、その後が動詞・形容詞・助動詞・助詞でない（前後とも、あいだの改行・空白は飛ばして見る）（「規則に従って」「従ってください」「従っている」は残す） |
| 下さい・下さる | ください など | すぐ前が接続助詞の「て」「で」（「お便りを下さい」「お待ち下さい」は残す） |
| 頂く・頂ける | いただく など | 同上（「お土産を頂く」は残す） |
| 欲しい | ほしい | 同上（「お菓子が欲しい」は残す）。「行って欲しい物」のように本動詞でも「て」の後なら変える（「来て欲しい人」と同じに解析され、すぐ後の名詞では分けられない。読みは変わらない） |
| 居る・居ります | いる・おります | 同上で、すぐ後が尊敬の「られる」（助動詞-レル。いられる か おられる か決まらない）でない。表記が「居」だけ（活用語尾なし）なら、すぐ後が名詞でもない（「居場所」を割ったもの。「待って居る人」「知って居た人」は変える） |
| 有る | ある | 同上（「お金が有る」「有無」「有り難い」「有り得る」は残す） |
| 出来る（どの活用も）・出来れば・出来るだけ・出来る限り | できる・できるかぎり など | 動詞（上一段）か、その副詞。「出来事」「出来上がる」と名詞の「出来」は残す |
| 余り | あまり | 副詞で、同じ節の後ろに打ち消し（ない・ず・ぬ・ません）があるとき。節は読点・句点・改行と、「て」「で」のほかの接続助詞（と・が・から など）で切る（「余りが出た」「千円余り」「余りにも」「余り飲むと眠れない」は残す） |

- ひらがなは表に書いてあり、Sudachi の読みからは作りません（読みが発音に寄せてあるため。例: 或いは → アルイワ）。活用する語は漢字の部分だけを替え、活用語尾は残します。
- 守る範囲（`protected_spans`）に重なる語と、位置が文と合わない形態素は変えません。

入れなかった語:

| 語 | 理由 |
| --- | --- |
| て見る → てみる | 補助動詞（食べて見る）と本動詞（振り返って見る）が、品詞・活用・前後の語まで同じに解析されるため |
| て置く → ておく | 同じ理由（補助動詞の「書いて置く」と本動詞の「手に取って置く」が同じに解析される） |
| 今迄 → 今まで | Sudachi が「今迄」を 1 語の名詞にするため（「迄」だけの語ではない） |
| お〜下さい（お待ち下さい・ご確認下さい） | 「お便り下さい」の「便り」が動詞と解析され、本動詞の「下さい」と分けられないため。「て」「で」の後だけにした |
| 既に・全て・更に・事・時・所・物・及び・又は・未だ・何時 | 漢字で書くのもふつう（決めたとおり入れない） |
| 色々・程・様・通り・訳・て行く・て来る・無い・成る・位・等・故に・追って・致します・有難う・御座います | 確かさが中くらい（決めたとおり入れない） |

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
