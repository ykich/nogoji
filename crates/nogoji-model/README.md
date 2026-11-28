# nogoji-model

nogoji のモデルを動かす部分です。Python の試作（`eval/nogoji_eval`）の本番の設定と同じ結果を出します。

| 段階 | 中身 | 元にした Python |
| --- | --- | --- |
| 段階1（方式C） | Sudachi（分割単位 C）＋ zenz-v3.2-small。設定 `both-m3-noproper` | `zenz_recheck` / `zenz_model` / `zenz_text` |
| romaji 段階 | 日本語にくっついた英字（ローマ字の打ち間違い）を、キー列の側で直す。zenz を言語モデルとして採点（余裕 6） | `romaji_candidates` / `romaji_fix`（コミット b9f04f8）/ `kana_romaji` |
| 段階2（方式Q） | 微調整した Sarashina2.2-1B（Q8_0）。行ごと・貪欲法・繰り返しの罰則なし | `q_infer`（gguf）/ `q_format` |
| 絞り込み | `nogoji_core::final_output`（1か所の変更は 2 文字まで） | `stage2_filter` / `pipeline.final_output` |
| ひらがなにする処理（`kana_style`） | ふつうはひらがなで書く語をひらがなにする（例: 殆ど → ほとんど、書いて下さい → 書いてください）。語と条件は `nogoji_core::kana_style_edits` の表 | なし（Rust だけ） |

流れは「段階1 → romaji 段階 → 段階2 → 絞り込み → ひらがなにする処理」です。段階2 と絞り込みの基準の文は、romaji 段階の出力です（romaji 段階の直しは絞り込みで戻されません）。
ひらがなにする処理は、ほかの段（採点で戻す処理を含む）がすべて終わった文に、最後に1回だけ通します（下の「Python にない処理」）。

モデルは llama.cpp を埋め込んで動かします（`llama-cpp-2 =0.1.161`、Metal）。

## 使い方

```rust
use std::sync::atomic::AtomicBool;
use nogoji_model::{Proofreader, ProofreaderConfig};

let config = ProofreaderConfig::new(zenz_gguf, q_gguf, sudachi_system_dic); // パスは config.toml から
let mut proofreader = Proofreader::load(&config)?;   // 辞書とモデル2つを読み、1回通して温める
let cancel = AtomicBool::new(false);
let result = proofreader.proofread("直したい文章", &cancel)?;
println!("{}", result.final_text);                    // アプリに見せる文
```

### 段階1 だけで動かす（`stage2_enabled = false`）

```rust
let config = ProofreaderConfig::stage1_only(zenz_gguf, sudachi_system_dic); // q_model は None
let mut proofreader = Proofreader::load(&config)?;   // 方式Q は読まない（ファイルがなくてもよい）
let result = proofreader.proofread("直したい文章", &cancel)?;
assert!(result.stage2.is_none() && result.outcome.is_none());
```

- `final_text` は段階1 の出力（romaji 段階を通すときは、その出力）です。絞り込みは通しません。
  Python の C だけの構成と同じにするには、romaji 段階も止めます（`config.romaji = RomajiSettings { enabled: false }`）。
- `unproofread_lines()` と `reverted()` は空です。`stage2()` を呼ぶと `ProofreadError::Stage2Disabled` が返ります。
- 方式Q のファイルと設定（`config.q`）は確かめません。読み込み後の footprint は約 85MB です（Q ありの既定では約 445MB）。
- `ProofreaderConfig::new(...)` で作った設定でも、`config.q_model = None` にすれば同じです。`Proofreader::has_stage2()` で、どちらで読み込んだか分かります。
- 結果の側では `result.stage2_ran()` が `false` になります（`stage2.is_some()` と同じ）。
- 例（`run_dataset` / `bench`）は `--no-q` で段階1 だけになります。段階2 の計測・出力は飛ばし、その旨を表示します（`--mode q-on-py` とは一緒に使えません）。

`ProofreadResult` の中身:

