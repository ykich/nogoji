//! アプリから使う入口。モデル（段階1 だけなら zenz だけ）と Sudachi の辞書を1回だけ読み込み、アプリの寿命のあいだ持つ。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use nogoji_core::SudachiReading;
use serde::Serialize;

use crate::error::{LoadError, ProofreadError};
use crate::files::{check_dictionary, check_gguf, FileKind};
use crate::kana_style::KanaStyleSettings;
use crate::llama::sarashina::{JudgeStatus, QModel};
use crate::llama::zenz::ZenzModel;
use crate::llama::{QModelOptions, ZenzOptions};
use crate::pipeline::{Finished, Pipeline, ProofreadResult};
use crate::romaji::{RomajiOutput, RomajiSettings, ROMAJI_THRESHOLD};
use crate::romaji_full::table::bundled_table;
use crate::romaji_full::{JudgedOutput, LineScore, RomajiFullError, RomajiFullOutput, UserWordTables, UserWords};
use crate::split_kanji::{IndexFailure, KanjiReadingIndex, KanjiReadingIndexBuilder, SplitKanjiIndexStatus};
use crate::stage1::{Stage1Output, Stage1Settings};
use crate::stage2::Stage2Output;

/// 読み込んだ直後に1回通す文（1回目は遅いので。Python の `run.WARMUP_TEXT` と同じ）
pub const WARMUP_TEXT: &str = "今日は良い天気です。";
/// romaji 段階の温めに通す文（Python の romaji_fix_cli の WARMUP_TEXTS の1つ目と同じ）
pub const ROMAJI_WARMUP_TEXT: &str = "さmくて";

/// 読み込むファイルと、モデルの動かし方。パスはアプリの config.toml から渡す想定。
#[derive(Debug, Clone, PartialEq)]
pub struct ProofreaderConfig {
    /// zenz-v3.2-small の GGUF
    pub zenz_model: PathBuf,
    /// 方式Q（Sarashina2.2-1B を微調整したもの）の GGUF。`None` なら段階1 だけで動く（Q を読み込まない）
    pub q_model: Option<PathBuf>,
    /// SudachiDict の `system.dic`
    pub sudachi_dict: PathBuf,
    pub zenz: ZenzOptions,
    pub q: QModelOptions,
    /// 段階1 の判定の設定（閾値）。既定は本番の設定（3）
    pub stage1: Stage1Settings,
    /// romaji 段階（ローマ字の打ち間違いを直す）を通すか。既定は通す
    pub romaji: RomajiSettings,
    /// 最後にひらがなで書くのがふつうの語をひらがなにするか。既定はする
    pub kana_style: KanaStyleSettings,
}

impl ProofreaderConfig {
    /// 動かし方は既定値（Python の試作と同じ）。
    pub fn new(zenz_model: impl Into<PathBuf>, q_model: impl Into<PathBuf>, sudachi_dict: impl Into<PathBuf>) -> Self {
        Self {
            zenz_model: zenz_model.into(),
            q_model: Some(q_model.into()),
            sudachi_dict: sudachi_dict.into(),
            zenz: ZenzOptions::default(),
            q: QModelOptions::default(),
            stage1: Stage1Settings::default(),
            romaji: RomajiSettings::default(),
            kana_style: KanaStyleSettings::default(),
        }
    }

    /// 段階1 だけで動かす設定（方式Q のファイルは読まないので、なくてもよい）。
    pub fn stage1_only(zenz_model: impl Into<PathBuf>, sudachi_dict: impl Into<PathBuf>) -> Self {
        Self {
            zenz_model: zenz_model.into(),
            q_model: None,
            sudachi_dict: sudachi_dict.into(),
            zenz: ZenzOptions::default(),
            q: QModelOptions::default(),
            stage1: Stage1Settings::default(),
            romaji: RomajiSettings::default(),
            kana_style: KanaStyleSettings::default(),
        }
    }
}

/// 読み込みにかかった時間（ミリ秒）。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct LoadTimings {
    pub dictionary_ms: f64,
    pub zenz_ms: f64,
    pub q_ms: f64,
    /// 読み込み直後の1回目（`WARMUP_TEXT`）にかかった時間
    pub warmup_ms: f64,
    /// 1字ずつに割れた漢字を直す処理の読みの索引を、辞書の語から作った時間（採点できないときは作らないので 0）
    pub split_kanji_index_ms: f64,
}

