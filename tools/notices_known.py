"""Handwritten facts for third_party_notices.py.

Everything here was checked by hand (2026-11-26; the Windows parts on
2026-12-10). The generator fails when a
fact goes stale (a listed crate leaves the graph, starts shipping its own
license file, or llama.cpp gains a notice nobody looked at), so this file is
updated together with the dependencies.
"""

from __future__ import annotations

from dataclasses import dataclass

# ---- models and dictionary (not code; the app reads them at run time) ----

ZENZ = """\
zenz-v3.2-small
  Author: Miwa-Keita
  Model: https://huggingface.co/Miwa-Keita/zenz-v3.2-small
  File used by nogoji: the GGUF (Q5_K_M) published by Miwa-Keita at
    https://huggingface.co/Miwa-Keita/zenz-v3.2-small-gguf
  License: CC BY-SA 4.0 (per its Hugging Face metadata, as of 2026-11-26)
    https://creativecommons.org/licenses/by-sa/4.0/
  The app downloads this file from its original source. nogoji does not
  modify it."""

SARASHINA_COPYRIGHT = "Copyright (c) 2025 SB Intuitions"

SARASHINA = """\
nogoji proofreading model (based on Sarashina2.2-1B-instruct)
  nogoji's proofreading model is fine-tuned from Sarashina2.2-1B-instruct
  by SB Intuitions:
    https://huggingface.co/sbintuitions/sarashina2.2-1b-instruct-v0.1
  License of Sarashina2.2-1B-instruct: MIT. Its license text:"""

SUDACHIDICT = """\
SudachiDict (core edition), version 20261015
  Author: Works Applications
  Source: https://github.com/WorksApplications/SudachiDict
  Copyright (c) 2017-2023 Works Applications Co., Ltd.
  License: Apache-2.0. The dictionary's LEGAL notice and license text
  follow."""

# Files in tools/third_party/ (copied from the official distributions).
SUDACHIDICT_LEGAL = "SudachiDict-LEGAL.txt"
SUDACHIDICT_LICENSE = "SudachiDict-LICENSE-2.0.txt"
MIT_BODY = "MIT-body.txt"
MPL_TEXT = "MPL-2.0.txt"

# ---- Rust crates that publish no license file ----


@dataclass(frozen=True)
class Upstream:
    """A license file copied verbatim from a crate's repository into tools/third_party/.

    `file` is the copy's name there, `name` the file's name in the repository.

    `spdx` is the license it is the text of; None marks a file that explains
    the licensing (printed for every crate of the group).
    """

    file: str
    name: str
    spdx: str | None


@dataclass(frozen=True)
class Fallback:
    """Crates whose published package has no license text.

    Exactly one way to get the text:
    - `upstream`: the files copied from the repository (`source` says from
      where). Each crate gets the files whose `spdx` is one of the terms it
      declares, and every declared term must have one.
    - `spdx`: the standard text of that license (only MPL-2.0 is kept).
    - `borrow`: the license file of that crate (same repository and author).
    """

    crates: tuple[str, ...]
    reason: str
    spdx: str | None = None
    borrow: str | None = None
    upstream: tuple[Upstream, ...] = ()
    source: str = ""


OBJC2_FILES = (
    Upstream("objc2-LICENSE.md", "LICENSE.md", None),
    Upstream("objc2-LICENSE-MIT.txt", "LICENSE-MIT.txt", "MIT"),
    Upstream("objc2-LICENSE-APACHE.txt", "LICENSE-APACHE.txt", "Apache-2.0"),
    Upstream("objc2-LICENSE-ZLIB.txt", "LICENSE-ZLIB.txt", "Zlib"),
)
WEBVIEW2_RS_FILES = (Upstream("webview2-rs-LICENSE", "LICENSE", "MIT"),)
LLAMA_CPP_RS_FILES = (
    Upstream("llama-cpp-rs-LICENSE-MIT", "LICENSE-MIT", "MIT"),
    Upstream("llama-cpp-rs-LICENSE-APACHE", "LICENSE-APACHE", "Apache-2.0"),
)

