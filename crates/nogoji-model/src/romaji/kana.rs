//! 仮名とローマ字入力のキー列を行き来する。Python の `kana_romaji` と同じ表と規則。
//!
//! - [`to_keys`] … 平仮名を、ローマ字入力で打つときのキー列にする
//! - [`ime_convert`] … キー列を、日本語 IME のローマ字入力と同じ規則で仮名に戻す
//!
//! 表はキーボードと IME の規則から作る（評価用のデータは参照しない）。

use std::collections::HashMap;
use std::sync::OnceLock;

pub const VOWELS: &str = "aiueo";
/// 母音の平仮名（`VOWELS` を打つ仮名）。子音だけ先に確定して母音が抜けた形（kういう の「う」）を見るのに使う
pub const VOWEL_KANA: &str = "あいうえお";
const LONG_VOWEL_KEY: &str = "-";
const LONG_VOWEL_MARK: &str = "ー";
const SOKUON: &str = "っ";
const HATSUON: &str = "ん";
const SOKUON_KEYS: &str = "xtu";
/// 「ん」を打つキー
pub const HATSUON_KEYS: &str = "nn";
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
const YOUON_BASES: [(&str, &str); 19] = [
    ("ky", "き"),
    ("gy", "ぎ"),
    ("sy", "し"),
    ("sh", "し"),
    ("zy", "じ"),
    ("jy", "じ"),
    ("j", "じ"),
    ("ty", "ち"),
    ("ch", "ち"),
    ("cy", "ち"),
    ("dy", "ぢ"),
    ("ny", "に"),
    ("hy", "ひ"),
    ("by", "び"),
    ("py", "ぴ"),
    ("my", "み"),
    ("ry", "り"),
    ("th", "て"),
    ("dh", "で"),
];
const YOUON_SUFFIXES: &str = "ゃぃゅぇょ";
/// 子音 → 仮名。後ろに「ぁぃぅぇぉ」が付く（fa → ふぁ）
const SMALL_VOWEL_BASES: [(&str, &str); 4] = [("f", "ふ"), ("v", "ゔ"), ("ts", "つ"), ("q", "く")];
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
    ("nn", HATSUON),
    (LONG_VOWEL_KEY, LONG_VOWEL_MARK),
];
/// 仮名からキー列にするときに使う打ち方。同じ仮名に複数あるときは後ろのものが勝つ（訓令式寄り）
const CANONICAL_CONSONANTS: [&str; 13] = ["", "k", "g", "s", "z", "t", "d", "n", "h", "b", "p", "m", "r"];
const CANONICAL_YOUON: [&str; 11] = ["ky", "gy", "sy", "ty", "dy", "ny", "hy", "by", "py", "my", "ry"];
const CANONICAL_YOUON_VOWELS: &str = "auo";
const CANONICAL_EXTRA_KEYS: [&str; 41] = [
    "ya", "yu", "yo", "wa", "wo", "vu", "-", "ji", "ja", "ju", "jo", "je", "fa", "fi", "fe", "fo", "thi", "dhi", "wi",
    "we", "sye", "tye", "va", "vi", "ve", "vo", "twu", "dwu", "tsa", "tsi", "tse", "tso", "xa", "xi", "xu", "xe", "xo",
    "xya", "xyu", "xyo", "xwa",
];

struct Tables {
    /// キー列 → 仮名
    ime: HashMap<String, String>,
    /// 仮名（1〜2字）→ キー列
    keys: HashMap<String, String>,
    max_ime_keys: usize,
    max_kana_unit: usize,
}

fn insert_row(table: &mut HashMap<String, String>, consonant: &str, kana: &str) {
    for (vowel, kana) in VOWELS.chars().zip(kana.chars()) {
        table.insert(format!("{consonant}{vowel}"), kana.to_string());
    }
}

fn insert_suffixed(table: &mut HashMap<String, String>, consonant: &str, base: &str, smalls: &str) {
    for (vowel, small) in VOWELS.chars().zip(smalls.chars()) {
        table.insert(format!("{consonant}{vowel}"), format!("{base}{small}"));
    }
}

fn build_ime_table() -> HashMap<String, String> {
    let mut table = HashMap::new();
    for (consonant, row) in BASIC_ROWS {
        insert_row(&mut table, consonant, row);
    }
    for (consonant, base) in YOUON_BASES {
        insert_suffixed(&mut table, consonant, base, YOUON_SUFFIXES);
    }
    for (consonant, base) in SMALL_VOWEL_BASES {
        insert_suffixed(&mut table, consonant, base, SMALL_VOWELS);
    }
    for prefix in SMALL_KANA_PREFIXES.chars() {
        for (keys, kana) in SMALL_KANA_KEYS {
            table.insert(format!("{prefix}{keys}"), kana.to_string());
        }
    }
    for (keys, kana) in EXPLICIT_KEYS {
        table.insert(keys.to_string(), kana.to_string());
    }
    table
}

fn canonical_keys() -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for consonant in CANONICAL_CONSONANTS {
        keys.extend(VOWELS.chars().map(|vowel| format!("{consonant}{vowel}")));
    }
    for base in CANONICAL_YOUON {
        keys.extend(CANONICAL_YOUON_VOWELS.chars().map(|vowel| format!("{base}{vowel}")));
    }
    keys.extend(CANONICAL_EXTRA_KEYS.iter().map(|keys| keys.to_string()));
    keys
}