| 欄 | 意味 |
| --- | --- |
| `stage1` | 段階1 の出力（`text`）、置き換えた箇所（`edits`）、語ごとの判定（`candidates`、調査用）、2語か3語をまとめた判定（`merged_candidates`、Rust だけ。調査用）、平仮名から片仮名に切り替わったまま残った並びの判定（`mixed_kana_candidates`、Rust だけ。調査用） |
| `stage2` | `Option`。段階2 の生の出力（`text`）、`finish_reason`（`stop` / `length`）、トークン数、直さなかった行（`skipped_lines`）。段階1 だけなら `None` |
| `outcome` | `Option`。絞り込みの結果（`nogoji_core::Stage2Outcome`）。`outcome.text` は Python の filtered の出力と同じ（ただし、漢字を足す変更がないときに漢字の削除を戻す処理と、採点の上げ幅が小さい変更を戻す処理（どちらも Rust だけ。下の「Python にない処理」）の分は違う）。段階1 だけなら `None` |
| `final_text` | アプリに見せる文。絞り込みが失敗（出力が空・前置きの付け足しあり）なら段階2 に渡した文（`stage2_input()`。romaji 段階の出力、止めているときは段階1 の出力）。ひらがなにする処理を通したときは、その後の文（`outcome.text` はひらがなにする前のまま） |
| `reverted()` | 絞り込みで元に戻した変更（位置は `stage2_input()` の文字の番号。差分のウィンドウの基準もこの文）。理由（`reason`）は絞り込みのもの（`kanji` など）と、Rust だけのもの（`romaji_fixed` / `kanji_deleted` / `low_score_gain`） |
| `kana_style` | `Option`。ひらがなにする処理でひらがなにした箇所（`edits`。位置はこの処理に渡した文の文字の番号）と、解析できずに飛ばしたか（`failed`）。通さなかった（設定でオフ・旧経路の関数）なら `None`。`kana_style_edits()` は箇所だけ |
| `score_gate` | `Option`。採点で戻す処理（`score_gate`）の数（上げ幅を測れた行・戻した行・測れずに残した行・想定外の採点の失敗・採点を呼んだ回数）。採点できない（段階2 がない・採点のコンテキストを作れなかった）なら `None` |
| `unproofread_lines()` | 段階2 で直さなかった行（行番号は 1 から、理由は `too_long` / `empty_output`）。アプリは差分のウィンドウに出す |
| `timings` | 段階ごとの時間（ミリ秒）。採点で戻す処理は `filter_ms` に含めず、`score_gate_ms` に分ける。ひらがなにする処理は `kana_style_ms`（通さなかったときは `None`） |

位置は、すべて文字（Unicode スカラー値）の番号です（`nogoji_core` と同じ）。

### スレッドと取り消し

- `Proofreader` は `Send` ですが、`Sync` ではありません。llama.cpp のコンテキストが、同時に2つの処理を受け付けないためです。
- アプリでは、専用のスレッドに持たせて依頼を channel で渡すか、`Mutex<Proofreader>` に入れて使います。
- 取り消しは `Arc<AtomicBool>` を共有し、別のスレッドから `store(true)` します。
  段階1 は語ごと、段階2 は行ごととトークンごとに確かめ、`ProofreadError::Cancelled` で戻ります。取り消した後も、同じ `Proofreader` をそのまま使えます。
- llama.cpp の初期化（`LlamaBackend::init`）は、プロセスに1回だけです。このクレートが1回だけ行います。ほかのクレートから先に初期化しないでください。

### 設定（`ProofreaderConfig`）

既定値は Python の試作と同じです。

| 欄 | 既定値 | 説明 |
| --- | --- | --- |
| `zenz.flash_attention` | `Disabled` | 試作（llama-cpp-python）と同じ。有効にすると対数確率が約 1e-2 変わる |
| `q.flash_attention` | `Auto` | 試作（llama-server、`-fa` の指定なし）と同じ。dev では `Disabled` でも全件同じ出力だった |
| `q.context_size` | 4096 | 試作は 8192。KV キャッシュの大きさに比例する（読み込み後の footprint は 8192 で約 780MB、4096 で約 445MB、2048 で約 280MB）。1行のプロンプトと出力の上限（入力のトークン数 × 1.5 + 64）の合計がこれを超える行は、直さずに残す（`too_long`） |
| `*.gpu` | `true` | `false` で CPU だけ（2〜4 倍遅く、対数確率も少し変わる） |
| `romaji` | 通す | romaji 段階（ローマ字の打ち間違いを直す）を通すか。`RomajiSettings { enabled }` |
| `kana_style` | 通す | 最後にひらがなにする処理を通すか。`KanaStyleSettings { enabled }`。読み込んだ後は `proofreader.set_kana_style_settings(...)` で変えられる（次の `proofread` から効く） |
| `stage1` | 閾値 3.0 | 段階1 が置き換える余裕（語単位と文単位の小さいほう）の下限。下げるほど多く直し、正しい文を変えることも増える。`Stage1Settings::new(閾値)` で作る（下を参照） |

### 直す強さ（段階1 の閾値）を変える

アプリの設定「直す強さ」は、段階1 の閾値に当てはめます（控えめ = 3、強め = 2。既定の値は 3 のまま）。
読み込み直さずに変えられます。次の `proofread` から効きます。

