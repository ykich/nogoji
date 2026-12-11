# nogoji

nogoji is an app for macOS and Windows that fixes typos in Japanese text you have selected.
You press a shortcut (Control+Option+X on macOS and Ctrl+Shift+X on Windows by default), check the changes side by side, and press Enter to replace the text.
On macOS, it runs in the menu bar and needs an Apple Silicon Mac with macOS 14 or later.
On Windows, it runs in the notification area and needs 64-bit (x64) Windows 10 version 1709 or later. The Windows version has been tested on one Windows 11 PC only.
Proofreading runs entirely on your computer with local models.
nogoji itself uses the network only to download the models and the dictionary (about 1.6 GB) on first run.
On Windows, if the WebView2 runtime is missing, the installer runs Microsoft's WebView2 setup, which downloads it from Microsoft.
The rest of this README is in Japanese.

## できること

nogoji は、選んだ日本語の文章の打ち間違いを直すアプリです。
Mac と Windows で使えます。
直すためのモデルは、パソコン（Mac か Windows）の中で動きます。

ショートカットを押すと、nogoji のウィンドウが開きます。
ウィンドウには、元の文章と修正後の文章が左右に並びます。
Enter を押すと、選んでいた文章が修正後の文章に置き換わります。

nogoji は、次の 6 種類の誤りを直します。

| 直すもの | 主に使うもの |
| --- | --- |
| 日本語の中に英字のまま残った打ち間違い | zenz-v3.2-small、SudachiDict |
| 日本語入力をオフにしたまま打った、全文ローマ字の文章 | zenz-v3.2-small、SudachiDict |
| 同じ読みの漢字の取り違え | zenz-v3.2-small、SudachiDict |
| 打つ途中で入力がひらがなからカタカナに切り替わり、変換されずに残った語 | zenz-v3.2-small、SudachiDict |
| 読みを区切って変換したため、関係のない 1 字の漢字が並んだ語 | zenz-v3.2-small、SudachiDict、nogoji の修正用モデル |
| キーの押し間違い、文字の抜け、余分な文字（漢字の抜けは直しません） | nogoji の修正用モデル |

- 1 行目の例: 「詳細はmール」を「詳細はメール」に直します。
  英字の子音のすぐ後に、母音で始まるひらがなが続く形も直します（例: 「kういう」→「こういう」）。
- 4 行目の例: 「せつメイ」を「説明」に直します。
- 5 行目の例: 「例象個」を「冷蔵庫」に直します。
  直るのは、正しい語のほうが自然だとはっきりわかるときだけです。直らない語もあります。
- ローマ字を直す 2 つ（上の表の 1 行目と 2 行目）は、既定でオンです。
  オフにするには、設定ファイル `config.toml` の `romaji_enabled` を `false` にします。
- nogoji は、修正用モデルが出した変更を 1 か所につき 2 文字までに絞ります。
  このモデルが文章を大きく書き換えることはありません。
- 修正用モデルの変更のうち、漢字を新しく足すものは元に戻します。
  例: 「金額であっているか」を「金額で合っているか」にする変更は戻ります。
  そのため、このモデルはひらがなを漢字に変えません。
  抜けた漢字も足しません（例: 「会室」は「会議室」に直りません）。
  漢字の並べ替え（例: 「議会室」→「会議室」）も直りません。
- 修正用モデルの後で、カタカナ語と助詞の 1 字の打ち間違いを直します。
  例: 「プリンチ」を「プリント」に、「メールそ送った」を「メールを送った」に直します。
  直すのは 1 行に 1 か所までで、直したほうが文が自然だとはっきりわかるときだけです。
  URL やコードの中は変えません。
- 最後に、ふつうはひらがなで書く語をひらがなにします（下の「ひらがなにする語」）。
- すべての誤りを見つけるわけではありません。
  正しい文を変えてしまうこともあります。
  置き換える前に、ウィンドウで変更を確かめてください。

## 動作環境

| 項目 | Mac | Windows |
| --- | --- | --- |
| パソコン | Apple Silicon | 64 ビット（x64） |
| OS | macOS 14 以降 | Windows 10 バージョン 1709 以降（Windows 11 を含む） |
| GPU | 条件はありません | なくても動きます。ただし修正が遅くなります（下の「Windows の GPU」） |
| WebView2（ウィンドウを表示する Microsoft の部品） | いりません | 必要です。入っていなければ、インストーラーが入れます（「インストール（Windows）」） |