fn build_tables() -> Tables {
    let ime = build_ime_table();
    let mut keys = HashMap::new();
    for canonical in canonical_keys() {
        if let Some(kana) = ime.get(&canonical) {
            keys.insert(kana.clone(), canonical);
        }
    }
    let max_ime_keys = ime.keys().map(|k| k.chars().count()).max().unwrap_or(1);
    let max_kana_unit = keys.keys().map(|k| k.chars().count()).max().unwrap_or(1);
    Tables {
        ime,
        keys,
        max_ime_keys,
        max_kana_unit,
    }
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(build_tables)
}

/// キー列 → 仮名の表（確認用）。
pub fn ime_table() -> &'static HashMap<String, String> {
    &tables().ime
}

/// 仮名 → キー列の表（確認用）。
pub fn key_table() -> &'static HashMap<String, String> {
    &tables().keys
}

fn is_ascii_alpha(ch: char) -> bool {
    ch.is_ascii_alphabetic()
}

fn convert_single_key(keys: &[char], position: usize) -> String {
    let key = keys[position];
    if key == 'n' {
        return HATSUON.to_string();
    }
    let doubled = keys.get(position + 1) == Some(&key);
    if doubled && is_ascii_alpha(key) && !VOWELS.contains(key) {
        return SOKUON.to_string();
    }
    key.to_string()
}

/// キー列を仮名にする。仮名にならないキーは、打った英小文字のまま残す。
///
/// - 表にある並びは、長いものを優先して仮名にする
/// - 表にない並びの先頭の n は「ん」
/// - 同じ子音が2つ続いたら、1つ目は「っ」
pub fn ime_convert(keys: &str) -> String {
    let tables = tables();
    let chars: Vec<char> = keys.chars().collect();
    let mut result = String::new();
    let mut position = 0;
    while position < chars.len() {
        let longest = tables.max_ime_keys.min(chars.len() - position);
        let found = (1..=longest).rev().find_map(|size| {
            let chunk: String = chars[position..position + size].iter().collect();
            tables.ime.get(&chunk).map(|kana| (size, kana))
        });
        match found {
            Some((size, kana)) => {
                result.push_str(kana);
                position += size;
            }
            None => {
                result.push_str(&convert_single_key(&chars, position));
                position += 1;
            }
        }
    }
    result
}

/// キーを打つ単位（「きゃ」は1単位）に分ける。表にない字があれば `None`。
fn split_units(hiragana: &[char]) -> Option<Vec<String>> {
    let tables = tables();
    let mut units = Vec::new();
    let mut position = 0;
    while position < hiragana.len() {
        let longest = tables.max_kana_unit.min(hiragana.len() - position);
        let unit = (1..=longest).rev().find_map(|size| {
            let unit: String = hiragana[position..position + size].iter().collect();
            (tables.keys.contains_key(&unit) || unit == SOKUON || unit == HATSUON).then_some((size, unit))
        })?;
        units.push(unit.1);
        position += unit.0;
    }
    Some(units)
}

/// 1単位のキー列。「ん」と「っ」は後ろに続くキーで打ち方が変わる。
fn unit_keys(unit: &str, following: &str) -> String {
    let next = following.chars().next();
    if unit == HATSUON {
        let single = next.is_some_and(|key| !HATSUON_NEEDS_DOUBLE.contains(key));
        return if single {
            "n".to_string()
        } else {
            HATSUON_KEYS.to_string()
        };
    }
    if unit == SOKUON {
        return match next {
            Some(key) if !SOKUON_NOT_DOUBLED.contains(key) => key.to_string(),
            _ => SOKUON_KEYS.to_string(),
        };
    }
    tables().keys.get(unit).cloned().unwrap_or_default()
}

/// 平仮名（と長音記号）を、ローマ字入力のキー列にする。表にない字を含むとき、ime_convert で元に戻らないときは `None`。
pub fn to_keys(hiragana: &str) -> Option<String> {
    let chars: Vec<char> = hiragana.chars().collect();
    let units = split_units(&chars)?;
    let mut keys = String::new();
    for unit in units.iter().rev() {
        keys = unit_keys(unit, &keys) + &keys;
    }
    (ime_convert(&keys) == hiragana).then_some(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_round_trips_through_keys() {
        for kana in ["さむい", "ちいさいころ", "かのじょ", "きって", "しゃしん", "こんにちは"]
        {
            let keys = to_keys(kana).unwrap_or_default();
            assert_eq!(ime_convert(&keys), kana, "{kana}");
        }
    }

    #[test]
    fn ime_convert_handles_hatsuon_sokuon_and_leftovers() {
        assert_eq!(ime_convert("ten"), "てん");
        assert_eq!(ime_convert("kitte"), "きって");
        assert_eq!(ime_convert("kro"), "kろ");
        assert_eq!(ime_convert("konnnichiha"), "こんにちは");
    }

    #[test]
    fn hatsuon_is_typed_nn_before_a_vowel_and_n_before_a_consonant() {
        assert_eq!(to_keys("ほんや").as_deref(), Some("honnya"));
        assert_eq!(to_keys("かんじ").as_deref(), Some("kanji"));
        assert_eq!(to_keys("か😀"), None);
    }
}
