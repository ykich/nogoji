//! ひらがなにする語の表（データ）。条件は Sudachi（同梱の SudachiDict、分割単位 C）の実際の解析に合わせてある。
//!
//! ひらがなは読み（`Morpheme::reading`）から作らない。Sudachi の読みは発音に寄せてある（例: 或いは → アルイワ）ため。
//! 読みは、同じ表記の別の語を除くための確かめにだけ使う。
//!
//! 入れなかった語と理由（品詞で使い分けを分けられない・ふつうの書き方として確かでない）は README を見る。
//! 例: 「て見る」「て置く」は、補助動詞（食べてみる・書いておく）と本動詞（振り返って見る・手に取って置く）が
//! 同じ品詞になるので入れていない。

/// 語の形と、ひらがなにした形。
#[derive(Debug, Clone, Copy)]
pub(super) enum Form {
    /// 表記がどれかとちょうど同じなら、`kana` に置き換える（送り仮名の揺れも並べる。例: 殆ど・殆んど）
    Word {
        surfaces: &'static [&'static str],
        kana: &'static str,
    },
    /// 表記が `stem` で始まり、残りが平仮名だけなら、`stem` だけを `kana` に置き換える（活用語尾は残す。例: 頂き → いただき）
    Stem { stem: &'static str, kana: &'static str },
}

/// 前の語との関係。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Before {
    /// どこでも
    Anywhere,
    /// すぐ前が接続助詞の「て」「で」（補助動詞・補助形容詞。例: 書いて下さい）
    TeDe,
    /// 文の頭（文の初め・句点・開き括弧の後。あいだの改行・空白は飛ばす）で、すぐ後が接続助詞の「て」、その後が用言・助詞・助動詞でない
    /// （接続詞の「従って」。「規則に従って」「従ってください」は除く）
    SentenceStartConjunction,
}

/// 後ろの語との関係。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    Anything,
    /// すぐ後の語の表記がどれかと同じとき（例: 因み + に）
    Surface(&'static [&'static str]),
    /// すぐ後の語の表記がどれでもないとき（例: 又 + は は「又は」なので除く）
    NotSurface(&'static [&'static str]),
    /// すぐ後の語の活用の型が `conjugation` のどれでもないとき（例: 居 + られる は尊敬の「おられる」なので除く）。
    /// さらに、表記が語幹だけ（活用語尾がない）なら、すぐ後の語の品詞（大分類）が `pos_after_bare_stem` のどれでもないとき
    /// （例: 居 + 場所 は「居場所」を割ったものなので除く。「居る人」「居た人」は変える）
    NotBefore {
        conjugation: &'static [&'static str],
        pos_after_bare_stem: &'static [&'static str],
    },
    /// 同じ節（読点・句点・改行・「て」「で」のほかの接続助詞まで）の後ろに打ち消し（ない・ず・ぬ・ません）があるとき
    NegationInClause,
}

/// 表の1行。条件をすべて満たす語だけをひらがなにする。
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub form: Form,
    /// 品詞の大分類（`pos[0]`）がどれかと同じ（空ならどれでも）
    pub pos: &'static [&'static str],
    /// 活用の型（`pos[4]`）がどれかと同じ（空ならどれでも）
    pub conjugation: &'static [&'static str],
    /// 読み（片仮名）がこれで始まる（同じ表記の別の語を除く）
    pub reading: &'static str,
    pub before: Before,
    pub after: After,
}

const ANY: &[&str] = &[];
const NOUN: &[&str] = &["名詞"];
const ADVERB: &[&str] = &["副詞"];
const CONJUNCTION: &[&str] = &["接続詞"];
const ADVERB_OR_CONJUNCTION: &[&str] = &["副詞", "接続詞"];
const VERB: &[&str] = &["動詞"];
const ADJECTIVE: &[&str] = &["形容詞"];

/// 「居」の後ろの条件: 尊敬の「られる」（居られる。いられる か おられる か決まらない）の前と、
/// 語幹だけの「居」が名詞の前（居場所を割ったもの）では変えない。
const NOT_HONORIFIC_NOR_SPLIT_NOUN: After = After::NotBefore {
    conjugation: &["助動詞-レル"],
    pos_after_bare_stem: NOUN,
};

/// どこでも、表記だけで決まる語。
const fn word(
    surfaces: &'static [&'static str],
    kana: &'static str,
    pos: &'static [&'static str],
    reading: &'static str,
) -> Entry {
    Entry {
        form: Form::Word { surfaces, kana },
        pos,
        conjugation: ANY,
        reading,
        before: Before::Anywhere,
        after: After::Anything,
    }
}

