//! Python の記録との突き合わせ（モデルの実際の出力。非公開の評価用データの文を含むので、記録はコミットしない）。
//!
//! 記録は `eval/` で `uv run --group zenz python -m nogoji_eval.export_golden` を動かすと `data/golden/` にできる。
//! 動かし方: `cargo test -p nogoji-core --test golden_private -- --ignored --nocapture`
//! 記録の場所を変えるときは、環境変数 `NOGOJI_GOLDEN_DIR` で渡す。

mod common;

use std::path::{Path, PathBuf};

const GOLDEN_DIR_ENV: &str = "NOGOJI_GOLDEN_DIR";
const DEFAULT_GOLDEN_DIR: &str = "../../data/golden";

fn private_dir() -> PathBuf {
    match std::env::var_os(GOLDEN_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_GOLDEN_DIR),
    }
}

#[test]
#[ignore = "data/golden/ の記録が要る（コミットしていない）"]
fn real_model_outputs_match_python() {
    let dir = private_dir();
    common::check_protected(&dir);
    common::check_split(&dir);
    common::check_changes(&dir);
    common::check_stage2(&dir);
}