```rust
use nogoji_model::Stage1Settings;

let strong = Stage1Settings::new(2.0)?;                 // 不正な値なら SettingsError
proofreader.set_stage1_settings(strong);                 // 強め（失敗しない）
proofreader.set_stage1_settings(Stage1Settings::default()); // 控えめ（3）
let now = proofreader.stage1_settings().threshold();
```

- 閾値を確かめるのは `Stage1Settings::new` の1か所だけです。負の数・NaN・無限大は `SettingsError::InvalidThreshold` になります。
  欄は外から書き換えられないので、不正な設定は作れません。そのため `set_stage1_settings`・`run_stage1_with_settings`・読み込みは、確かめ直さずに受け取ります（失敗しません）。
- 読み込むときから変えるなら `config.stage1 = Stage1Settings::new(2.0)?` です。
- dev での目安（C→Q、2026-11-23）は次のとおりです。

  | 閾値 | ime-typical の修正 | 正しい文を変えた件数（235件中） |
  | --- | --- | --- |
  | 3 | 54 | 8（3.4%） |
  | 2 | 62 | 11（4.7%） |

- 中身は `Pipeline`（モデル・形態素解析・段階1 の設定をまとめた型。`nogoji_model::Pipeline` として公開）です。偽の部品でも組み立てられるので、試験はそちらで書いています。

### romaji 段階

ローマ字入力の打ち間違いで日本語に残った英字（「さmくて」「Drivenoフォルダ」）を、キー列に戻して直します。
中身は Python の参照実装（`eval/nogoji_eval/romaji_candidates.py` と `romaji_fix.py`、コミット b9f04f8。7d23e07 に片仮名の規則を足したもの）と同じです。説明は `src/romaji/mod.rs` にあります。
- 英字だった部分は、前後の文字種に合わせて書きます（`romaji::scripts::latin_scripts`。例: パソkン → パソコン、詳細はmール → メール と めール の両方を同じ費用で作って採点）。片仮名の語を読みに戻した候補は、仮名漢字変換にかけず、片仮名で書き直します。

- 既定で通します。`config.romaji = RomajiSettings { enabled: false }` か、読み込んだ後に
  `proofreader.set_romaji_settings(RomajiSettings { enabled: false })` で止めます。止めると、出力は今までと全く同じです（dev 504/504 で確認）。
- 段階2 がない設定（`stage1_only`）でも、romaji 段階は通します。そのときの `final_text` は romaji 段階の出力です（2026-11-23 に決定）。
- 結果: `result.romaji`（段階の出力・直した箇所・英字の範囲ごとの記録）、`result.romaji_edits()`（直した箇所。範囲は窓全体＝英字と左右の語。位置は段階1 の出力の文字の番号。最小の差分は差分のウィンドウの `side_by_side` が作る）、
  `result.stage2_input()`（段階2 に渡した文）、`result.timings.romaji_ms`。
- 隣の漢字語の別の読みは、Sudachi の辞書を引いて求めます（`nogoji_core::SudachiReading::lookup`。SudachiPy の `Dictionary.lookup` と同じ）。
- 速くするための工夫（結果は Python と同じ。dev の 67 範囲で、選んだ置き換えがすべて同じ）:
  - 候補の採点と仮名漢字変換のビーム探索を、系列を分けて1回の評価にまとめる。プロンプトは1回だけ評価し、その KV を各系列に写す。
  - まとめた評価は zenz の2つ目のコンテキスト（系列 32、unified KV）で行う。段階1 の数値は変わらない。
  - まとめ方が違うので、点数は Python（まとめない評価）と約 1e-3〜1e-2 違う（dev で余裕の差は最大 0.011）。
    点数は塊の分け方（何個を1回の評価に入れるか）でも変わる。同じ入力なら毎回同じだが、余裕が閾値 6 ちょうど付近の範囲では、
    Python と採否が変わりうる（dev では、閾値から 0.5 以内の範囲はなかった）。
  - 候補は上限の前にすべて作る（Python の説明文の「上限の前に全部作らない」とは違う。2026-11-23 に了承）。
    理由: Rust では候補作りが速い（候補 2504 個の重い窓でも1回 14ms）。費用の順に作って途中で止めると、
    同じ費用の候補の並び（Python の dict の順と、分け方ごとに交互に並べる規則）をそろえるのが難しくなるため。
- 2つ目のコンテキストの分、読み込み後の footprint が約 40MB 増えます（4096 の既定で約 445MB → 約 487MB）。
  romaji 段階を止めていても確保します（実行中に `set_romaji_settings` で切り替えられるようにするため）。