FALLBACKS: tuple[Fallback, ...] = (
    Fallback(
        crates=(
            "block2",
            "dispatch2",
            "objc2",
            "objc2-app-kit",
            "objc2-application-services",
            "objc2-cloud-kit",
            "objc2-core-data",
            "objc2-core-foundation",
            "objc2-core-graphics",
            "objc2-core-image",
            "objc2-core-services",
            "objc2-core-text",
            "objc2-core-video",
            "objc2-encode",
            "objc2-exception-helper",
            "objc2-foundation",
            "objc2-io-surface",
            "objc2-metal",
            "objc2-quartz-core",
            "objc2-security",
            "objc2-service-management",
            "objc2-web-kit",
        ),
        reason="The objc2 project (https://github.com/madsmtm/objc2) publishes "
        "these crates without a license file. The texts below are the "
        "repository's own (its LICENSE.md says which crates are MIT only).",
        upstream=OBJC2_FILES,
        source="https://github.com/madsmtm/objc2, branch main as fetched on 2026-11-26 "
        "(LICENSE.md, LICENSE-MIT.txt, LICENSE-APACHE.txt, LICENSE-ZLIB.txt)",
    ),
    Fallback(
        crates=("llama-cpp-2", "llama-cpp-sys-2"),
        reason="llama-cpp-rs (https://github.com/utilityai/llama-cpp-rs) publishes "
        "these crates without a license file. The texts below are the "
        "repository's own. The llama.cpp sources inside llama-cpp-sys-2 are "
        "listed in their own section.",
        upstream=LLAMA_CPP_RS_FILES,
        source="https://github.com/utilityai/llama-cpp-rs, tag 0.1.161 (LICENSE-MIT, LICENSE-APACHE)",
    ),
    Fallback(
        crates=("webview2-com", "webview2-com-macros", "webview2-com-sys"),
        reason="webview2-rs (https://github.com/wravery/webview2-rs) publishes "
        "these crates (Windows only) without a license file. The text below "
        "is the repository's own. The WebView2 loader that webview2-com-sys "
        "links is listed with the SDK code.",
        upstream=WEBVIEW2_RS_FILES,
        source="https://github.com/wravery/webview2-rs, LICENSE at commit "
        "edc2caf886175ccaebe86078c9cfe1ae2a187328 (webview2-com 0.39.1, "
        "webview2-com-sys 0.39.1) and dffa41a8a46d3f5565eefbff2de57d38d399f158 "
        "(webview2-com-macros 0.8.1); the same file at both",
    ),
    Fallback(
        crates=("selectors",),
        reason="selectors (https://github.com/servo/stylo) is published without "
        "a license file.",
        spdx="MPL-2.0",
    ),
    Fallback(
        crates=("alloc-stdlib",),
        reason="alloc-stdlib is published without a license file; alloc-no-stdlib "
        "comes from the same repository and author and ships the text.",
        borrow="alloc-no-stdlib",
    ),
)

# Crates whose license files are all shorter than the generator's minimum
# (a file that only points elsewhere), accepted with the reason. None today.
SHORT_TEXTS_OK: dict[str, str] = {}

# Crates whose license says "A AND B" but ship fewer distinct texts than
# AND groups, accepted with the reason. None today.
AND_TEXTS_OK: dict[str, str] = {}

# ---- the Rust standard library (compiled into every Rust program) ----

RUST_STD_TITLE = "Rust standard library (std, core, alloc)"
RUST_STD_LICENSE = "MIT OR Apache-2.0"
RUST_STD_URL = "https://github.com/rust-lang/rust"
# Wording of "COPYRIGHT-library.html" in the Rust toolchain's share/doc/rust
# (rustc 1.100.0): "Copyright: The Rust Project Developers (see
# https://thanks.rust-lang.org)".
RUST_STD_COPYRIGHT = "Copyright (c) The Rust Project Developers"
RUST_STD_NOTE = """\
The Rust standard library is licensed under MIT OR Apache-2.0; its MIT text
follows. A few of its parts carry other notices (for example the Unicode
tables in core, under Unicode-3.0), and it is built with crates of its own.
They are listed in COPYRIGHT-library.html, which ships with the Rust
toolchain (share/doc/rust), and in the rust-lang/rust repository."""

