//! モデルとコンテキストを1つにまとめた型。
//!
//! llama-cpp-2 の `LlamaContext<'a>` はモデル（`&'a LlamaModel`）を借りる。両方を同じ構造体に持つと自己参照になるので、
//! モデルをヒープに置いて生ポインタで持ち、コンテキストを先に、モデルを後に解放する。
//! 寿命をごまかす `unsafe` はこのファイルの中だけに閉じ込める。

use std::mem::ManuallyDrop;
use std::path::Path;
use std::ptr::NonNull;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;

use super::backend;
use crate::error::ModelError;

pub(crate) struct ModelSession {
    /// `model` を借りている。`Drop` で必ず `model` より先に解放する
    context: ManuallyDrop<LlamaContext<'static>>,
    /// 同じモデルの2つ目のコンテキスト（使い方の違う評価を、1つ目の数値に影響させずに行うため）。これもモデルより先に解放する
    extra: Option<ManuallyDrop<LlamaContext<'static>>>,
    /// `Box::into_raw` で作ったポインタ。`Drop` で `Box::from_raw` に戻して解放する
    model: NonNull<LlamaModel>,
}

// SAFETY: `LlamaModel` は Send + Sync、`LlamaContext` は Send（llama-cpp-2 がそう宣言している）。
// `ModelSession` はモデルを独占して持ち、外へは `&self` / `&mut self` の寿命でしか貸さないので、
// まるごと別のスレッドへ移しても、両方を一緒に移すのと同じ。`Sync` にはしない（コンテキストが Sync でないため）。
unsafe impl Send for ModelSession {}

impl ModelSession {
    /// モデルとコンテキストを読み込む。`extra_params` があれば2つ目のコンテキストも作る。コンテキストは順に作る（同時に作ると安全でないため）。
    pub(crate) fn load_with_extra(
        path: &Path,
        model_params: &LlamaModelParams,
        context_params: LlamaContextParams,
        extra_params: Option<LlamaContextParams>,
    ) -> Result<Self, ModelError> {
        let mut session = Self::load_main(path, model_params, context_params)?;
        if let Some(params) = extra_params {
            // 失敗したときは `session` がふつうに解放される（コンテキスト → モデルの順）
            session.add_extra(params)?;
        }
        Ok(session)
    }

    /// モデルと1つ目のコンテキストだけを読み込む（2つ目は後から `add_extra` で作れる）。
    pub(crate) fn load(
        path: &Path,
        model_params: &LlamaModelParams,
        context_params: LlamaContextParams,
    ) -> Result<Self, ModelError> {
        Self::load_main(path, model_params, context_params)
    }

    /// 2つ目のコンテキストを作る（すでにあれば作り直す）。失敗しても1つ目のコンテキストはそのまま使える。
    pub(crate) fn add_extra(&mut self, params: LlamaContextParams) -> Result<(), ModelError> {
        self.drop_extra();
        let backend = backend()?;
        // SAFETY: `load_main` と同じ。モデルは `self` が解放するまで生き、2つ目のコンテキストも `Drop` で先に解放する
        let model_ref: &'static LlamaModel = unsafe { self.model.as_ref() };
        let extra = model_ref
            .new_context(backend, params)
            .map_err(|error| ModelError::llama("2つ目のコンテキストの作成", error))?;
        self.extra = Some(ManuallyDrop::new(extra));
        Ok(())
    }

    /// 2つ目のコンテキストを解放する（なければ何もしない）。モデルと1つ目のコンテキストはそのまま。
    pub(crate) fn drop_extra(&mut self) {
        if let Some(mut extra) = self.extra.take() {
            // SAFETY: 取り出したので、ここで1回だけ解放する。モデルはまだ生きている
            unsafe { ManuallyDrop::drop(&mut extra) };
        }
    }

    fn load_main(
        path: &Path,
        model_params: &LlamaModelParams,
        context_params: LlamaContextParams,
    ) -> Result<Self, ModelError> {
        let backend = backend()?;
        let model = LlamaModel::load_from_file(backend, path, model_params)
            .map_err(|error| ModelError::llama("モデルの読み込み", error))?;
        let model = NonNull::from(Box::leak(Box::new(model)));
        // SAFETY: `model` はこの構造体が解放するまで生きていて、動かない（ヒープ上にある）。
        // 'static として借りたコンテキストは、`Drop` でモデルより先に解放する。
        let model_ref: &'static LlamaModel = unsafe { model.as_ref() };
        match model_ref.new_context(backend, context_params) {
            Ok(context) => Ok(Self {
                context: ManuallyDrop::new(context),
                extra: None,
                model,
            }),
            Err(error) => {
                // SAFETY: コンテキストは作られていないので、モデルを借りているものはない
                drop(unsafe { Box::from_raw(model.as_ptr()) });
                Err(ModelError::llama("コンテキストの作成", error))
            }
        }
    }

    pub(crate) fn model(&self) -> &LlamaModel {
        // SAFETY: `model` は `self` が生きているあいだ有効
        unsafe { self.model.as_ref() }
    }

    /// モデルとコンテキストを同時に借りる（トークン化しながら評価するため）。
    pub(crate) fn parts(&mut self) -> (&LlamaModel, &mut LlamaContext<'static>) {
        // SAFETY: `model` は `self` が生きているあいだ有効。モデルは共有参照なので、コンテキストの可変参照と同時に借りてよい
        let model = unsafe { self.model.as_ref() };
        (model, &mut self.context)
    }

    /// 2つ目のコンテキスト（作っていなければ `None`）。
    pub(crate) fn extra(&mut self) -> Option<&mut LlamaContext<'static>> {
        self.extra.as_deref_mut()
    }

    /// 2つ目のコンテキストを作ってあるか。
    pub(crate) fn has_extra(&self) -> bool {
        self.extra.is_some()
    }
}

impl Drop for ModelSession {
    fn drop(&mut self) {
        // SAFETY: コンテキスト（2つ目も）を先に解放し、そのあとでモデルを解放する。どれもここで1回だけ
        unsafe {
            if let Some(extra) = self.extra.as_mut() {
                ManuallyDrop::drop(extra);
            }
            ManuallyDrop::drop(&mut self.context);
            drop(Box::from_raw(self.model.as_ptr()));
        }
    }
}
