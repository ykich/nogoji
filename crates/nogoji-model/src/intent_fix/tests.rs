//! 意図どおりの直しの、候補・表・決まり・当て方の試験（解析器も採点も使わない）。
//! 行ごとの流れの試験は `tests_lines.rs`。Sudachi とモデルを使う突き合わせは `examples/intent_fix_probe.rs`。

use std::collections::BTreeSet;

use nogoji_core::{apply_edits, Edit, KeptEdit};

use super::candidates::{candidates, spellings, Cause};
use super::detect::{Proposal, ProposalKind};
use super::ime::{ime_convert, to_keys};
use super::score::{accepts, choose, full_texts, overlaps};
use super::{Blocked, ScoredProposal};
use crate::romaji::keyboard::adjacent_keys;

pub(super) fn kept(start: usize, end: usize, before: &str, after: &str) -> KeptEdit {
    KeptEdit {
        start,
        end,
        before: before.to_string(),
        after: after.to_string(),
    }
}

pub(super) fn proposal(kind: ProposalKind, start: usize, end: usize, orig: &str, cand: &str, cause: Cause) -> Proposal {
    Proposal {
        kind,
        start,
        end,
        orig: orig.to_string(),
        cand: cand.to_string(),
        cause,
    }
}

pub(super) fn as_edits(kept: &[KeptEdit]) -> Vec<Edit> {
    kept.iter()
        .map(|e| Edit::new(e.start, e.end, e.after.clone()))
        .collect()
}

fn scored(proposal: Proposal, cand: f64, base: f64, current: f64) -> ScoredProposal {
    ScoredProposal {
        proposal,
        lp_cand: Some(cand),
        lp_base: Some(base),
        lp_cur: Some(current),
        blocked: None,
    }
}

#[test]
fn a_katakana_typo_reverses_to_the_intended_word() {
    // プリンチ（purinti）は、o を隣の i と打ち間違えた プリント
    let found = candidates("ぷりんち");
    assert!(
        found.contains(&("ぷりんと".to_string(), Cause::AdjacentKey)),
        "{found:?}"
    );
}

#[test]
fn a_particle_typo_reverses_to_the_intended_particle() {
    // メールそ（so）は、w を隣の s と打ち間違えた メールを（wo）
    let found = candidates("そ");
    assert!(found.contains(&("を".to_string(), Cause::AdjacentKey)), "{found:?}");
}

#[test]
fn spellings_match_the_prototype_as_a_set() {
    // Python の試作の spellings('しんじゅく')。順は Python では起動ごとに変わるので、集合で比べる
    let expected = [
        "sinjuku",
        "sinnjuku",
        "sinnzyuku",
        "sinnjyuku",
        "shinnjuku",
        "shinnzyuku",
        "shinnjyuku",
    ];
    let got = spellings("しんじゅく");
    assert_eq!(got[0], "sinjuku", "to_keys の打ち方が先頭");
    assert_eq!(
        got.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        expected.into_iter().collect::<BTreeSet<_>>()
    );
}

#[test]
fn ime_table_matches_the_prototype() {
    assert_eq!(to_keys("きっぷ").as_deref(), Some("kippu"));
    assert_eq!(to_keys("こんにちは").as_deref(), Some("konnnitiha"));
    assert_eq!(ime_convert("kitte"), "きって");
    assert_eq!(ime_convert("shinbun"), "しんぶん");
    assert_eq!(ime_convert("xtsu"), "っ");
}

#[test]
fn neighbour_keys_match_the_prototype() {
    // Python の試作の NEIGHBOR_KEYS（deletion_data）を、キー:隣のキー（文字の順）で並べたもの
    let expected = "a:qswz b:ghnv c:dfvx d:cefrsx e:drsw f:cdgrtv g:bfhtvy h:bgjnuy i:jkou j:hikmnu k:ijlmo l:kop \
                    m:jkn n:bhjm o:iklp p:lo q:aw r:deft s:adewxz t:fgry u:hijy v:bcfg w:aeqs x:cdsz y:ghtu z:asx";
    let expected: Vec<(char, &str)> = expected
        .split_whitespace()
        .filter_map(|pair| Some((pair.chars().next()?, pair.split(':').nth(1)?)))
        .collect();
    assert_eq!(adjacent_keys().len(), expected.len());
    for (key, near) in expected {
        let mut got: Vec<char> = adjacent_keys()[&key].chars().collect();
        got.sort_unstable();
        assert_eq!(got.into_iter().collect::<String>(), near, "{key}");
    }
}