- 段階2 は、romaji 段階が直した窓（と、それに接する所）を書き換えられません。絞り込みの後で、そこに重なる・接する段階2 の変更を戻します
  （理由は `RevertReason::RomajiFixed`。`pipeline::finish_protecting`）。段階2 が、romaji 段階の正しい直しの隣を書き換える例があったため
  （「おくりまsた」→ romaji「おくりました」→ 段階2「おきました」）。窓から離れた所の段階2 の直しは残ります。
- 1つの文章で調べる英字の範囲は、先頭から 64 個まで（`MAX_LATIN_SPANS`）。超えた分は直さず、`RomajiOutput::skipped_spans` に数えます。
- 取り消しは、英字の範囲ごと、まとめた評価の塊（最大 31 個の候補）ごと、仮名漢字変換のビーム探索の一歩ごとに確かめます。
- 関数の `pipeline::proofread` / `proofread_with` / `proofread_with_settings` / `proofread_stage1_only` は、romaji なしの旧経路です
  （`Proofreader::proofread` と `Pipeline::proofread` は romaji 段階を通します）。

### ログ

- 既定では、llama.cpp と ggml のログを1行も出しません（入力の文章をログに出さない方針のため）。
  - 初期化（`LlamaBackend::init`）の前に、ログの受け口（`llama_log_set` / `ggml_log_set`）を何もしない関数にしています。
  - 初期化の中で Metal の準備のログが出るので、初期化の後では間に合いません（以前はこの分が漏れていました）。
- 読み込みや評価の失敗は、ログではなくエラーの型（`LoadError` / `ModelError`）で返します。
  ただし、llama.cpp がログにだけ書く細かい理由（例: GGUF の中身のどこが壊れているか）は見えなくなります。
- 原因を調べるときは、環境変数 `NOGOJI_LLAMA_LOG=1` を付けて起動すると、llama.cpp の既定（標準エラー）に戻ります。
- llama-cpp-2 自身が、zenz の読み込みのときに `saved ptr: 0x…` の1行を標準エラーに出します（クレートの中の `eprintln!`。ポインタの値だけで、文章は含みません）。これは止められません。

### 読み込む前のファイルの確認

`Proofreader::load` は、llama.cpp と sudachi.rs に渡す前に、次を確かめます。

| ファイル | 確かめること | 違ったときのエラー |
| --- | --- | --- |
| zenz・方式Q の GGUF | 存在する / 普通のファイル（ディレクトリ・パイプでない） / 4 GiB 以内 / 先頭 4 バイトが `GGUF` | ない: `MissingFile`、それ以外: `InvalidModelFile { kind, path, reason }` |
| Sudachi の辞書 | 存在する / 普通のファイル / 1 GiB 以内 | 同上 |

- `reason` は `NotARegularFile` / `TooLarge { bytes, limit }` / `NotGguf` / `Unreadable` のどれかです。上限は `files::MAX_GGUF_BYTES` と `files::MAX_DICTIONARY_BYTES` です。
- シンボリックリンクは、たどった先のファイルで確かめます。
- 段階1 だけの設定では、方式Q のファイルは確かめません。

### 移行（段階1 だけの対応で変わったところ）

| 前 | 今 |
| --- | --- |
| `ProofreaderConfig.q_model: PathBuf` | `Option<PathBuf>`（`new(...)` は `Some` を入れるので、呼び出し方は同じ） |
| `result.stage2.text` | `result.stage2.as_ref().map(\|s\| &s.text)` など |
| `result.outcome.status` | `result.outcome.as_ref().map(\|o\| o.status)` など |
| `ProofreaderConfig: Eq` | `PartialEq` だけ（閾値を `f64` で持つため） |

`final_text`・`reverted()`・`unproofread_lines()`・`proofread()` の呼び方は変わりません。

## Python との違い（意図したもの）

- 1行のプロンプトと出力の上限がコンテキストに入らないとき、その行だけ段階1 の出力のまま残し、`unproofread_lines()` に `too_long` で入れます。
  Python（llama-server、コンテキスト 8192）は、コンテキストが埋まったところで出力を打ち切ります。
- 中身のある行にモデルが何も返さなかったとき、その行だけ段階1 の出力のまま残し、`empty_output` で入れます。
  Python は例文ごと失敗（error の行）にします。dev では、どちらも起きていません。
- 入力の行そのものが `</s>` で終わるときは、出力の末尾の `</s>` を取り除きません（利用者が書いた文字列を消さないため）。

