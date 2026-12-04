//! llama.cpp の初期化。プロセスに1回だけ行い、以後は同じものを使い回す。
//!
//! # ログ
//! 既定では、llama.cpp と ggml のログを1行も出さない（入力の文章がログに混ざらないようにする方針）。
//! ログの受け口（`llama_log_set` / `ggml_log_set`）を、何もしない関数にしてから初期化する。
//! 初期化の中で Metal の準備のログが出るので、初期化の後では間に合わない。
//! 読み込みの失敗などは、ログではなくエラーの型（`ModelError` / `LoadError`）で返す。
//! 確認のために出したいときは、環境変数 `NOGOJI_LLAMA_LOG=1` で llama.cpp の既定（標準エラー）に戻す。

use std::os::raw::{c_char, c_void};
use std::sync::OnceLock;

use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::{list_llama_ggml_backend_devices, LlamaBackendDeviceType};

use crate::error::ModelError;

/// この環境変数を `1` にすると、llama.cpp のログを標準エラーに出す（Metal に載ったかの確認用）
const LOG_ENV: &str = "NOGOJI_LLAMA_LOG";
const LOG_ENABLED: &str = "1";

/// llama.cpp のログをどうするか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogPolicy {
    /// 何も出さない（既定）
    Silent,
    /// llama.cpp の既定のまま、標準エラーに出す
    Stderr,
}

/// 環境変数の値からログの扱いを決める。`1` のときだけ出す。
pub(crate) fn log_policy(value: Option<&str>) -> LogPolicy {
    if value == Some(LOG_ENABLED) {
        LogPolicy::Stderr
    } else {
        LogPolicy::Silent
    }
}

static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();

unsafe extern "C" fn discard_log(_level: llama_cpp_sys_2::ggml_log_level, _text: *const c_char, _data: *mut c_void) {}

/// llama.cpp と ggml のログの受け口を、何もしない関数にする。
fn silence_logs() {
    // SAFETY: 受け口の関数は、引数を読まずに戻るだけで、プロセスの終わりまで有効（静的な関数）。
    // user_data は使わないので null でよい。初期化の前に呼んでも、受け口の大域変数を書き換えるだけ
    unsafe {
        llama_cpp_sys_2::llama_log_set(Some(discard_log), std::ptr::null_mut());
        llama_cpp_sys_2::ggml_log_set(Some(discard_log), std::ptr::null_mut());
    }
}

fn init() -> Result<LlamaBackend, String> {
    let value = std::env::var(LOG_ENV).ok();
    if log_policy(value.as_deref()) == LogPolicy::Silent {
        silence_logs();
    }
    LlamaBackend::init().map_err(|error| error.to_string())
}

/// プロセスに1つだけの llama.cpp のバックエンド。
///
/// `LlamaBackend::init` は2回目の呼び出しでエラーになる。試験はスレッドを分けて同じプロセスで走るので、ここで1回にまとめる。
/// ほかのクレートが先に `LlamaBackend::init` を呼んでいると、ここはエラーになる（アプリでは nogoji-model だけが初期化する）。
pub(crate) fn backend() -> Result<&'static LlamaBackend, ModelError> {
    match BACKEND.get_or_init(init) {
        Ok(backend) => Ok(backend),
        Err(message) => Err(ModelError::Llama {
            operation: "初期化",
            message: message.clone(),
        }),
    }
}

/// llama.cpp に GPU（内蔵 GPU を含む）の装置が見えているか。
///
/// 見えていなければ、モデルは CPU で動く（`n_gpu_layers` を指定しても、黙って CPU に載る）。
///
/// # 限界（Q129 のお知らせには、これで足りるとした）
/// - 見ているのは「装置が見えるか」だけ。実際に何層を GPU に載せたかは見ていない
///   （それを返す安全な API が llama-cpp-2 に無い）。
/// - GPU の組み立て（Metal・Vulkan・CUDA）をしていない版では、いつも `false` になる。
///   Windows は `--features vulkan` で組む前提。
/// - 内蔵 GPU も GPU に数える（Vulkan が使う。ただし専用の GPU より遅い）。
/// - Vulkan のドライバが無い Windows で `false` になるかは、まだ確かめていない。
/// - アプリでは、読み込みの後に 1 回だけ聞く。設定のウィンドウを開いたまま読み込みが
///   終わると、次に開くまで表示に出ない。
pub fn gpu_found() -> Result<bool, ModelError> {
    backend()?;
    Ok(list_llama_ggml_backend_devices()
        .iter()
        .any(|device| is_gpu(device.device_type)))
}

fn is_gpu(device_type: LlamaBackendDeviceType) -> bool {
    matches!(
        device_type,
        LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gpu_devices_count_as_a_gpu() {
        assert!(is_gpu(LlamaBackendDeviceType::Gpu));
        assert!(is_gpu(LlamaBackendDeviceType::IntegratedGpu));
        assert!(!is_gpu(LlamaBackendDeviceType::Cpu));
        assert!(!is_gpu(LlamaBackendDeviceType::Accelerator));
        assert!(!is_gpu(LlamaBackendDeviceType::Unknown));
    }

    /// macOS は Metal 付きで組み立てるので、GPU が見える。
    #[cfg(target_os = "macos")]
    #[test]
    fn metal_is_found_on_macos() {
        assert!(gpu_found().expect("backend"));
    }

    #[test]
    fn logs_are_silent_unless_explicitly_enabled() {
        assert_eq!(log_policy(None), LogPolicy::Silent);
        assert_eq!(log_policy(Some("")), LogPolicy::Silent);
        assert_eq!(log_policy(Some("0")), LogPolicy::Silent);
        assert_eq!(log_policy(Some("true")), LogPolicy::Silent);
        assert_eq!(log_policy(Some("1")), LogPolicy::Stderr);
    }
}
