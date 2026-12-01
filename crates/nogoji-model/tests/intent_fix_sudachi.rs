//! 意図どおりの直しの見つけ方（`intent_fix::find_proposals`）を、実際の Sudachi で、Python の試作の結果と比べる。
//! 期待する値は、Python の試作（`detect.proposals`、厳しいほう）がこの文に返したもの（2026-12-01）。文はこの試験のために作ったもの。
//!
//! Sudachi の辞書が要るので、普通の `cargo test` では動かさない（`#[ignore]`。tests/models.rs と同じ）:
//!
//! ```sh
//! cargo test -p nogoji-model --features llama --test intent_fix_sudachi -- --ignored
//! ```
//!
//! 場所は `NOGOJI_SUDACHI_DICT`（省くと eval/.venv の sudachidict_core）。辞書がなければ失敗する（黙って通さない）。

use std::path::PathBuf;

use nogoji_core::SudachiReading;
use nogoji_model::intent_fix::find_proposals;

const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const DEFAULT_DICT: &str = "eval/.venv/lib/python3.12/site-packages/sudachidict_core/resources/system.dic";

fn dictionary() -> SudachiReading {
    let path = std::env::var("NOGOJI_SUDACHI_DICT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(REPO_ROOT).join(DEFAULT_DICT));
    SudachiReading::open(&path)
        .unwrap_or_else(|error| panic!("Sudachi の辞書を開けない（{}）: {error}", path.display()))
}

/// 直す所を (kind, start, end, orig, cand, cause) の並びにする（並び順は Python と同じとは限らないので並べ替える）。
fn found(sudachi: &SudachiReading, text: &str) -> Vec<(String, usize, usize, String, String, String)> {
    let mut rows: Vec<_> = find_proposals(sudachi, text)
        .expect("解析")
        .into_iter()
        .map(|p| {
            let kind = serde_json::to_value(p.kind)
                .expect("書く")
                .as_str()
                .expect("文字列")
                .to_string();
            (kind, p.start, p.end, p.orig, p.cand, p.cause.as_str().to_string())
        })
        .collect();
    rows.sort();
    rows
}

fn row(
    kind: &str,
    start: usize,
    end: usize,
    orig: &str,
    cand: &str,
    cause: &str,
) -> (String, usize, usize, String, String, String) {
    (
        kind.to_string(),
        start,
        end,
        orig.to_string(),
        cand.to_string(),
        cause.to_string(),
    )
}

#[test]
#[ignore = "Sudachi の辞書（system.dic）が要る"]
fn proposals_match_the_python_prototype() {
    let sudachi = dictionary();
    assert_eq!(
        found(&sudachi, "資料のプリンチを配った。"),
        vec![
            row("katakana-word", 3, 7, "プリンチ", "プリンツ", "adjacent-key"),
            row("katakana-word", 3, 7, "プリンチ", "プリント", "adjacent-key"),
        ]
    );
    assert_eq!(
        found(&sudachi, "昨日メールそ送った。"),
        vec![row("particle", 5, 6, "そ", "を", "adjacent-key")]
    );
    // 「し」は辞書形が する の動詞なので、名詞の後ろでも怪しい語にしない（Python も直す所なし）
    assert_eq!(found(&sudachi, "昨日メールした。"), vec![]);
}