/// 校閲の本体。
///
/// # スレッド
/// `Proofreader` は `Send` だが `Sync` ではない（llama.cpp のコンテキストが同時に2つの処理を受け付けないため）。
/// アプリでは、専用のスレッドに持たせて依頼を channel で渡すか、`Mutex<Proofreader>` に入れて使う。
/// 取り消しは `Arc<AtomicBool>` を共有し、別のスレッドから `store(true)` する（語・行・トークンごとに確かめる）。
pub struct Proofreader {
    /// 段階2 は、段階1 だけの設定なら `None`
    pipeline: Pipeline<ZenzModel, Arc<SudachiReading>, QModel>,
    load_timings: LoadTimings,
    /// 採点（判定役と、段階2 の変更を採点で戻す処理が使う）の、読み込んだときの状態（段階2 がなければ `NotLoaded`）
    judge: JudgeStatus,
    /// 1字ずつに割れた漢字を直す処理の読みの索引を、読み込んだときに作れたか
    split_index: SplitKanjiIndexStatus,
}

/// 1字ずつに割れた漢字を直す処理の読みの索引を、辞書のすべての語から作る（release で約 0.8 秒）。
/// 作れなかったときは理由の種類だけを返す（辞書のエラーの文は、辞書の中身を含みうるので持たない）。
fn build_split_kanji_index(reading: &SudachiReading) -> Result<KanjiReadingIndex, IndexFailure> {
    let mut builder = KanjiReadingIndexBuilder::new();
    reading
        .for_each_entry(|surface, form| builder.add(surface, form))
        .map_err(|_| IndexFailure::EntriesUnreadable)?;
    Ok(builder.build()?)
}