#[test]
fn a_voiced_particle_a_katakana_deletion_and_a_blocked_proposal_are_never_applied() {
    let voiced = proposal(ProposalKind::Particle, 2, 3, "ど", "と", Cause::VoicingSmallKana);
    assert!(!accepts(&scored(voiced, -10.0, -50.0, -50.0)));
    // ディナーー → ディナー は1字消しただけ
    let deletion = proposal(
        ProposalKind::KatakanaWord,
        0,
        5,
        "ディナーー",
        "ディナー",
        Cause::ExtraKey,
    );
    assert!(!accepts(&scored(deletion, -10.0, -50.0, -50.0)));
    // 同じ点数でも、消すだけでない片仮名の直しは当てる。守る範囲で外したものは当てない
    let replace = proposal(
        ProposalKind::KatakanaWord,
        0,
        4,
        "プリンチ",
        "プリント",
        Cause::AdjacentKey,
    );
    assert!(accepts(&scored(replace.clone(), -10.0, -50.0, -50.0)));
    let mut blocked = scored(replace, -10.0, -50.0, -50.0);
    blocked.blocked = Some(Blocked::Protected);
    assert!(!accepts(&blocked));
}

#[test]
fn the_thresholds_are_inclusive() {
    let katakana = proposal(
        ProposalKind::KatakanaWord,
        0,
        4,
        "プリンチ",
        "プリント",
        Cause::AdjacentKey,
    );
    assert!(accepts(&scored(katakana.clone(), -10.0, -25.0, -7.0)));
    assert!(!accepts(&scored(katakana.clone(), -10.0, -24.9, -7.0)));
    assert!(!accepts(&scored(katakana, -10.0, -25.0, -6.9)));
    let particle = proposal(ProposalKind::Particle, 3, 4, "そ", "を", Cause::AdjacentKey);
    assert!(accepts(&scored(particle.clone(), -10.0, -18.0, -7.0)));
    assert!(!accepts(&scored(particle, -10.0, -17.9, -7.0)));
}

#[test]
fn a_tie_takes_the_first_proposal_and_low_gains_are_not_chosen() {
    let make = |cand: &str| proposal(ProposalKind::Particle, 3, 4, "そ", cand, Cause::AdjacentKey);
    let all = [
        scored(make("は"), -16.0, -23.0, -23.0), // 上げ幅 7 は足りない
        scored(make("を"), -10.0, -23.0, -23.0),
        scored(make("が"), -10.0, -23.0, -23.0),
    ];
    assert_eq!(choose(&all), Some(1));
    assert_eq!(choose(&all[..1]), None);
}

/// Python の試作の作り方: 重ならない変更を、直す所の後ろなら長さの差だけずらし、直した文に当てる。
fn python_cand_full(base: &str, kept: &[KeptEdit], p: &Proposal) -> String {
    let chars: Vec<char> = base.chars().collect();
    let cand: Vec<char> = p.cand.chars().collect();
    let fixed: String = chars[..p.start].iter().chain(&cand).chain(&chars[p.end..]).collect();
    let delta = cand.len() as isize - (p.end - p.start) as isize;
    let shift = |position: usize, edit: &KeptEdit| {
        if edit.start >= p.end {
            (position as isize + delta) as usize
        } else {
            position
        }
    };
    let shifted: Vec<Edit> = kept
        .iter()
        .filter(|e| !overlaps(e, p.start, p.end))
        .map(|e| Edit::new(shift(e.start, e), shift(e.end, e), e.after.clone()))
        .collect();
    apply_edits(&fixed, &shifted).expect("当てる")
}

#[test]
fn edits_next_to_the_fix_give_the_same_text_as_the_prototypes_shifted_edits() {
    // 「あのメールそ送ったよね」: 直す所は 5..6（そ→を）
    let base = "あのメールそ送ったよね";
    let p = proposal(ProposalKind::Particle, 5, 6, "そ", "を", Cause::AdjacentKey);
    let cases = [
        vec![kept(0, 2, "あの", "その")],                      // 前の離れた変更
        vec![kept(3, 5, "ール", "ル")],                        // 直す所の直前で終わる（重ならない）
        vec![kept(6, 8, "送っ", "おく")],                      // 直す所の直後から始まる（重ならない）
        vec![kept(5, 5, "", "x")],                             // 始まりへの挿入（重なる）
        vec![kept(6, 6, "", "x")],                             // 終わりへの挿入（重なる）
        vec![kept(4, 7, "ルそ送", "ル送")],                    // 重なる
        vec![kept(0, 1, "あ", ""), kept(9, 11, "よね", "ね")], // 前後に1つずつ
    ];
    for edits in cases {
        let (cand_full, base_full) = full_texts(base, &edits, &p).expect("当てる");
        assert_eq!(cand_full, python_cand_full(base, &edits, &p), "{edits:?}");
        let outside: Vec<KeptEdit> = edits.iter().filter(|e| !overlaps(e, 5, 6)).cloned().collect();
        assert_eq!(base_full, apply_edits(base, &as_edits(&outside)).expect("当てる"));
    }
    assert!(overlaps(&kept(5, 5, "", "x"), 5, 6) && overlaps(&kept(6, 6, "", "x"), 5, 6));
    assert!(!overlaps(&kept(3, 5, "ール", "ル"), 5, 6) && !overlaps(&kept(6, 8, "送っ", "おく"), 5, 6));
}