- 段階2 のプロンプトで、利用者の文は特殊トークンとして解釈しません（文中の `</s>` や `<|user|>` で会話の形が崩れないようにするため）。
  llama-server は描いたプロンプト全体を特殊トークンとして解釈します。文中に印の文字列があるときだけ結果が変わります（dev のデータには、ありません）。
- 段階1 は、余裕が閾値 3 に届きえない語（元の表記の対数確率が −3 より高い語）のビーム探索を飛ばします。Python は `--min-margin 2` で候補を保存してから閾値 3 で選んでいます。
  余裕は −（元の表記の対数確率）を超えないので、結果は変わりません。
- 段階1 の置き換え（`stage1.edits`）は、位置の順に並べます（Python の出力の行は余裕の順）。語ごとの確認の分の文は同じです
  （下の、2語か3語をまとめて確かめる処理と、混ざった並びを直す処理が直した文は、Python と違います）。
- **Python にない処理（Rust だけ）が5つあります。** どれも、Python と同じ処理の後に足したものです。
  - 段階1 の後半（`stage1_merge`）: 語ごとの確認の後で、隣り合う2つの漢字語（表記が漢字だけで、少なくとも片方は1字）を、読みをつないで1語として確かめ直します。
    漢字2字の語を同じ読みの別の2字で書くと（例: 「会議」→「回義」）、Sudachi は1字ずつに割り、語ごとの確認では直せないためです。
    隣り合う3つの漢字語（表記が漢字だけで、少なくとも2つは1字）も同じようにまとめます。3字の語を1字ずつ3つで書くと
    （例: 「冷蔵庫」→「例象個」）、どの2つを直しても辞書にない並びが残るためです。4語以上はまとめません。
    採用の決まりは語ごとの確認と同じです。2語の組と3語の並びは、余裕の大きい順に、重なりと文全体の読みを確かめながら取り合います
    （余裕が同じなら2語の組が先）。語ごとの確認が変えた語を含むものは確かめません（例: 語ごとの確認が「缶」を「間」に変えると、
    その「缶」を含む3語はまとめません）。記録は `stage1.merged_candidates` に入ります（2語の組の後に3語の並び。`candidates` は Python と同じ中身のまま）。
  - 段階1 の最後（`stage1_mixed_kana`）: 語を打つ途中で入力が平仮名から片仮名に切り替わり、変換されずに残った並び
    （例: 「説明」を「せつメイ」）を、読みから変換し直します。Sudachi はこの並びを「せつ」と辞書にない「メイ」のように割り、
    語ごとの確認は漢字語しか見ないので、直せないためです。段階2 は、別のもっともらしい語に書き換えることがありました。
    - 確かめる所: 平仮名のすぐ後に片仮名の文字（長音記号「ー」は除く）が続く所。片仮名は続くかぎり（「ー」を含む）取り、
      前に平仮名を 1〜5 字付けた並びを、それぞれ1語として確かめます（前の助詞などの語にまたがってもよい。小さい仮名・「ん」・「っ」からは始めない）。
      読みは並びの平仮名を片仮名にしたものです（例: せつメイ → セツメイ）。
    - 確かめない所: コードや URL の中、ローマ字の打ち間違いの跡に接する所、ほかの段階1 の確認が変えた所。
      擬音語・擬態語の形（同じ2字以上を2回くり返す片仮名。例: ドキドキ）。接頭辞の「お」「ご」＋辞書にある片仮名の語（例: おススメ）。
      前に平仮名を付けた並びのどれかが、そのまま辞書にある（決まった書き方）とき。
    - 片仮名の部分が辞書にある語かどうかでは外しません。dev の打ち間違い 80 件のうち 48 件は、片仮名の部分（例: 「ン」「ウ」「シャ」「カン」）が
      辞書にあり、外すと直せるのは多くて 32 件になるためです。外来語・人名（例: メモ、スマホ）は、zenz が打ったままの表記を高い確率で出すので、
      余裕が閾値に届かず、ビーム探索もしません。
    - 採用の決まりは語ごとの確認と同じです（語単位と文単位の余裕の小さいほうが閾値以上・文全体の読みが変わらない・固有名詞を足さない）。違いは3つです。
      (a) 候補は漢字語どうしの入れ替えでなく、漢字を1字以上含む漢字と平仮名だけの出力。片仮名の部分を平仮名にしただけで終わる出力は取りません
      （文末にわざと片仮名にした助詞など。例: 「かわいいネ」→「可愛いね」）。そのため、形容詞や動詞の送り仮名が片仮名に残ったもの（例: 「たかイ」）は直しません。
      前に付けた平仮名を頭にそのまま残す出力も取りません（例: 「おカネ」→「お金」）。打ち間違いなら、前の平仮名も変換した語の一部になります。
      出力の語の分かれ目が、ちょうど切り替わりの位置にある出力も取りません（出力だけを分割単位 C で形態素に分け、読みの字数で位置を合わせる。
      読みの字数の合計が並びの読みと合わない出力は、位置を合わせられないので取らない）。
      わざと片仮名で書いた和語を漢字にしただけになるためです（例: 「いえのカギ」→「家の｜鍵」、「あのヒト」→「あの｜人」）。
      打ち間違いなら、漢字の語が切り替わりをまたぎます（例: 「せつメイ」→「説明」）。
      分割単位 A（短い単位）では分けません。dev の打ち間違いの正解 80 件のうち 6 件（例: 「郵便｜局」）が、短い単位では切り替わりの位置で分かれるためです（分割単位 C では 0 件）。
      (b) 文全体の読みは、平仮名を片仮名にそろえて比べます（辞書にない語の読みは表記のままなので）。
      (c) 固有名詞かどうかは、置き換えた後の文で置き換えた語を見ます（Sudachi は辞書にない片仮名を固有名詞として返すことがあるため。例: 人名の片仮名を漢字の人名にする置き換えは取らない）。
      形態素に分けるのは、置き換えた語を含む文だけです。
    - 1つの切り替わりの、前に付ける平仮名の長さが違う並びは重なるので、余裕のいちばん大きいものだけが残ります。記録は `stage1.mixed_kana_candidates` に入ります。
      そのため、置き換え（`stage1.edits`）の範囲に、変わらない前の助詞などが入ることがあります（例: 「のよやク」→「の予約」）。直した文は同じです。
    - 費用: 並びは、前に付ける平仮名の短い順に確かめます。並びごとに表記の採点を1回し、打ったままの表記の確率が高い（余裕が閾値に届きえない。外来語など）なら、
      その切り替わりの残りの長い並びは確かめません。そうでなければビーム探索と文の採点をします。
      作った文（195 字、平仮名の後の外来語が 24 か所）の段階1 は、ef3857b の約 0.18 秒に対して約 0.65 秒でした（短い順に止める前は約 2.6 秒）。
  - 絞り込みの後（`kanji_deletion`）: 段階2 が漢字の隣から漢字だけを消した変更を戻します（理由は `RevertReason::KanjiDeleted`。
    例: 「会議室」→「会室」）。同じ1字の繰り返しを消した変更（例: 「会議議室」→「会議室」）は残します（「一人一人」→「一人」のような2字以上の並びは戻します）。
    段階2 の残した変更（絞り込みや romaji で戻したものは含まない）のどれかが漢字を足す（挿入・置き換え。距離は問わない）ときは、どの削除も戻しません
    （漢字の入れ替え・移動を、差分が2か所に割ったもの。例: 「議会室」→「会議室」「資料会議」→「会議資料」）。
    仮名だけを足す変更やほかの削除は、削除を守りません（例: 「今日会議室」→「今日は会室」は「今日は会議室」にする）。
    `finish()` もこの処理を通るので、`run_dataset` の filtered の行は、その分だけ Python と違うことがあります。
    わかっていて残している限界が3つあります。(a) romaji 段階の窓が漢字の移動の削除の半分だけに接すると、その半分だけが戻ります
    （前からある `pipeline::finish_protecting` の動き）。(b) 漢字から漢字への変更を差分が削除と挿入に割ると
    （例: 「会議室」→「議事室」）、Python と同じく通ります。(c) 漢字の移動の削除の半分が、絞り込みが戻す漢字→漢字の置き換え
    （`RevertReason::Kanji`）にまとまると、漢字を足す半分だけが残ります（例: 「資料会議室」→「会議資料部」は「会議資料会議室」になる。Python と同じ）。
  - 漢字の削除を戻した後（`score_gate`）: 段階2 が書き換えた行のうち、段階2 のモデルの採点（判定役と同じ、行の対数確率の合計）を
    ほとんど上げない行を、元の行に戻します（理由は `RevertReason::LowScoreGain`）。段階2 が正しい送り仮名などの仮名を書き換えると
    （例: 「歩いて」→「歩きて」）、絞り込みは仮名だけの変更を見ないので通ってしまうためです。
    - 行は段階2 が1回で生成する単位（行頭・行末の空白と改行は含まない）です。上げ幅 = 点数（その行の残した変更をすべて当てた行）− 点数（元の行）。
      上げ幅が `score_gate::MIN_SCORE_GAIN`（2.0）未満なら、その行の残した変更を**すべて**戻し、以上ならすべて残します（ちょうど 2.0 は残します）。
    - 変更ごとでなく行ごとに決めるのは、差分が語の移動を合わない2つの半分に割るためです（例: 「海と山」→「山と海」は挿入「山と」と削除「と山」）。
      変更ごとに戻すと半分だけが戻り、語が消えたり2回になったりします。行ごとなら、行は元の行か段階2 の行のどちらかで、混ざりません。
    - 採点で何か戻したら、漢字の削除を戻す処理（`kanji_deletion`）をもう一度通します。ほかの行の「漢字を足す変更」が削除を守っていて、
      その行を戻したときに、削除だけが残らないようにするためです。このとき戻すのは、漢字を足す変更がどこにも残っていない文の、孤立した漢字の削除だけです。
      ただし、その削除の行にほかの変更があれば、その行は元の行と段階2 の行の混ざったものになります（1回目の `kanji_deletion` と同じ動き）。
    - 2.0 は dev の4つの組（段階2 が残した変更 77 個: 正しい直し 64、正しい文での誤った変更 6、誤りのある文での誤った変更 7）で決めました。
      変更を1つずつ当てて測ると、正しい文での誤った変更 6 個のうち 3 個を戻し、正しい直しは 1 個も戻しませんでした（正しい直しの上げ幅の最小は +3.22）。
      この測り方が行ごとの上げ幅と同じになるのは変更が1か所の行だけで、閾値は変更が1か所の行で決めたものです。
    - 段階2 を通すときはいつも通します（romaji 段階がオフでも）。そのため採点のコンテキストは、romaji 段階の設定によらず、
      段階2 のモデルを読み込めば作ります（前は romaji 段階がオンのときだけ。オフの設定では、その分だけ読み込み後のメモリが増えます）。
      作れなかったとき（`JudgeStatus::Disabled`）は通しません。
    - 採点しない（変更を残す）行: 1つの行に収まらない変更（改行を足す変更を含む）が触れる行と、採点できない行（採点のコンテキスト 512 トークンに入らない長い行・
      空の行・採点の失敗・有限でない点数）。数は `result.score_gate`（行の数）に残します。どの送る行にも触れない変更（行頭・行末の空白や
      改行の中だけの変更）は、採点せずに残し、数にも入れません。長すぎる・空の行のほかの失敗は `failed_scores` に分けて数えます。
    - 費用: 変更のある行ごとに2回の採点（元の行と、全部当てた行。同じ行は1回だけ）。取り消しは採点の前ごとに確かめます。
    - `finish()` / `finish_protecting()` はこの処理を通しません（モデルが要らない純粋な関数のまま）。通すのは `finish_scored()`（採点を
      `LineScorer` で受け取る）と、`Proofreader::proofread` / `Proofreader::finish_stage2` です。`run_dataset` の `--mode full` / `q-on-py` の
      filtered の行も、アプリと同じく `finish_stage2` を通すので、その分だけ Python と違うことがあります。
    - わかっていて残している限界:
      - 点数は合計の対数確率なので、長くなる行（例: 正しい助詞の挿入）は上げ幅が小さく出て、短くなる行（誤った削除）は大きく出ます。
        誤った削除は、この処理では止められません。
      - 1つの行に正しい直しと誤った変更があると、行全体の上げ幅でまとめて決まります（誤った変更が残るか、正しい直しも戻ります）。
      - 段階2 の誤った変更でも、採点がそちらを自然と見る（上げ幅 +2 以上）なら残ります
        （dev では正しい文での誤った変更 6 個のうち 3 個。作った文では「解けた」→「解いた」が +2.66 で残った）。
  - 最後（`kana_style`）: ふつうはひらがなで書く語を、ひらがなにします（アプリの設定「ひらがなで書くのがふつうの語を、ひらがなにする」。既定でオン）。
    - 採点で戻す処理より後に通すので、ここでの変更は戻されません。修正の強さ（段階1 の閾値）には関わりません。
    - 通すのは `Pipeline::proofread`（`Proofreader::proofread`。`run_dataset --mode app` も）だけです。関数の `proofread_full` などの旧経路は通しません（Python との突き合わせのため）。
    - 形態素（Sudachi、分割単位 C）の品詞・活用の型・読み・前後の語で使い分けを見分けます。語と条件は `nogoji-core/src/kana_style/table.rs` の表です。
      ひらがなは表に書いてあり、Sudachi の読みからは作りません（読みが発音に寄せてあるため。例: 或いは → アルイワ）。活用する語は漢字の部分だけを替え、活用語尾は残します（出来なかった → できなかった）。
    - 守る範囲（コード・URL。`nogoji_core::protected_spans`）の中は変えません。
    - 文を解析できなかったとき（長すぎる文など）は、何も変えずに飛ばします（`kana_style.failed`）。校閲そのものは失敗にしません。
    - 表に入れなかった語と理由は `nogoji-core` の README にあります。

