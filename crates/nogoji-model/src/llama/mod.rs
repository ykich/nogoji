//! llama.cpp（llama-cpp-2、Metal）でモデルを動かす部分。
//!
//! - [`backend`] … プロセスに1つだけの llama.cpp の初期化（2回目の `LlamaBackend::init` はエラーになるため）
//! - [`session::ModelSession`] … モデルとコンテキストを1つにまとめて、アプリの寿命のあいだ持つ型
//! - [`zenz::ZenzModel`] … 段階1 の zenz（Python の `zenz_model.ZenzModel` と同じ計算）
//! - [`sarashina::QModel`] … 段階2 の方式Q（Python が使った llama-server と同じ入力と貪欲法）

mod backend;
pub(crate) mod sarashina;
mod session;
pub(crate) mod zenz;

use std::num::NonZeroU32;
use std::thread::available_parallelism;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::token::LlamaToken;

use crate::error::ModelError;

pub(crate) use backend::backend;
pub use backend::gpu_found;
pub(crate) use session::ModelSession;

/// すべての層を GPU（Metal）に載せる
const ALL_GPU_LAYERS: u32 = 999;
/// 1つの系列だけを使う（KV キャッシュの系列番号）
const SEQ_ID: i32 = 0;
/// スレッド数が分からないときの値
const FALLBACK_THREADS: i32 = 4;

/// flash attention の使い方。
///
/// 対数確率がわずかに変わる（Metal で 1e-2 程度）ので、試作と同じ設定にそろえる。
/// - zenz の試作（llama-cpp-python）は「無効」
/// - 方式Q の試作（llama-server、`-fa` の指定なし）は「自動」（Metal では有効になる）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashAttention {
    Disabled,
    Auto,
    Enabled,
}

impl FlashAttention {
    fn policy(self) -> llama_cpp_sys_2::llama_flash_attn_type {
        match self {
            FlashAttention::Disabled => llama_cpp_sys_2::LLAMA_FLASH_ATTN_TYPE_DISABLED,
            FlashAttention::Auto => llama_cpp_sys_2::LLAMA_FLASH_ATTN_TYPE_AUTO,
            FlashAttention::Enabled => llama_cpp_sys_2::LLAMA_FLASH_ATTN_TYPE_ENABLED,
        }
    }
}

/// 論理コア数。llama-cpp-python の既定（n_threads = コア数 / 2、n_threads_batch = コア数）を求めるのに使う。
fn logical_cores() -> i32 {
    available_parallelism()
        .ok()
        .and_then(|count| i32::try_from(count.get()).ok())
        .unwrap_or(FALLBACK_THREADS)
}

/// 段階1（zenz）の設定。既定値は Python の試作（llama-cpp-python）と同じ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZenzOptions {
    /// GPU（Metal）を使うか。使わないと 2〜4 倍遅く、対数確率も少し変わる
    pub gpu: bool,
    pub flash_attention: FlashAttention,
    pub threads: i32,
    pub threads_batch: i32,
}

impl Default for ZenzOptions {
    fn default() -> Self {
        let cores = logical_cores();
        Self {
            gpu: true,
            flash_attention: FlashAttention::Disabled,
            threads: (cores / 2).max(1),
            threads_batch: cores,
        }
    }
}

/// 段階2（方式Q）の設定。既定値は Python の試作（llama-server）と同じ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QModelOptions {
    pub gpu: bool,
    pub flash_attention: FlashAttention,
    /// コンテキストの長さ（トークン）。1行のプロンプトと出力の上限の合計がこれを超える行は、直さずに残す。
    /// KV キャッシュは長さに比例して確保する（8192 で約 670MB、4096 で約 340MB、2048 で約 170MB）
    pub context_size: u32,
    /// 一度に評価するトークン数の上限（llama-server の既定値）
    pub batch_size: u32,
    pub ubatch_size: u32,
    pub threads: i32,
    pub threads_batch: i32,
}

/// 方式Q のコンテキストの長さの既定値。試作（llama-server、q_infer.py の CONTEXT_SIZE）は 8192。
/// dev の最も長い行はプロンプトと出力の上限を合わせても 4096 に収まり、出力は 8192 と同じだった。
pub const Q_DEFAULT_CONTEXT_SIZE: u32 = 4096;
const SERVER_BATCH_SIZE: u32 = 2048;
const SERVER_UBATCH_SIZE: u32 = 512;

impl Default for QModelOptions {
    fn default() -> Self {
        let cores = logical_cores();
        Self {
            gpu: true,
            flash_attention: FlashAttention::Auto,
            context_size: Q_DEFAULT_CONTEXT_SIZE,
            batch_size: SERVER_BATCH_SIZE,
            ubatch_size: SERVER_UBATCH_SIZE,
            threads: (cores / 2).max(1),
            threads_batch: cores,
        }
    }
}

fn gpu_layers(gpu: bool) -> u32 {
    if gpu {
        ALL_GPU_LAYERS
    } else {
        0
    }
}

/// モデルに使わせる装置の一覧。`None` は指定しない（llama.cpp が GPU を選ぶ。今までどおり）。
/// GPU を使わないときは空の一覧にする。llama.cpp は一覧が空だとモデルに装置を持たせず、
/// コンテキストを作るときにも GPU の装置を初期化しない（層を 0 にするだけでは初期化する）。
fn devices_for(gpu: bool) -> Option<&'static [usize]> {
    if gpu {
        None
    } else {
        Some(&[])
    }
}

