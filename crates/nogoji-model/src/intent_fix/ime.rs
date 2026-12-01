//! 仮名とローマ字入力のキー列を行き来する表（意図どおりの直し の候補作りの部品）。
//!
//! Python の試作が使う評価用の部品（`nogoji_eval.kana_romaji` の `IME_TABLE` / `ime_convert` / `to_keys` と、
//! `nogoji_eval.deletion_data.to_hiragana`）と同じ結果を出す。表はキーボードと IME の規則から作る（データは見ない）。
//! romaji 段階の表（`romaji::kana`）とは、受け付ける打ち方（c の行・`xtsu` など）が違うので使い回さない。

use std::collections::HashMap;
use std::sync::OnceLock;

const VOWELS: &str = "aiueo";
const SOKUON: char = 'っ';
const HATSUON: char = 'ん';
const SOKUON_KEYS: &str = "xtu";
const HATSUON_KEYS: &str = "nn";
/// 「ん」を n 1つで打てない続き方（母音・や行・な行）。この前では nn と打つ
const HATSUON_NEEDS_DOUBLE: &str = "aiueony";
/// 「っ」を次の子音の重ね打ちで打てない続き方。この前では xtu と打つ
const SOKUON_NOT_DOUBLED: &str = "aiueonx-";

/// 子音 → その行の仮名（あ段からお段の順）。c の行は MS-IME の割り当て
const BASIC_ROWS: [(&str, &str); 14] = [
    ("", "あいうえお"),
    ("k", "かきくけこ"),
    ("g", "がぎぐげご"),
    ("s", "さしすせそ"),
    ("z", "ざじずぜぞ"),
    ("t", "たちつてと"),
    ("d", "だぢづでど"),
    ("n", "なにぬねの"),
    ("h", "はひふへほ"),
    ("b", "ばびぶべぼ"),
    ("p", "ぱぴぷぺぽ"),
    ("m", "まみむめも"),
    ("r", "らりるれろ"),
    ("c", "かしくせこ"),
];
/// 子音 → い段の仮名。後ろに「ゃぃゅぇょ」が付く（kya → きゃ）
const YOUON_BASES: [(&str, char); 19] = [
    ("ky", 'き'),
    ("gy", 'ぎ'),
    ("sy", 'し'),
    ("sh", 'し'),
    ("zy", 'じ'),
    ("jy", 'じ'),
    ("j", 'じ'),
    ("ty", 'ち'),
    ("ch", 'ち'),
    ("cy", 'ち'),
    ("dy", 'ぢ'),
    ("ny", 'に'),
    ("hy", 'ひ'),
    ("by", 'び'),
    ("py", 'ぴ'),
    ("my", 'み'),
    ("ry", 'り'),
    ("th", 'て'),
    ("dh", 'で'),
];
const YOUON_SUFFIXES: &str = "ゃぃゅぇょ";
/// 子音 → 仮名。後ろに「ぁぃぅぇぉ」が付く（fa → ふぁ）
const SMALL_VOWEL_BASES: [(&str, char); 4] = [("f", 'ふ'), ("v", 'ゔ'), ("ts", 'つ'), ("q", 'く')];
const SMALL_VOWELS: &str = "ぁぃぅぇぉ";
const SMALL_KANA_PREFIXES: &str = "xl";
const SMALL_KANA_KEYS: [(&str, &str); 11] = [
    ("a", "ぁ"),
    ("i", "ぃ"),
    ("u", "ぅ"),
    ("e", "ぇ"),
    ("o", "ぉ"),
    ("ya", "ゃ"),
    ("yu", "ゅ"),
    ("yo", "ょ"),
    ("tu", "っ"),
    ("tsu", "っ"),
    ("wa", "ゎ"),
];
/// 上の規則より優先する割り当て
const EXPLICIT_KEYS: [(&str, &str); 18] = [
    ("ya", "や"),
    ("yu", "ゆ"),
    ("yo", "よ"),
    ("wa", "わ"),
    ("wo", "を"),
    ("wi", "うぃ"),
    ("we", "うぇ"),
    ("shi", "し"),
    ("chi", "ち"),
    ("tsu", "つ"),
    ("fu", "ふ"),
    ("ji", "じ"),
    ("vu", "ゔ"),
    ("qu", "く"),
    ("twu", "とぅ"),
    ("dwu", "どぅ"),
    ("nn", "ん"),
    ("-", "ー"),
];
/// 仮名からキー列にするときに使う打ち方。同じ仮名に複数あるときは後ろのものが勝つ
const CANONICAL_CONSONANTS: [&str; 13] = ["", "k", "g", "s", "z", "t", "d", "n", "h", "b", "p", "m", "r"];
const CANONICAL_YOUON: [&str; 11] = ["ky", "gy", "sy", "ty", "dy", "ny", "hy", "by", "py", "my", "ry"];
const CANONICAL_YOUON_VOWELS: &str = "auo";
const CANONICAL_EXTRA_KEYS: [&str; 41] = [
    "ya", "yu", "yo", "wa", "wo", "vu", "-", "ji", "ja", "ju", "jo", "je", "fa", "fi", "fe", "fo", "thi", "dhi", "wi",
    "we", "sye", "tye", "va", "vi", "ve", "vo", "twu", "dwu", "tsa", "tsi", "tse", "tso", "xa", "xi", "xu", "xe", "xo",
    "xya", "xyu", "xyo", "xwa",
];