/// 採点できるときだけ索引を作る（その処理は採点を使うので）。作れなくても読み込みは失敗させず、処理を通さない
/// （状態は `Failed` と理由の種類。理由の文は辞書の中身を含みうるので残さない）。返すのは (索引, 状態, かかった時間)。
fn split_index_for(
    judge: JudgeStatus,
    reading: &SudachiReading,
) -> (Option<KanjiReadingIndex>, SplitKanjiIndexStatus, f64) {
    let started = Instant::now();
    let (index, status) = match judge {
        JudgeStatus::NotLoaded | JudgeStatus::Disabled(_) => (None, SplitKanjiIndexStatus::NotBuilt),
        JudgeStatus::Ready => match build_split_kanji_index(reading) {
            Ok(index) => {
                let status = SplitKanjiIndexStatus::Built {
                    words: index.word_count(),
                    chars: index.char_count(),
                };
                (Some(index), status)
            }
            Err(failure) => (None, SplitKanjiIndexStatus::Failed(failure)),
        },
    };
    (index, status, elapsed_ms(started))
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

impl Proofreader {
    /// 辞書とモデルを読み込み、1回通して温める。
    pub fn load(config: &ProofreaderConfig) -> Result<Self, LoadError> {
        check_dictionary(&config.sudachi_dict)?;
        let started = Instant::now();
        let reading = Arc::new(SudachiReading::open(&config.sudachi_dict)?);
        let dictionary_ms = elapsed_ms(started);
        let mut proofreader = Self::load_with_reading(config, reading)?;
        proofreader.load_timings.dictionary_ms = dictionary_ms;
        Ok(proofreader)
    }

    /// 開いてある辞書を共有して読み込む（アプリがほかの用途にも辞書を使うとき。辞書は約 200MB）。
    pub fn load_with_reading(config: &ProofreaderConfig, reading: Arc<SudachiReading>) -> Result<Self, LoadError> {
        validate(config)?;
        let started = Instant::now();
        let zenz = ZenzModel::load(&config.zenz_model, &config.zenz)
            .map_err(|source| LoadError::Model { what: "zenz", source })?;
        let zenz_ms = elapsed_ms(started);
        let started = Instant::now();
        // 採点のコンテキストは、段階2 のモデルを読み込むときはいつも作る。段階2 の変更を採点で戻す処理（`score_gate`）が
        // 段階2 を通すたびに使い、全文ローマ字の段階の判定役も使う（判定役を通すのは romaji 段階がオンのときだけ）
        let q = match &config.q_model {
            Some(path) => Some(
                QModel::load(path, &config.q, true).map_err(|source| LoadError::Model {
                    what: "方式Q", source
                })?,
            ),
            None => None,
        };
        let judge = q.as_ref().map_or(JudgeStatus::NotLoaded, QModel::judge_status);
        let q_ms = elapsed_ms(started);
        let (split_index, split_status, split_kanji_index_ms) = split_index_for(judge, &reading);
        let mut pipeline = Pipeline::new(zenz, reading, q, config.stage1);
        pipeline.set_romaji_settings(config.romaji);
        pipeline.set_kana_style_settings(config.kana_style);
        if let Some(index) = split_index {
            pipeline.set_split_kanji_index(index);
        }
        let mut proofreader = Self {
            pipeline,
            load_timings: LoadTimings {
                zenz_ms,
                q_ms,
                split_kanji_index_ms,
                ..LoadTimings::default()
            },
            judge,
            split_index: split_status,
        };
        let started = Instant::now();
        proofreader.warm_up()?;
        proofreader.load_timings.warmup_ms = elapsed_ms(started);
        Ok(proofreader)
    }

    fn warm_up(&mut self) -> Result<(), LoadError> {
        let never = AtomicBool::new(false);
        let to_load_error = |error: ProofreadError| LoadError::WarmUp(Box::new(error));
        self.stage1(WARMUP_TEXT, &never).map_err(to_load_error)?;
        if self.romaji_settings().enabled {
            self.romaji(ROMAJI_WARMUP_TEXT, ROMAJI_THRESHOLD, &never)
                .map_err(to_load_error)?;
        }
        if self.has_stage2() {
            // 判定役の採点は `QModel::load` の中で温める（失敗したら判定役を切るだけで、読み込みは失敗しない）
            self.stage2(WARMUP_TEXT, &never).map_err(to_load_error)?;
        }
        Ok(())
    }

    pub fn load_timings(&self) -> LoadTimings {
        self.load_timings
    }

    /// 採点の、読み込んだときの状態（名前は判定役のものだが、段階2 の変更を採点で戻す処理も同じ採点を使う）。
    /// `Disabled` なら判定役も採点で戻す処理も通さない（段階2 は動く）。
    pub fn romaji_judge(&self) -> JudgeStatus {
        self.judge
    }

    /// 1字ずつに割れた漢字を直す処理の読みの索引を、読み込んだときに作れたか（`Built` でなければ、その処理は通さない）。
    pub fn split_kanji_index(&self) -> SplitKanjiIndexStatus {
        self.split_index
    }

    /// 段階2（方式Q）を読み込んであるか。
    pub fn has_stage2(&self) -> bool {
        self.pipeline.has_stage2()
    }

    /// 今の段階1 の設定（閾値）。
    pub fn stage1_settings(&self) -> Stage1Settings {
        self.pipeline.stage1_settings()
    }

    /// 段階1 の設定（閾値）を、読み込み直さずに変える。次の `proofread` から効く。
    /// 不正な閾値は `Stage1Settings::new` の時点で `SettingsError` になるので、ここは失敗しない。
    pub fn set_stage1_settings(&mut self, settings: Stage1Settings) {
        self.pipeline.set_stage1_settings(settings);
    }

    /// 段階1 → 段階2（行ごと）→ 絞り込み → 採点で戻す処理 → ひらがなにする処理（設定でオンのとき）。段階1 だけの設定なら、段階1 の出力をそのまま返す
    /// （`stage2` と `outcome` は `None`、絞り込みは通さない）。
    pub fn proofread(&mut self, text: &str, cancel: &AtomicBool) -> Result<ProofreadResult, ProofreadError> {
        self.pipeline.proofread(text, cancel)
    }

    pub fn romaji_settings(&self) -> RomajiSettings {
        self.pipeline.romaji_settings()
    }

    /// romaji 段階を通すかを、読み込み直さずに変える。次の `proofread` から効く。
    pub fn set_romaji_settings(&mut self, romaji: RomajiSettings) {
        self.pipeline.set_romaji_settings(romaji);
    }

    pub fn kana_style_settings(&self) -> KanaStyleSettings {
        self.pipeline.kana_style_settings()
    }

    /// 最後にひらがなにする処理を通すかを、読み込み直さずに変える。次の `proofread` から効く。
    pub fn set_kana_style_settings(&mut self, kana_style: KanaStyleSettings) {
        self.pipeline.set_kana_style_settings(kana_style);
    }

    /// 全文ローマ字の段階の利用者の語を、読み込み直さずに入れ替える（同梱の表から表を作る）。次の `proofread` から効く。
    pub fn set_user_words(&mut self, words: &UserWords) {
        self.pipeline
            .set_user_words(UserWordTables::new(words, bundled_table()));
    }

    /// 今の利用者の語の数。
    pub fn user_word_count(&self) -> usize {
        self.pipeline.user_words().len()
    }

    /// romaji 段階だけ（段階1 を通さない。突き合わせ・調査用）。
    pub fn romaji(&mut self, text: &str, threshold: f64, cancel: &AtomicBool) -> Result<RomajiOutput, ProofreadError> {
        self.pipeline.romaji(text, threshold, cancel)
    }

    /// 全文ローマ字の段階だけ（段階1 も romaji 段階も通さない。Python の試作との突き合わせ・調査用）。
    pub fn romaji_full(
        &mut self,
        text: &str,
        threshold: f64,
        cancel: &AtomicBool,
    ) -> Result<RomajiFullOutput, RomajiFullError> {
        self.pipeline.romaji_full(text, threshold, cancel)
    }

    /// `romaji_full` の、利用者の語を呼び出しごとに渡すもの（Python の `fixer_for_row`。`None` なら語なし）。
    pub fn romaji_full_with(
        &mut self,
        text: &str,
        threshold: f64,
        cancel: &AtomicBool,
        user: Option<&UserWordTables>,
    ) -> Result<RomajiFullOutput, RomajiFullError> {
        self.pipeline.romaji_full_with(text, threshold, cancel, user)
    }

    /// 全文ローマ字の段階の出力に、判定役を通す（Python の `romaji_full_eval.judge_row`。突き合わせ・調査用）。
    /// 採点できない（段階1 だけの設定・採点のコンテキストを作れずに判定役を切って読み込んだ）なら `Ok(None)`。
    pub fn judge_romaji_full(
        &mut self,
        source: &str,
        fixed: &RomajiFullOutput,
        cancel: &AtomicBool,
    ) -> Result<Option<JudgedOutput>, RomajiFullError> {
        self.pipeline.judge_romaji_full(source, fixed, cancel)
    }

    /// 判定役の採点だけ（1行の対数確率。Python の `SarashinaScorer.score` との突き合わせ用）。
    /// 採点できない（`judge_romaji_full` と同じ）なら `None`。
    pub fn score_line(&mut self, line: &str) -> Option<Result<LineScore, crate::error::ModelError>> {
        self.pipeline.score_line(line)
    }

    /// 段階2 の生の出力を、アプリと同じく絞り込み、採点で戻す（`Pipeline::finish_stage2`。`pipeline::finish_scored` に意図どおりの直しを足した経路。
    /// romaji の窓はない。`run_dataset` の filtered の行用）。採点できないときは採点で戻さず、意図どおりの直しも通さない。
    pub fn finish_stage2(
        &mut self,
        base: &str,
        stage2_text: &str,
        cancel: &AtomicBool,
    ) -> Result<Finished, ProofreadError> {
        self.pipeline.finish_stage2(base, stage2_text, cancel)
    }

    /// 意図どおりの直しだけ（Python の試作との突き合わせ用）。採点できないときは `Ok(None)`。
    pub fn intent_fix(
        &mut self,
        base: &str,
        outcome: nogoji_core::Stage2Outcome,
        protected: &[nogoji_core::Span],
        cancel: &AtomicBool,
    ) -> Result<Option<(nogoji_core::Stage2Outcome, crate::intent_fix::IntentFixOutput)>, ProofreadError> {
        self.pipeline.intent_fix(base, outcome, protected, cancel)
    }

    /// 段階1 だけ（突き合わせ・調査用）。
    pub fn stage1(&mut self, text: &str, cancel: &AtomicBool) -> Result<Stage1Output, ProofreadError> {
        self.pipeline.stage1(text, cancel)
    }

    /// 段階2 だけ（行ごと。突き合わせ・調査用）。`text` は段階1 の出力を渡す。
    /// 段階1 だけの設定なら `ProofreadError::Stage2Disabled`。
    pub fn stage2(&mut self, text: &str, cancel: &AtomicBool) -> Result<Stage2Output, ProofreadError> {
        self.pipeline.stage2(text, cancel)
    }
}

fn validate(config: &ProofreaderConfig) -> Result<(), LoadError> {
    check_gguf(FileKind::ZenzModel, &config.zenz_model)?;
    // 段階1 だけの設定では、方式Q のファイルも設定も確かめない（使わないため）
    let Some(path) = &config.q_model else {
        return Ok(());
    };
    check_gguf(FileKind::QModel, path)?;
    let q = &config.q;
    if q.context_size == 0 || q.batch_size == 0 || q.ubatch_size == 0 || q.ubatch_size > q.batch_size {
        return Err(LoadError::InvalidConfig(format!(
            "方式Q のコンテキスト・バッチの大きさが不正: context_size={} batch_size={} ubatch_size={}",
            q.context_size, q.batch_size, q.ubatch_size
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 先頭が GGUF の小さな偽のファイル（読み込みの前の確認だけを通すため。モデルとしては読めない）
    const FAKE_GGUF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake.gguf");

    fn assert_send<T: Send>() {}

    #[test]
    fn a_model_path_that_is_not_gguf_is_rejected_before_loading() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let config = ProofreaderConfig::new(manifest, FAKE_GGUF, manifest);
        assert!(matches!(
            validate(&config),
            Err(LoadError::InvalidModelFile {
                kind: FileKind::ZenzModel,
                ..
            })
        ));
        let config = ProofreaderConfig::new(FAKE_GGUF, manifest, manifest);
        assert!(matches!(
            validate(&config),
            Err(LoadError::InvalidModelFile {
                kind: FileKind::QModel,
                ..
            })
        ));
    }

    #[test]
    fn a_dictionary_path_that_is_a_directory_is_rejected_before_opening() {
        let config = ProofreaderConfig::new(FAKE_GGUF, FAKE_GGUF, env!("CARGO_MANIFEST_DIR"));
        assert!(matches!(
            Proofreader::load(&config),
            Err(LoadError::InvalidModelFile {
                kind: FileKind::SudachiDictionary,
                ..
            })
        ));
    }

    #[test]
    fn proofreader_can_move_to_a_background_thread() {
        assert_send::<Proofreader>();
        assert_send::<std::sync::Mutex<Proofreader>>();
    }

    #[test]
    fn load_reports_missing_files_without_touching_llama() {
        let config = ProofreaderConfig::new(
            "/nonexistent/zenz.gguf",
            "/nonexistent/q.gguf",
            "/nonexistent/system.dic",
        );
        assert!(matches!(
            Proofreader::load(&config),
            Err(LoadError::MissingFile {
                what: "Sudachi の辞書",
                ..
            })
        ));
    }

    #[test]
    fn stage1_only_config_does_not_need_the_q_model_file() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let gguf = FAKE_GGUF;
        let mut config = ProofreaderConfig::stage1_only(gguf, manifest);
        assert_eq!(config.q_model, None);
        assert!(validate(&config).is_ok());
        // 使わない方式Q の設定が不正でも、段階1 だけなら読み込める
        config.q.context_size = 0;
        assert!(validate(&config).is_ok());
        let mut with_q = ProofreaderConfig::new(gguf, "/nonexistent/q.gguf", manifest);
        assert!(matches!(validate(&with_q), Err(LoadError::MissingFile { .. })));
        with_q.q_model = None;
        assert!(validate(&with_q).is_ok());
    }

    #[test]
    fn the_config_uses_the_production_threshold_unless_set() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let mut config = ProofreaderConfig::stage1_only(FAKE_GGUF, manifest);
        assert_eq!(config.stage1.threshold(), 3.0);
        config.stage1 = Stage1Settings::new(0.5).expect("0.5 は正しい閾値");
        assert!(validate(&config).is_ok());
    }

    #[test]
    fn invalid_batch_sizes_are_rejected_before_loading() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let mut config = ProofreaderConfig::new(FAKE_GGUF, FAKE_GGUF, manifest);
        config.q.ubatch_size = config.q.batch_size + 1;
        assert!(matches!(validate(&config), Err(LoadError::InvalidConfig(_))));
    }
}