/// 「て」「で」の後の補助動詞・補助形容詞（活用語尾は残す）。
const fn auxiliary(
    stem: &'static str,
    kana: &'static str,
    pos: &'static [&'static str],
    conjugation: &'static [&'static str],
    reading: &'static str,
) -> Entry {
    Entry {
        form: Form::Stem { stem, kana },
        pos,
        conjugation,
        reading,
        before: Before::TeDe,
        after: After::Anything,
    }
}

pub(super) const ENTRIES: &[Entry] = &[
    // 常用漢字表にない字・表にない読み
    word(&["殆ど", "殆んど"], "ほとんど", ANY, "ホトンド"),
    word(&["予め"], "あらかじめ", ANY, "アラカジメ"),
    word(&["敢えて", "敢て"], "あえて", ANY, "アエテ"),
    word(&["概ね"], "おおむね", ANY, "オオムネ"),
    word(&["先ず"], "まず", ADVERB, "マズ"),
    word(&["尚"], "なお", ADVERB_OR_CONJUNCTION, "ナオ"),
    word(&["暫く"], "しばらく", ANY, "シバラク"),
    word(&["沢山"], "たくさん", ANY, "タクサン"),
    word(&["丁度"], "ちょうど", ANY, "チョウド"),
    word(&["勿論"], "もちろん", ANY, "モチロン"),
    word(&["漸く"], "ようやく", ANY, "ヨウヤク"),
    word(&["寧ろ"], "むしろ", ANY, "ムシロ"),
    word(&["折角"], "せっかく", ANY, "セッカク"),
    word(&["流石"], "さすが", ANY, "サスガ"),
    word(&["何故"], "なぜ", ANY, "ナゼ"),
    Entry {
        form: Form::Stem {
            stem: "宜",
            kana: "よろ",
        },
        pos: &["形容詞", "副詞"],
        conjugation: ANY,
        reading: "ヨロシ",
        before: Before::Anywhere,
        after: After::Anything,
    },
    word(&["迄"], "まで", &["助詞"], "マデ"),
    word(&["筈"], "はず", NOUN, "ハズ"),
    word(&["為"], "ため", NOUN, "タメ"),
    word(&["即ち"], "すなわち", ANY, "スナワチ"),
    word(&["或いは"], "あるいは", ANY, "アルイ"),
    word(&["然し"], "しかし", ANY, "シカシ"),
    Entry {
        after: After::Surface(&["に"]),
        ..word(&["因み"], "ちなみ", ANY, "チナミ")
    },
    // 内閣訓令（公用文）でかなで書く語
    word(&["且つ"], "かつ", ANY, "カツ"),
    word(&["但し"], "ただし", CONJUNCTION, "タダシ"),
    Entry {
        after: After::NotSurface(&["は"]),
        ..word(&["又"], "また", ADVERB_OR_CONJUNCTION, "マタ")
    },
    Entry {
        before: Before::SentenceStartConjunction,
        ..word(&["従っ"], "したがっ", VERB, "シタガッ")
    },
    auxiliary("下", "くだ", VERB, &["五段-ラ行"], "クダサ"),
    auxiliary("頂", "いただ", VERB, &["五段-カ行", "下一段-カ行"], "イタダ"),
    auxiliary("欲", "ほ", ADJECTIVE, ANY, "ホシ"),
    Entry {
        after: NOT_HONORIFIC_NOR_SPLIT_NOUN,
        ..auxiliary("居", "い", VERB, &["上一段-ア行"], "イ")
    },
    // 居ります（おります）
    Entry {
        after: NOT_HONORIFIC_NOR_SPLIT_NOUN,
        ..auxiliary("居", "お", VERB, &["五段-ラ行"], "オ")
    },
    auxiliary("有", "あ", VERB, &["五段-ラ行"], "ア"),
    // 出来る（どの活用も。出来事・出来上がる・名詞の「出来」は除く）
    Entry {
        form: Form::Stem {
            stem: "出来",
            kana: "でき",
        },
        pos: VERB,
        conjugation: &["上一段-カ行"],
        reading: "デキ",
        before: Before::Anywhere,
        after: After::Anything,
    },
    word(&["出来れば"], "できれば", ADVERB, "デキレバ"),
    word(&["出来るだけ"], "できるだけ", ADVERB, "デキルダケ"),
    word(&["出来る限り"], "できるかぎり", ADVERB, "デキルカギリ"),
    // 副詞の「余り」は、後ろに打ち消しがあるときだけ（余りが出た・千円余り・余りにも は残す）
    Entry {
        after: After::NegationInClause,
        ..word(&["余り"], "あまり", ADVERB, "アマリ")
    },
];