/// IME の表（キー列 → 仮名）。`entries` は Python の dict と同じ入れた順（同じキーは最初に入れた位置のまま値だけ替わる）。
pub(crate) struct ImeTable {
    pub(crate) entries: Vec<(String, String)>,
    index: HashMap<String, usize>,
    /// 仮名（1〜2字）→ キー列（Python の `KEY_TABLE`）
    key_table: HashMap<String, String>,
    max_keys: usize,
    max_kana_unit: usize,
}

impl ImeTable {
    fn insert(&mut self, keys: String, kana: String) {
        match self.index.get(&keys) {
            Some(&position) => self.entries[position].1 = kana,
            None => {
                self.index.insert(keys.clone(), self.entries.len());
                self.entries.push((keys, kana));
            }
        }
    }

    pub(crate) fn get(&self, keys: &str) -> Option<&str> {
        self.index.get(keys).map(|&position| self.entries[position].1.as_str())
    }
}

fn build() -> ImeTable {
    let mut table = ImeTable {
        entries: Vec::new(),
        index: HashMap::new(),
        key_table: HashMap::new(),
        max_keys: 0,
        max_kana_unit: 0,
    };
    for (consonant, row) in BASIC_ROWS {
        for (vowel, kana) in VOWELS.chars().zip(row.chars()) {
            table.insert(format!("{consonant}{vowel}"), kana.to_string());
        }
    }
    for (consonant, base) in YOUON_BASES {
        for (vowel, small) in VOWELS.chars().zip(YOUON_SUFFIXES.chars()) {
            table.insert(format!("{consonant}{vowel}"), format!("{base}{small}"));
        }
    }
    for (consonant, base) in SMALL_VOWEL_BASES {
        for (vowel, small) in VOWELS.chars().zip(SMALL_VOWELS.chars()) {
            table.insert(format!("{consonant}{vowel}"), format!("{base}{small}"));
        }
    }
    for prefix in SMALL_KANA_PREFIXES.chars() {
        for (keys, kana) in SMALL_KANA_KEYS {
            table.insert(format!("{prefix}{keys}"), kana.to_string());
        }
    }
    for (keys, kana) in EXPLICIT_KEYS {
        table.insert(keys.to_string(), kana.to_string());
    }
    fill_key_table(&mut table);
    table
}

/// 仮名 → キー列の表と、長さの上限（Python の `KEY_TABLE` / `MAX_IME_KEYS` / `MAX_KANA_UNIT`）。
fn fill_key_table(table: &mut ImeTable) {
    let mut canonical: Vec<String> = Vec::new();
    for consonant in CANONICAL_CONSONANTS {
        canonical.extend(VOWELS.chars().map(|vowel| format!("{consonant}{vowel}")));
    }
    for base in CANONICAL_YOUON {
        canonical.extend(CANONICAL_YOUON_VOWELS.chars().map(|vowel| format!("{base}{vowel}")));
    }
    canonical.extend(CANONICAL_EXTRA_KEYS.iter().map(|keys| keys.to_string()));
    for keys in canonical {
        let kana = table.get(&keys).map(str::to_string).unwrap_or_default();
        table.key_table.insert(kana, keys);
    }
    table.max_keys = table
        .entries
        .iter()
        .map(|(keys, _)| keys.chars().count())
        .max()
        .unwrap_or(0);
    table.max_kana_unit = table
        .key_table
        .keys()
        .map(|kana| kana.chars().count())
        .max()
        .unwrap_or(0);
}