# ---- C/C++ sources compiled from llama-cpp-sys-2 ----

LLAMA_SYS_CRATE = "llama-cpp-sys-2"
LLAMA_DIR = "llama.cpp"
# Features of llama-cpp-sys-2 this file was checked for. `mtmd` would also
# build vendor/hash, vendor/miniaudio and vendor/stb. `vulkan` is the
# Windows build; its headers come from the Vulkan SDK (SDK_PARTS).
LLAMA_CHECKED_FEATURES = frozenset({"common", "default", "metal", "vulkan"})


@dataclass(frozen=True)
class Vendored:
    """A third-party part of llama.cpp and where its notice is.

    `kind` is "file" (a license file), "block" (a comment block in a source
    file, from the line containing `start` to the line containing `end`),
    "mit-line" (an MIT copyright line in a source file; the standard MIT text
    is printed with it), or "mention" (the source names where code came from
    but carries no license text; that line is quoted). Paths are relative to
    the llama.cpp folder.
    """

    name: str
    license: str
    url: str
    kind: str
    path: str
    covers: tuple[str, ...] = ()
    start: str = ""
    end: str = ""


VENDORED: tuple[Vendored, ...] = (
    Vendored(
        name="llama.cpp (including ggml)",
        license="MIT",
        url="https://github.com/ggml-org/llama.cpp",
        kind="file",
        path="LICENSE",
        covers=("ggml/include/ggml-cann.h",),
    ),
    Vendored(
        name="llamafile sgemm (ggml/src/ggml-cpu/llamafile/sgemm.cpp)",
        license="MIT",
        url="https://github.com/Mozilla-Ocho/llamafile",
        kind="block",
        path="ggml/src/ggml-cpu/llamafile/sgemm.cpp",
        start="Copyright 2024 Mozilla Foundation",
        end="SOFTWARE.",
    ),
    Vendored(
        name="YaRN rope_yarn (ggml/src/ggml-cpu/ops.cpp, ggml-metal/kernels/rope.metal)",
        license="MIT",
        url="https://github.com/jquesnelle/yarn",
        kind="mit-line",
        path="ggml/src/ggml-cpu/ops.cpp",
        covers=("ggml/src/ggml-metal/kernels/rope.metal",),
        start="MIT licensed. Copyright (c)",
    ),
    Vendored(
        name="BPE tokenizer (src/llama-vocab.cpp)",
        license="MIT (as stated in the source; no license text in llama.cpp)",
        url="https://github.com/cmp-nct/ggllm.cpp",
        kind="mention",
        path="src/llama-vocab.cpp",
        start="adapted from https://github.com/cmp-nct/ggllm.cpp",
    ),
    Vendored(
        name="DRY sampler (src/llama-sampler.cpp)",
        license="not stated in the source",
        url="https://github.com/LostRuins/koboldcpp/pull/982",
        kind="mention",
        path="src/llama-sampler.cpp",
        start="Ported from Koboldcpp",
    ),
    Vendored(
        name="NEON exp/silu routines (ggml/src/ggml-cpu/vec.h)",
        license="not stated in the source",
        url="not named in the source (\"arm limited optimized routine\")",
        kind="mention",
        path="ggml/src/ggml-cpu/vec.h",
        start="adapted from arm limited optimized routine",
    ),
    Vendored(
        name="base64.hpp (common/base64.hpp)",
        license="Unlicense",
        url="https://github.com/ggml-org/llama.cpp/blob/master/common/base64.hpp",
        kind="block",
        path="common/base64.hpp",
        start="This is free and unencumbered software",
        end="unlicense.org",
    ),
    Vendored(
        name="cpp-httplib (vendor/cpp-httplib)",
        license="MIT",
        url="https://github.com/yhirose/cpp-httplib",
        kind="file",
        path="vendor/cpp-httplib/LICENSE",
    ),
    Vendored(
        name="JSON for Modern C++ (vendor/nlohmann)",
        license="MIT",
        url="https://github.com/nlohmann/json",
        kind="mit-line",
        path="vendor/nlohmann/json.hpp",
        covers=("vendor/nlohmann/json_fwd.hpp",),
        start="SPDX-FileCopyrightText:",
    ),
    Vendored(
        name="subprocess.h (vendor/sheredom)",
        license="Unlicense",
        url="https://github.com/sheredom/subprocess.h",
        kind="block",
        path="vendor/sheredom/subprocess.h",
        start="This is free and unencumbered software",
        end="unlicense.org",
    ),
)