## 計測（2026-11-23、M2 Pro 16GB、負荷平均 約5。GPU を使うほかのアプリが動いていた）

| 項目 | 結果 |
| --- | --- |
| 読み込み（ビルド直後の1回目） | 約 9.4 秒（うち Metal のシェーダーのコンパイル 約 5.7 秒。意図して再現はできない） |
| 読み込み（2回目以降） | 0.9〜2.0 秒（辞書 0.1、zenz 0.15、方式Q 0.26〜1.4、温め 0.3） |
| メモリ（読み込み後） | footprint 約 780MB（`q.context_size` 8192）/ 約 445MB（4096、既定）/ 約 280MB（2048）。RSS は約 2.3GB（mmap したモデルのファイルを含む） |
| 短い文（34 字） | 合計 p50 約 495ms / p95 約 535ms（段階1 約 140ms、段階2 約 350ms） |
| 長い文（251 字、1行） | 合計 p50 約 3.4 秒 / p95 約 3.5 秒（段階1 約 1.5 秒、段階2 約 1.9 秒） |
| 同じ入力の繰り返し | 120 回すべて同じ出力。footprint は 776→786→795→798MB（180 回）で、増え方が小さくなっていく |

- 段階2 は、同じ条件の llama-server とほぼ同じ速さです（短い文 360 対 352ms、長い文 1941 対 1927ms）。
- 段階1 は、Python（llama-cpp-python）より 1〜2 割遅いです（短い文 138 対 120ms、長い文 1498 対 1400ms）。