pub(crate) fn ime_table() -> &'static ImeTable {
    static TABLE: OnceLock<ImeTable> = OnceLock::new();
    TABLE.get_or_init(build)
}

/// キー列を仮名にする（Python の `ime_convert`）。仮名にならないキーは、打った英小文字のまま残す。
///
/// - 表にある並びは、長いものを優先して仮名にする
/// - 表にない並びの先頭の n は「ん」
/// - 同じ子音が2つ続いたら、1つ目は「っ」
pub(crate) fn ime_convert(keys: &str) -> String {
    let table = ime_table();
    let keys: Vec<char> = keys.chars().collect();
    let mut result = String::new();
    let mut position = 0;
    'outer: while position < keys.len() {
        for size in (1..=table.max_keys.min(keys.len() - position)).rev() {
            let chunk: String = keys[position..position + size].iter().collect();
            if let Some(kana) = table.get(&chunk) {
                result.push_str(kana);
                position += size;
                continue 'outer;
            }
        }
        result.push(convert_single_key(&keys, position));
        position += 1;
    }
    result
}

fn convert_single_key(keys: &[char], position: usize) -> char {
    let key = keys[position];
    if key == 'n' {
        return HATSUON;
    }
    let doubled = keys.get(position + 1) == Some(&key);
    if doubled && key.is_alphabetic() && !VOWELS.contains(key) {
        return SOKUON;
    }
    key
}

/// 平仮名（と長音記号）を、ローマ字入力のキー列にする（Python の `to_keys`）。
/// 表にない字を含むとき、または `ime_convert` で元に戻らないときは `None`。
pub(crate) fn to_keys(hiragana: &str) -> Option<String> {
    let units = split_units(hiragana)?;
    let mut keys = String::new();
    for unit in units.iter().rev() {
        keys = unit_keys(unit, &keys) + &keys;
    }
    (ime_convert(&keys) == hiragana).then_some(keys)
}

/// キーを打つ単位（「きゃ」は1単位）に分ける。表にない字があれば `None`。
fn split_units(hiragana: &str) -> Option<Vec<String>> {
    let table = ime_table();
    let chars: Vec<char> = hiragana.chars().collect();
    let mut units = Vec::new();
    let mut position = 0;
    'outer: while position < chars.len() {
        for size in (1..=table.max_kana_unit.min(chars.len() - position)).rev() {
            let unit: String = chars[position..position + size].iter().collect();
            if table.key_table.contains_key(&unit) || unit == SOKUON.to_string() || unit == HATSUON.to_string() {
                units.push(unit);
                position += size;
                continue 'outer;
            }
        }
        return None;
    }
    Some(units)
}

/// 1単位のキー列。「ん」と「っ」は後ろに続くキーで打ち方が変わる。
fn unit_keys(unit: &str, following_keys: &str) -> String {
    let next_key = following_keys.chars().next();
    if unit == HATSUON.to_string() {
        let single = next_key.is_some_and(|key| !HATSUON_NEEDS_DOUBLE.contains(key));
        return if single { "n" } else { HATSUON_KEYS }.to_string();
    }
    if unit == SOKUON.to_string() {
        return match next_key {
            Some(key) if !SOKUON_NOT_DOUBLED.contains(key) => key.to_string(),
            _ => SOKUON_KEYS.to_string(),
        };
    }
    ime_table().key_table[unit].clone()
}

/// 片仮名（ァ〜ヶ）を平仮名にする。ー などはそのまま（Python の `deletion_data.to_hiragana`）。
pub(crate) fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// 平仮名（ぁ〜ゖ）を片仮名にする（Python の試作の `to_kata`）。
pub(crate) fn to_katakana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'ぁ'..='ゖ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// 片仮名の語の字か（ァ〜ヺ と ー）。
pub(crate) fn is_katakana(c: char) -> bool {
    matches!(c, 'ァ'..='ヺ' | 'ー')
}

/// 平仮名か（ぁ〜ゖ。ー は含めない）。
pub(crate) fn is_hiragana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ')
}