# vendor/ folders that the build does not link (see LLAMA_CHECKED_FEATURES).
LLAMA_UNUSED_VENDOR = {
    "hash": "built only for mtmd (multimodal), which nogoji does not enable",
    "miniaudio": "used only by mtmd, which nogoji does not enable",
    "stb": "used only by mtmd, which nogoji does not enable",
}

# Folders whose files are compiled into nogoji (`common` on; Metal is built
# by llama.cpp's CMake on Apple, whatever the features). Every notice mark
# found there (notices_llama.NOTICE_MARK) must be mapped.
LLAMA_SCAN_RECURSIVE = (
    "src",
    "common",
    "include",
    "ggml/include",
    "ggml/src/ggml-cpu",
    "ggml/src/ggml-metal",
)
LLAMA_SCAN_FLAT = ("ggml/src",)
# A GPU backend's folder (with its subfolders, such as vulkan-shaders/) is
# scanned when the feature that builds it (build.rs sets GGML_VULKAN) is on
# in a target's graph.
LLAMA_SCAN_BY_FEATURE = {
    "vulkan": ("ggml/src/ggml-vulkan",),
}
# Checked features that need no backend folder of their own, with the reason.
# Every feature in LLAMA_CHECKED_FEATURES is here or in LLAMA_SCAN_BY_FEATURE.
LLAMA_FEATURES_WITHOUT_SCAN = {
    "common": "builds common/, which LLAMA_SCAN_RECURSIVE always covers",
    "default": "only turns on `common`",
    "metal": "llama.cpp's CMake builds Metal on Apple whatever the feature; "
    "ggml/src/ggml-metal is in LLAMA_SCAN_RECURSIVE",
}

# Marks that need no text of their own, with the reason.
LLAMA_NOTICE_IGNORED = {
    "src/llama-sampler.cpp": "mentions an algorithm adapted from a public-domain implementation",
    "ggml/include/ggml-sycl.h": "SYCL backend header; that backend is not built",
    "ggml/src/ggml-cpu/kleidiai/": "KleidiAI kernels; GGML_CPU_KLEIDIAI is off, not built",
}

# ---- C/C++ from SDKs, compiled or linked into a build ----


@dataclass(frozen=True)
class SdkFile:
    """A license file copied verbatim into tools/third_party/ (`file`), printed under `label`.

    With `start` and `end`, only the lines from the one containing `start`
    to the first one after it containing `end` are printed.
    """

    file: str
    label: str
    start: str = ""
    end: str = ""


@dataclass(frozen=True)
class SdkPart:
    """Code from an SDK that is not in a crate's sources but ends up in the binary.

    Listed in a target's notices when `crate` is in its graph (with
    `feature` on, if given). The generator fails when no target has it.
    """

    name: str
    license: str
    url: str
    crate: str
    feature: str | None
    note: str
    files: tuple[SdkFile, ...]
    source: str