## 試験

romaji 段階の、モデルを使わない部分（キーの表・仮名の変換・範囲・分け方・編集・候補の並び）は、
`tests/romaji_golden.rs` が Python の参照実装の記録（`tests/fixtures/romaji_golden.json`）と並びまで比べます。
記録は `tools/export_romaji_golden.py` が書き出します（b9f04f8 のコードを取り出して `NOGOJI_EVAL_DIR` で渡す）。

```sh
. "$HOME/.cargo/env"
cargo test -p nogoji-model                       # モデルの要らない試験（プロンプト・テンプレート・上限・段取りを偽物のモデルで）
cargo test -p nogoji-model --no-default-features # llama.cpp をビルドせずに、同じ試験
cargo test --release -p nogoji-model --test models -- --ignored --test-threads 1   # 実際のモデル（重みと辞書が要る）
```

`tests/models.rs` は、モデルと辞書の場所を環境変数（`NOGOJI_ZENZ_MODEL` / `NOGOJI_Q_MODEL` / `NOGOJI_SUDACHI_DICT`）で受け取ります。
省くと、リポジトリの `models/` と `eval/.venv` の中の辞書を使います。

## Python との突き合わせ（例）

```sh
cargo build --release -p nogoji-model --examples
./target/release/examples/run_dataset --name typo-dev --mode full --dataset eval/datasets/typo_typical_dev.jsonl
./target/release/examples/run_dataset --name typo-dev --mode q-on-py --flash disabled \
  --dataset eval/datasets/typo_typical_dev.jsonl \
  --python-stage1 eval/outputs/zenz-recheck-typo-dev__both-m3-noproper__nothink.jsonl
cd eval && uv run python -m nogoji_eval.report ../data/rust-model/rust-c-q__typo-dev__filtered.jsonl
./target/release/examples/bench --repeat 20     # 読み込み時間・メモリ・処理時間・繰り返し
```

- `--mode romaji` は romaji 段階だけを通し、Python の `romaji_fix` の候補ファイルと同じ中身（範囲ごとの窓・候補の数・上位3件・余裕）を書きます。
  `--no-romaji` を付けると、ほかのモードで romaji 段階を止めます。
- `--mode stage1` は段階1 だけ、`full` は段階1 → 段階2 → 絞り込み、`q-on-py` は Python の段階1 の出力を段階2 に通します（段階2 だけを比べるため）。`app` はアプリの入口 `Proofreader::proofread()` をそのまま通し、`final_text` を `output` に書きます（`rust-app__<name>.jsonl`）。ひらがなにする処理も既定どおり通し、ひらがなにした箇所を `kana_style_edits` に書きます。
- 出力は `data/rust-model/`（git の対象外）に書きます。非公開の評価用データの文を含むので、コミットしません。端末には件数と時間だけを出します。