次の 3 つは、Mac と Windows で同じです。

| 項目 | 条件 |
| --- | --- |
| ダウンロードする量 | 約 1.6 GB（1,649,142,384 バイト） |
| ディスクの空き | ダウンロードの間は約 2.2 GB 必要です |
| ダウンロード後に使う量 | 約 1.8 GB（モデルと辞書） |

### Windows の GPU

nogoji は、Vulkan（アプリが GPU を使うためのしくみ）に対応した GPU があれば、その GPU でモデルを動かします。
Vulkan は、ふつうは GPU のドライバと一緒に入ります。
Vulkan で使える GPU が見つからないときは、CPU でモデルを動かします。
このときは、文章の修正に数秒かかります。

### Windows 版を試した環境

Windows 版を試したのは、Windows 11 Home 26H2（ビルド 26300、GPU は NVIDIA GeForce RTX 3080 Ti）の 1 台だけです。
次の環境では、まだ試していません。

- Windows 10
- AMD や Intel の GPU（CPU に内蔵の GPU を含みます）
- Vulkan のファイルがないパソコン
- WebView2 が入っていないパソコン
- Microsoft Word と Excel での修正

## インストール（Mac）

### 1. ダウンロードと確認

[Releases](https://github.com/ykich/nogoji/releases) から、次の 2 つを同じフォルダにダウンロードします。

- `nogoji_0.4.0_aarch64.dmg`
- `SHA256SUMS.txt`

ダウンロードしたフォルダで、ターミナルから次のコマンドを実行します。
dmg が改ざんされていないかを確かめるためです。

```sh
cd ~/Downloads
shasum -a 256 -c SHA256SUMS.txt
```

`nogoji_0.4.0_aarch64.dmg: OK` と出れば問題ありません。
`FAILED` と出たときは、その dmg を開かずに削除してください。

### 2. アプリケーションフォルダへの移動

1. dmg を開きます。
   最初は「“nogoji_0.4.0_aarch64.dmg” は開いていません」と出て、開けません（理由は下の「3. 最初の起動」と同じです）。
   「完了」を押し、「システム設定」>「プライバシーとセキュリティ」で、dmg についての表示にある「このまま開く」を押します。
2. `nogoji.app` を「Applications」（アプリケーション）へドラッグします。

「ログイン時に起動する」は、nogoji がアプリケーションフォルダにあるときだけ使えます。

### 3. 最初の起動

nogoji は公証（Apple による確認）を受けていません。
そのため、最初はダブルクリックしても開けません。
macOS 15 以降は、右クリックの「開く」でも開けません。
次の手順で開きます。

1. アプリケーションフォルダの nogoji をダブルクリックします（この時点では開けません）。
2. 「システム設定」>「プライバシーとセキュリティ」を開きます。
3. nogoji についての表示にある「このまま開く」を押します。

nogoji は Dock には出ません。
起動すると、メニューバーにアイコンが出ます。

### 4. モデルのダウンロード

最初に起動すると、「nogoji の準備」ウィンドウが開きます。
このウィンドウには、ダウンロードする量と必要なディスクの空き、ダウンロード元が出ます。

1. 「ダウンロードする」を押します。
   押すまでは、何もダウンロードしません。
2. 終わるまで待ちます。
   ウィンドウを閉じても、ダウンロードは続きます。
3. 「準備できました。」と出たら完了です。

| ボタン | 動き |
| --- | --- |
| 中止 | ダウンロードを止めます |
| もう一度 | 止まったダウンロードを再開します。終わったファイルはそのまま使い、残りだけをダウンロードします |
| あとで | ウィンドウを閉じます。あとでダウンロードするときは、メニューバーのアイコンから「モデルをダウンロード…」を選びます |

### 5. アクセシビリティの許可

nogoji には、アクセシビリティの許可が必要です。
選んだ文章をコピーし、修正した文章を貼り付けるためです。

1. 「nogoji の準備」ウィンドウの「システム設定を開く」を押します。
   または、「システム設定」>「プライバシーとセキュリティ」>「アクセシビリティ」を開きます。
2. 一覧の nogoji をオンにします。
3. nogoji を起動し直します（メニューバーのアイコン >「終了」のあと、もう一度開きます）。

許可がないままショートカットを押すと、nogoji が案内を出します。

一覧の nogoji がオンなのに、ショートカットを押すと許可がないという案内が出るときは、次のようにします。

1. 一覧の nogoji を選び、「-」で一覧から消します。
2. 「+」を押し、アプリケーションフォルダの nogoji を足し直します。

## インストール（Windows）

### 1. ダウンロードと確認

[Releases](https://github.com/ykich/nogoji/releases) から、次の 2 つを同じフォルダにダウンロードします。

- `nogoji_0.4.0_x64-setup.exe`（インストーラー）
- `SHA256SUMS-windows.txt`

ダウンロードしたフォルダで、PowerShell から次のコマンドを実行します。
インストーラーが改ざんされていないかを確かめるためです。

```powershell
cd $HOME\Downloads
$file = 'nogoji_0.4.0_x64-setup.exe'
$line = Select-String -Path .\SHA256SUMS-windows.txt -Pattern $file -SimpleMatch
(Get-FileHash -Algorithm SHA256 $file).Hash -eq ($line.Line -split ' ')[0]
```

このコマンドは、インストーラーの SHA-256（ファイルの中身から計算する値）を、`SHA256SUMS-windows.txt` に書かれた値と比べます。
`True` と出れば問題ありません。
`False` と出たときは、そのインストーラーを実行せずに削除してください。

### 2. インストール

1. `nogoji_0.4.0_x64-setup.exe` をダブルクリックします。
2. 「Windows によって PC が保護されました」（SmartScreen の警告）が出ます。
   インストーラーに署名がないためです（「公証と署名」）。
   「1. ダウンロードと確認」のコマンドで `True` と出たときだけ、「詳細情報」を押し、「実行」を押します。
3. インストーラーの画面に従って進みます。
   インストール先のフォルダは、変えずにそのまま進みます（下の「インストール先とサインイン時の起動」）。
4. 最後の画面の「nogoji を実行(R)」がオンのままなら、インストーラーを閉じると nogoji が起動します。
   同じ画面の「デスクトップショートカットを作成する」も、最初はオンです。いらないときは外します。
   次からは、スタートメニューの nogoji から起動します。

- 管理者の権限はいりません。
  nogoji は、いまサインインしているユーザーだけに入ります。
- 既定のインストール先は `%LOCALAPPDATA%\nogoji` です（ふつうは `C:\Users\<ユーザー名>\AppData\Local\nogoji`）。
- ファイルの開き方によっては、SmartScreen の代わりに「開いているファイル - セキュリティの警告」が出ます。
  このときも、`True` と出たときだけ「実行(R)」を押してください。

nogoji は、起動するとタスクバーの右下（通知領域）にアイコンを出します。
アイコンが見えないときは、タスクバーの右端の「^」を押して探します。

### 3. モデルのダウンロード

最初に起動すると、「nogoji の準備」ウィンドウが開きます。
手順とボタンは、Mac と同じです（「インストール（Mac）」の「4. モデルのダウンロード」）。
Mac と違うのは、次の点です。

- 「あとで」で閉じたときは、通知領域の nogoji のアイコンから「モデルをダウンロード…」を選びます。
- モデルと辞書は `%LOCALAPPDATA%\nogoji\models` に保存します。

Windows には、Mac のアクセシビリティの許可にあたる手順はありません。

### インストール先とサインイン時の起動

「サインイン時に起動する」は、Mac の「ログイン時に起動する」にあたる設定です。
これは、nogoji を既定の `%LOCALAPPDATA%\nogoji` に入れたときに使えます。
`%LOCALAPPDATA%\Programs`、Program Files、Program Files (x86) のすぐ下のフォルダ（例: `%LOCALAPPDATA%\Programs\nogoji`）でも使えます。
ほかの場所に入れたときは、オンになりません。
このときは、いったんアンインストールして、既定のフォルダに入れ直してください。
ほかのユーザーも書き換えられるフォルダや、OneDrive などで同期しているフォルダでも使えません。

### WebView2

WebView2 は、nogoji のウィンドウを表示するための Microsoft の部品です。
Windows 11 と、更新している Windows 10 には、ふつう入っています。
入っていないときは、インストーラーが Microsoft から WebView2 をダウンロードして入れます。

## 使い方

1. ほかのアプリで、直したい文章を選びます。
2. ショートカットを押します。既定は、Mac が Control+Option+X（⌃⌥X）、Windows が Ctrl+Shift+X です。
3. nogoji のウィンドウで、変更を確かめます。
4. Enter で置き換えます。やめるときは Esc を押します。

nogoji は、選んだ文章を ⌘C で読み取り、修正後の文章を ⌘V で貼り付けます（Windows では Ctrl+C と Ctrl+V）。
クリップボードの中身は、貼り付けたあとに元へ戻します。
Windows では、クリップボードの履歴（Win+V）がオンなら、選んだ文章はそこに残ります（「通信とプライバシー」）。

直すところがないときは、ウィンドウに「修正なし」と出ます。
Enter か Esc で閉じます。

### ウィンドウのキー

| キー（Mac） | キー（Windows） | 動き |
| --- | --- | --- |
| Enter | Enter | 修正後の文章で置き換えます |
| Esc | Esc | やめます |
| ⌘E | Ctrl+E | 手で修正します。修正後の文章を、自分で正しい文に書き直せます |
| ⌘Enter | Ctrl+Enter | 手で修正した文章で置き換えます（手で修正しているとき） |
| Esc（手で修正しているとき） | Esc（手で修正しているとき） | 手で修正するのをやめ、結果の表示に戻ります |

### Windows で修正しないところ

Windows では、次の場所では修正しません。
ショートカットを押すと、nogoji は理由をウィンドウに表示します。

| 場所 | 理由 |
| --- | --- |
| コマンドプロンプト、PowerShell、Windows Terminal などのターミナル | Ctrl+C で、実行中の処理が止まることがあるため |
| リモートデスクトップや仮想マシンの画面 | キー操作が別のパソコンに届くため |
| 管理者として動いているアプリ | nogoji が送るキー操作を、Windows が届けないことがあるため |

パスワードなどを入力する欄でも、修正しません。
VS Code の中のターミナルなど、nogoji が見分けられないターミナル・リモートデスクトップ・仮想マシンもあります。
その中では、nogoji を使わないでください。

### 何も選んでいないとき

既定では、何も選ばずにショートカットを押しても、何も起きません。

設定の「何も選んでいないときは、入力欄の全文を修正する」をオンにすると、nogoji はカーソルのある入力欄の文章を ⌘A（Windows は Ctrl+A）ですべて選び、それを修正します。

- 入力欄でないところでは、全文を選びません。理由をウィンドウに短く表示します。
- パスワードの欄では使えません。
- 5,000 字までです。
- Esc でやめると、選択は解けます。カーソルは文の末尾に移ります（元の位置には戻りません）。
- 置き換えると、太字などの書式が失われることがあります。

### ひらがなにする語

nogoji は、修正の最後に、ふつうはひらがなで書く語をひらがなにします。
既定でオンです。
修正の強さには関わりません。

| 元の文章 | 修正後の文章 |
| --- | --- |
| 宿題は殆ど終わった。 | 宿題はほとんど終わった。 |
| ここに書いて下さい。 | ここに書いてください。 |
| 余り食べなかった。 | あまり食べなかった。 |

- 変わった語は、ほかの修正と同じく、ウィンドウの左右の表示に出ます。Esc でやめると、どの修正も当てはめません。
- 確かなときだけ変えます。例えば「お便りを下さい」の「下さい」や、「余りが出た」の「余り」は、そのまま残します。
- 「て」の後の「欲しい」は、いつもひらがなにします。「店に行って欲しい物を買う」のように「欲しい」が「ほしい物」の意味でも、「行ってほしい物」になります。読みは変わらず、書き方だけが変わります。
- コードや URL の中は変えません。
- オフにするには、設定ウィンドウの「ひらがなで書くのがふつうの語を、ひらがなにする」を外します。
  `config.toml` の `kana_style` を `false` にしても同じです。

### アイコンのメニュー

nogoji のアイコンを押すと、メニューが出ます。
アイコンは、Mac ではメニューバー、Windows ではタスクバーの右下（通知領域）にあります。
メニューの項目は、Mac と Windows で同じです。

| 項目 | 内容 |
| --- | --- |
| 1 行目（押せません） | モデルの状態です。例: 「準備できました」「モデルがまだありません」 |
| モデルをダウンロード… | 「nogoji の準備」ウィンドウを開きます。ファイルがそろうまで出ます |
| 設定… | 設定ウィンドウを開きます |
| 終了 | nogoji を終了します |

### 設定ウィンドウ

| 項目 | 内容 | 既定 |
| --- | --- | --- |
| ショートカット | 「変更」を押してから、新しい組み合わせを押します。Mac は Control、Option、Command のどれか、Windows は Ctrl、Alt、Win のどれかと、ほかのキーの組み合わせです | Mac: ⌃⌥X、Windows: Ctrl+Shift+X |
| 修正の強さ | 同じ読みの漢字の取り違えを、どのくらい積極的に直すかです。「控えめ」は正しい文をなるべく変えません。「強め」はもっと直しますが、正しい文を変えることも少し増えます | 強め |
| 英語のまま残す語 | 全文ローマ字のとき、ここにある語は打ったまま残します | なし |
| ひらがなにする語 | ひらがなで書くのがふつうの語を、ひらがなにします（上の「ひらがなにする語」） | オン |
| 選んでいないとき | 何も選んでいないときは、入力欄の全文を修正します | オフ |
| 起動 | Mac はログイン時、Windows はサインイン時に起動します（Windows で使える場所は「インストール（Windows）」の「インストール先とサインイン時の起動」） | オフ |
| このアプリについて | バージョンとライセンスを表示します | |

設定ファイル `config.toml` でも設定を変えられます。
書き換えたあとは、nogoji を起動し直してください。

| OS | 設定ファイルの場所 |
| --- | --- |
| Mac | `~/Library/Application Support/nogoji/config.toml` |
| Windows | `%APPDATA%\nogoji\config.toml` |

`%APPDATA%` は、ふつうは `C:\Users\<ユーザー名>\AppData\Roaming` です。

### Windows で config.toml にパスを書くとき

- フォルダの区切りは `/` で書きます（例: `models_dir = "D:/nogoji-models"`）。
- `\` で書くときは、`'` で囲むか（例: `models_dir = 'D:\nogoji-models'`）、`\\` と 2 つ重ねます（例: `models_dir = "D:\\nogoji-models"`）。
  `"` で囲んだ中に `\` を 1 つだけ書くと、正しく読めません。

### モデルを別の場所に置くとき（models_dir）

`config.toml` の `models_dir` で、モデルと辞書を置くフォルダを変えられます。
Mac と Windows で同じです。

- `models_dir` で別の場所を指定すると、nogoji はそこにはダウンロードしません。
  そこに自分で置いたモデルと辞書を使います。
- ほかのユーザーがモデルのファイルやフォルダを置き換えられる場所では、モデルを読み込みません。
- Windows では、外付けのドライブ、ネットワークの場所、OneDrive などで同期しているフォルダも使えません。
  Mac でも、外付けのドライブでは使えないことがあります。

Windows で既定の場所（`%LOCALAPPDATA%\nogoji\models`）を使うときは、`models_dir` を書かないでください。
同じ場所を書くと、別の場所として扱われ、ダウンロードしないことがあります。

### 困ったとき: GPU のドライバのせいで nogoji が落ちる・動かない

GPU のドライバの不具合で、nogoji が落ちたり動かなかったりすることがあります。
そのときは、GPU を使わないように設定できます。
Mac と Windows で同じです。

1. nogoji を終了します。
2. `config.toml` の `gpu_enabled` を `false` にします。
   この行がないときは、`gpu_enabled = false` の 1 行を足します（`[` で始まる行があれば、それより前に書きます）。
3. nogoji を起動します。

- モデルを CPU で動かすので、文章の修正に数秒かかります。
- この設定は、設定ウィンドウにはありません。
- 元に戻すときは、`gpu_enabled` を `true` にして、nogoji を起動し直します。

## 通信とプライバシー

nogoji がネットワークを使うのは、最初にモデルと辞書をダウンロードするときだけです。
「ダウンロードする」を押すまで、通信しません。
Mac と Windows で同じです。

| ファイル | ダウンロード元 | 大きさ |
| --- | --- | --- |
| zenz-v3.2-small | Hugging Face | 73,871,936 バイト |
| nogoji の修正用モデル（nogoji-proofread-v1） | Hugging Face | 1,498,332,544 バイト |
| SudachiDict（core） | GitHub | 76,937,904 バイト（zip） |

- ダウンロード元は Hugging Face と GitHub です（そこからの転送先を含みます）。
- nogoji は、届いたファイルの SHA-256 と大きさを、アプリに書かれた値と比べます。
  合わないファイルは使いません。
- 修正する文章を、パソコンの外へ送ることはありません。
- 利用状況の送信（テレメトリー）はしません。
- 更新の自動確認もしません。
  新しいバージョンは、[Releases](https://github.com/ykich/nogoji/releases) のページでお知らせします。

次の 3 つは、OS や Microsoft の部品の動きです。

- nogoji は、選んだ文章を ⌘C・Ctrl+C でコピーします。
  そのため文章は、OS のクリップボードを通ります。
  クリップボードの履歴（Windows の Win+V）や、デバイスの間の同期をオンにしていると、文章が履歴に残ったり、ほかのデバイスに届いたりします。
  nogoji が自分でクリップボードに書くもの（修正後の文章など）は、Windows の履歴と同期に入らないようにしています。
- Windows に WebView2 が入っていないときは、インストーラーが Microsoft から WebView2 をダウンロードします。
  WebView2 は、nogoji が画面の表示に使う Microsoft の部品です。
- WebView2 の診断データは、Windows の「設定」>「プライバシーとセキュリティ」>「診断とフィードバック」の「診断データ」の設定に従います。

## 公証と署名

### Mac

nogoji の作者は、有料の Apple Developer Program に登録していません。
そのため、nogoji は Apple の公証を受けていません。

- nogoji は、自己署名の証明書「nogoji release」で署名しています。
- 同じ証明書で署名した更新版なら、アクセシビリティの許可は更新後も残ります。

### Windows

- インストーラー（`nogoji_0.4.0_x64-setup.exe`）と、その中の `nogoji.exe` には、署名をしていません。
- そのため、SmartScreen が警告を出します（「インストール（Windows）」の「2. インストール」）。
- ファイルが改ざんされていないかは、SHA-256 で確かめます（「インストール（Windows）」の「1. ダウンロードと確認」）。

## アンインストール（Mac）

1. 「ログイン時に起動する」をオンにしていたら、設定ウィンドウの「起動」でオフにします。
   nogoji をもう開けないときは、`~/Library/LaunchAgents/dev.nogoji.desktop.plist` を削除します。
2. メニューバーのアイコンから「終了」を選びます。
3. `/Applications/nogoji.app` をゴミ箱に入れます。
4. データのフォルダ `~/Library/Application Support/nogoji` を削除します（下の注意を読んでください）。
   バージョン 0.1.0 は、手で修正した記録を、このフォルダの `feedback.jsonl` に保存していることがあります。
   このフォルダを削除すると、その記録も消えます。
5. アクセシビリティの一覧から nogoji を消します。
   一覧で nogoji を選んで「-」を押すか、次のコマンドを実行します。

```sh
tccutil reset Accessibility dev.nogoji.desktop
```

### データのフォルダの中身

| ファイル | 中身 |
| --- | --- |
| `config.toml` | 設定（`config.toml.bak` があることもあります） |
| `models/` | ダウンロードしたモデルと辞書（約 1.8 GB） |
| `words.txt` | 「英語のまま残す語」 |
| `feedback.jsonl` | バージョン 0.1.0 が保存した、手で修正した記録です（あなたの文章を含みます）。いらなければ、このファイルを削除してください |
| `window-state.json` | ウィンドウの大きさ |

次のコマンドは、このフォルダをまるごと削除します。

```sh
rm -rf ~/Library/Application\ Support/nogoji
```

注意: ダウンロードしたモデルと辞書（約 1.8 GB）も消えます。
nogoji を入れ直すと、もう一度ダウンロード（約 1.6 GB）が必要です。
設定と「英語のまま残す語」も元に戻せません。

`config.toml` の `models_dir` でモデルを別の場所に置いたときは、その場所も自分で削除してください。

## アンインストール（Windows）

1. 通知領域の nogoji のアイコンから「終了」を選びます。
2. 「設定」>「アプリ」>「インストールされているアプリ」で、nogoji の「…」>「アンインストール」を押します。
   インストールしたフォルダの `uninstall.exe` を実行しても同じです。
3. 「アプリケーションデータを削除する」を選ぶかどうかを決めます（下の表）。
   このチェックボックスは、最初は外れています。
4. 「アンインストール(U)」を押します。

どちらを選んでも、プログラムのファイル、スタートメニューとデスクトップのショートカット、「サインイン時に起動する」の登録は削除します。
インストール先のフォルダ（既定は `%LOCALAPPDATA%\nogoji`）は、空になったときだけ消えます。
モデルを残したときは、モデルがこのフォルダの中にあるので、フォルダも残ります。

「アプリケーションデータを削除する」を選ぶと、次の 3 つも削除します。

| 削除するもの | 場所 |
| --- | --- |
| 設定と「英語のまま残す語」 | `%APPDATA%\nogoji` |
| ダウンロードしたモデルと辞書（約 1.8 GB） | `%LOCALAPPDATA%\nogoji\models` |
| WebView2 のデータ | `%APPDATA%\dev.nogoji.desktop` と `%LOCALAPPDATA%\dev.nogoji.desktop` |

注意: モデルと辞書を削除すると、nogoji を入れ直したときに、もう一度ダウンロード（約 1.6 GB）が必要です。
設定と「英語のまま残す語」も元に戻せません。

`config.toml` の `models_dir` で別の場所に置いたモデルには、アンインストーラーは触れません。
その場所は、自分で削除してください。

### データのフォルダの中身（Windows）

| 場所 | ファイル | 中身 |
| --- | --- | --- |
| `%APPDATA%\nogoji` | `config.toml` | 設定（`config.toml.bak` があることもあります） |
| `%APPDATA%\nogoji` | `words.txt` | 「英語のまま残す語」 |
| `%APPDATA%\nogoji` | `window-state.json` | ウィンドウの大きさ |
| `%LOCALAPPDATA%\nogoji` | `models\` | ダウンロードしたモデルと辞書（約 1.8 GB） |

## ライセンス

nogoji は MIT ライセンスです。全文は [LICENSE](LICENSE) にあります。

ほかのソフトウェアのライセンスは、次の場所で読めます。

- 設定ウィンドウの「このアプリについて」>「ライセンスの全文を開く」（Mac・Windows）
- Mac: `nogoji.app/Contents/Resources/THIRD_PARTY_NOTICES.txt`
- Windows: インストールしたフォルダの `THIRD_PARTY_NOTICES.txt`（既定は `%LOCALAPPDATA%\nogoji\THIRD_PARTY_NOTICES.txt`）

Windows 版の一覧には、Windows 版だけに入る部品（Vulkan と WebView2 の SDK の一部など）も入っています。

モデルと辞書は、アプリには入っていません。
最初の起動のときに、元の配布元からダウンロードします。

| 名前 | 作者 | ライセンス | 配布元 |
| --- | --- | --- | --- |
| zenz-v3.2-small | Miwa-Keita | CC BY-SA 4.0 | Hugging Face `Miwa-Keita/zenz-v3.2-small-gguf` |
| nogoji の修正用モデル（nogoji-proofread-v1） | ykich | MIT | Hugging Face `ykich/nogoji-proofread-gguf` |
| SudachiDict（core、20261015） | Works Applications | Apache-2.0 | GitHub `WorksApplications/SudachiDict` |

nogoji の修正用モデルは、SB Intuitions の Sarashina2.2-1B-instruct をもとに微調整したモデルです。
もとのモデルのライセンスも MIT です。
両方のライセンスの全文は、Hugging Face のモデルのページにあります。