SDK_PARTS: tuple[SdkPart, ...] = (
    SdkPart(
        name="WebView2 loader (WebView2LoaderStatic.lib, Microsoft WebView2 SDK)",
        license="BSD-3-Clause-style (LICENSE.txt of the WebView2 SDK)",
        url="https://aka.ms/webview",
        crate="webview2-com-sys",
        feature=None,
        note="webview2-com-sys ships WebView2LoaderStatic.lib from Microsoft's "
        "WebView2 SDK and links it statically into nogoji.exe.",
        files=(SdkFile(file="WebView2-SDK-LICENSE.txt", label="LICENSE.txt of the WebView2 SDK"),),
        source="the NuGet package Microsoft.Web.WebView2 1.0.3800.47 (LICENSE.txt), "
        "the SDK version webview2-rs pins at the commit of webview2-com-sys 0.39.1; "
        "its x64 WebView2LoaderStatic.lib is byte-identical to the crate's (SHA-256 89c6b872...)",
    ),
    SdkPart(
        name="Vulkan-Headers (vulkan.hpp and the C headers, Vulkan SDK)",
        license="Apache-2.0 OR MIT",
        url="https://github.com/KhronosGroup/Vulkan-Headers",
        crate=LLAMA_SYS_CRATE,
        feature="vulkan",
        note="llama.cpp's Vulkan backend (ggml/src/ggml-vulkan) is compiled "
        "against the Vulkan SDK's headers; code from vulkan.hpp is compiled "
        "into nogoji.exe. Licensed under Apache-2.0 OR MIT; its MIT text follows.",
        files=(
            SdkFile(file="Vulkan-Headers-LICENSE.md", label="LICENSE.md (repository)"),
            SdkFile(file="Vulkan-Headers-LICENSES-MIT.txt", label="LICENSES/MIT.txt (repository)"),
        ),
        source="https://github.com/KhronosGroup/Vulkan-Headers, tag vulkan-sdk-1.4.363.0 "
        "(LICENSE.md, LICENSES/MIT.txt)",
    ),
    SdkPart(
        name="SPIRV-Headers (spirv.hpp, Vulkan SDK)",
        license="MIT (Khronos wording)",
        url="https://github.com/KhronosGroup/SPIRV-Headers",
        crate=LLAMA_SYS_CRATE,
        feature="vulkan",
        note="ggml/src/ggml-vulkan includes spirv.hpp from the Vulkan SDK. The "
        "repository's LICENSE covers several file groups; the block for the "
        "headers follows.",
        files=(
            SdkFile(
                file="SPIRV-Headers-LICENSE",
                label="LICENSE (repository), the block for all files but those called out",
                start="Files: All files except",
                end="DEALINGS IN THE MATERIALS.",
            ),
        ),
        source="https://github.com/KhronosGroup/SPIRV-Headers, tag vulkan-sdk-1.4.363.0 (LICENSE)",
    ),
)

# ---- JavaScript bundled into the frontend ----


@dataclass(frozen=True)
class JsEmbedded:
    """Code another project wrote, shipped inside a JS package's files."""

    package: str
    name: str
    license: str
    path: str
    start: str
    end: str


JS_EMBEDDED: tuple[JsEmbedded, ...] = (
    JsEmbedded(
        package="@tauri-apps/api",
        name="tslib (external/tslib)",
        license="0BSD",
        path="external/tslib/tslib.es6.js",
        start="Copyright (c) Microsoft Corporation.",
        end="PERFORMANCE OF THIS SOFTWARE.",
    ),
)
# Folders under a package's external/ that are accounted for above.
JS_EXTERNAL_KNOWN = {"@tauri-apps/api": frozenset({"tslib"})}


@dataclass(frozen=True)
class JsInjected:
    """A build tool (a devDependency) that writes some of its own code into the bundle.

    Only the block from `start` to `end` of its license file is printed, and
    it must come before the line containing `before`: the rest of the file is
    about code inside the tool, not the bundle.
    """

    package: str
    what: str
    license: str
    path: str
    start: str
    end: str
    before: str


JS_INJECTED: tuple[JsInjected, ...] = (
    JsInjected(
        package="vite",
        what="Vite adds a little runtime code of its own to the bundle (for "
        "example its module preload helper). Its license, from the top of "
        "vite's LICENSE.md; the bundled dependencies listed below that are "
        "inside the vite tool, not in the app:",
        license="MIT",
        path="LICENSE.md",
        start="MIT License",
        end="SOFTWARE.",
        before="# Licenses of bundled dependencies",
    ),
)

# License terms that carry conditions beyond keeping the notice.
ATTENTION_TERMS = ("MPL", "LGPL", "GPL", "AGPL", "EPL", "CDDL", "Unicode", "CC-BY")