/// 装置の一覧を `devices_for(gpu)` のとおりに `apply` で渡す。`None` なら `apply` を呼ばない。
/// 型を広くとるのは試験のため（`LlamaModelParams` からは、渡した一覧を読み返せない）。
fn with_device_list<P, E>(params: P, gpu: bool, apply: impl FnOnce(P, &[usize]) -> Result<P, E>) -> Result<P, E> {
    match devices_for(gpu) {
        None => Ok(params),
        Some(devices) => apply(params, devices),
    }
}

/// 両方のモデルの読み込みの設定。GPU を使うときは、今までと同じ設定（層の数だけ）になる。
fn model_params(gpu: bool) -> Result<LlamaModelParams, ModelError> {
    let params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers(gpu));
    with_device_list(params, gpu, LlamaModelParams::with_devices).map_err(|e| ModelError::llama("設定", e))
}

struct ContextShape {
    context_size: u32,
    /// 同時に持つ系列の数。2 以上なら KV キャッシュを系列で共有する（unified）
    sequences: u32,
    batch_size: u32,
    ubatch_size: u32,
    threads: i32,
    threads_batch: i32,
    flash_attention: FlashAttention,
    /// GPU を使うか。使わないときは、計算を GPU へ回すこと（op_offload）も止める
    gpu: bool,
}

fn context_params(shape: &ContextShape) -> LlamaContextParams {
    let params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(shape.context_size))
        .with_n_batch(shape.batch_size)
        .with_n_ubatch(shape.ubatch_size)
        .with_n_threads(shape.threads)
        .with_n_threads_batch(shape.threads_batch)
        .with_flash_attention_policy(shape.flash_attention.policy())
        .with_n_seq_max(shape.sequences)
        .with_kv_unified(shape.sequences > 1);
    if shape.gpu {
        // 今までと同じ（llama.cpp の既定のまま）
        params
    } else {
        params.with_op_offload(false)
    }
}

/// いちばん値の大きい位置（同点は前のほう。llama.cpp の温度 0 の選び方と同じ）。
fn argmax(logits: &[f32]) -> Option<LlamaToken> {
    let mut best: Option<(usize, f32)> = None;
    for (index, &value) in logits.iter().enumerate() {
        if best.map_or(true, |(_, best_value)| value > best_value) {
            best = Some((index, value));
        }
    }
    best.and_then(|(index, _)| i32::try_from(index).ok()).map(LlamaToken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argmax_takes_the_first_of_equal_maxima() {
        assert_eq!(argmax(&[0.0, 2.0, 2.0, 1.0]), Some(LlamaToken(1)));
        assert_eq!(argmax(&[]), None);
    }

    #[test]
    fn without_the_gpu_no_layer_is_offloaded() {
        assert_eq!(gpu_layers(false), 0);
        assert_eq!(gpu_layers(true), ALL_GPU_LAYERS);
    }

    /// GPU を使わないときだけ、装置の一覧を空にする（llama.cpp は GPU の装置を初期化しない）。
    /// 使うときは指定しない（llama.cpp の既定の選び方のまま）。
    #[test]
    fn without_the_gpu_the_device_list_is_empty() {
        assert_eq!(devices_for(false), Some(&[][..]));
        assert_eq!(devices_for(true), None);
    }

    /// `model_params` は一覧を必ずここで渡す。GPU を使わないときだけ空の一覧で1回呼び、使うときは呼ばない。
    #[test]
    fn the_device_list_is_applied_only_without_the_gpu() {
        for gpu in [false, true] {
            let mut calls: Vec<Vec<usize>> = Vec::new();
            let result: Result<u8, ()> = with_device_list(7, gpu, |params, devices| {
                calls.push(devices.to_vec());
                Ok(params + 1)
            });
            if gpu {
                assert_eq!((result, calls), (Ok(7), vec![]));
            } else {
                assert_eq!((result, calls), (Ok(8), vec![vec![]]));
            }
        }
    }

    #[test]
    fn model_params_put_the_layers_where_the_option_says() {
        let all = i32::try_from(ALL_GPU_LAYERS).expect("fits");
        assert_eq!(model_params(true).expect("params").n_gpu_layers(), all);
        let cpu = model_params(false).expect("params");
        assert_eq!(cpu.n_gpu_layers(), 0);
        assert!(cpu.devices().is_empty());
    }

    fn shape(gpu: bool) -> ContextShape {
        ContextShape {
            context_size: 256,
            sequences: 1,
            batch_size: 256,
            ubatch_size: 256,
            threads: 1,
            threads_batch: 1,
            flash_attention: FlashAttention::Disabled,
            gpu,
        }
    }

    /// GPU を使わないときは、CPU にある重みの計算を GPU へ回す（op_offload）のも止める。
    /// 使うときは llama.cpp の既定（回す）のまま変えない。
    #[test]
    fn without_the_gpu_no_operation_is_sent_to_it() {
        assert!(!context_params(&shape(false)).op_offload());
        let default = LlamaContextParams::default().op_offload();
        assert!(default);
        assert_eq!(context_params(&shape(true)).op_offload(), default);
    }
}
