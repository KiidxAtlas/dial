//! Registry of the external software that optional Dial features depend on.
//!
//! Each [`Recipe`] says how to detect a dependency, which install methods exist, and which
//! settings to save once the install succeeds and the health check passes. Recipes with
//! minimum runtime versions probe candidates before exposing them to setup.

pub mod bundled_node;
pub mod bundled_python;
mod espeak;
mod kokoro;
pub mod lsp_prebuilt;
pub mod plan;
pub mod prebuilt;
pub mod run;
pub mod source_build;
pub mod updates;

pub(crate) use kokoro::{install_keyword, keyword_supported};

use std::path::{Path, PathBuf};

const MUSE_INSTALL_HINT: &str = "Dial can install Muse Inference on Apple Silicon with macOS 26.2+ or Linux x86_64 with an NVIDIA CUDA GPU. For ROCm, install manually and set DIAL_MUSE_INFERENCE to the executable.";

/// Minimum Bun version that the `bun` recipe accepts.
pub const BUN_MIN: (u64, u64, u64) = (1, 3, 14);

/// Minimum Node.js major.minor.patch for the `node` recipe (`eval.node` needs Node 22+).
pub const NODE_MIN: (u64, u64, u64) = (22, 0, 0);

/// One way to obtain a dependency. Language servers use the package manager's normal locations;
/// other optional runtimes may use Dial's user directory. Nothing runs with sudo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// npm packages installed with `npm install --prefix <install dir>`.
    Npm(&'static [&'static str]),
    /// A Python tool installed with `uv tool install` into the install dir.
    Uv(&'static str),
    /// npm packages installed in npm's configured global prefix, or in Dial's install directory
    /// when the only npm is the one from Dial's own Node.js.
    NpmGlobal(&'static [&'static str]),
    /// A Python CLI installed in uv's normal tool environment and bin directory.
    UvTool(&'static str),
    /// A Homebrew formula. Homebrew installs into its own prefix, without sudo.
    Brew(&'static str),
    /// Build a pinned Nix flake into the Nix store; retain it with a private output link.
    NixBuild(&'static str),
    /// Needs the user: a service, a model file, or a privileged install. Dial shows the hint.
    Manual(&'static str),
    /// A pinned release archive from the project's own download, verified by SHA-256 and unpacked
    /// into Dial's install directory. Used only when no package manager above is available.
    Download(prebuilt::Prebuilt),
    /// A pinned source archive built with CMake (from uv) and the system compilers, installed
    /// into Dial's install directory. Used where no prebuilt above runs on this machine.
    Cmake(&'static source_build::CmakeSource),
    /// A Go program installed with `go install <package>` using normal GOBIN/GOPATH settings.
    Go(&'static str),
    /// A rustup component (`rustup component add <name>`), which lands in the Rust toolchain.
    Rustup(&'static str),
}

/// Where the artifact a recipe detects lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// `<user_dir>/tools/<id>/…`: Dial's own install directory.
    Install,
    /// `<user_dir>/…`: shared Dial state, such as the MLX runtime.
    UserDir,
}

#[derive(Clone, Copy, Debug)]
pub struct Recipe {
    pub id: &'static str,
    pub title: &'static str,
    /// Recipe ids that must be ready first.
    pub requires: &'static [&'static str],
    /// Program searched for on `PATH` (empty: none).
    pub program: &'static str,
    pub base: Base,
    /// Artifact relative to `base` that proves a Dial install exists (empty: none).
    pub artifact: &'static str,
    /// Install methods in order of preference.
    pub methods: &'static [Method],
}

const LSP_TS: &[&str] = &["typescript", "typescript-language-server"];
const LSP_VSCODE: &[&str] = &["vscode-langservers-extracted"];

/// A language server installed from npm; the recipe id is the program name.
macro_rules! npm_lsp {
    ($program:literal, $title:literal, $packages:expr) => {
        Recipe {
            id: $program,
            title: $title,
            requires: &[],
            program: $program,
            base: Base::Install,
            artifact: concat!("node_modules/.bin/", $program),
            methods: &[Method::NpmGlobal($packages)],
        }
    };
}

/// A language server installed as a Python tool with uv.
macro_rules! uv_lsp {
    ($program:literal, $title:literal, $package:literal) => {
        Recipe {
            id: $program,
            title: $title,
            requires: &["uv"],
            program: $program,
            base: Base::Install,
            artifact: concat!("bin/", $program),
            methods: &[Method::UvTool($package)],
        }
    };
}

/// A language server from Homebrew where it is installed, otherwise the project's pinned release
/// for this platform (Windows, Linux, macOS without Homebrew), otherwise `$hint`.
macro_rules! release_lsp {
    ($program:literal, $title:literal, $formula:literal, $prebuilt:expr, $hint:expr) => {
        Recipe {
            id: $program,
            title: $title,
            requires: &[],
            program: $program,
            base: Base::Install,
            artifact: "",
            methods: &[
                Method::Brew($formula),
                Method::Download($prebuilt),
                Method::Manual($hint),
            ],
        }
    };
}

/// The llama.cpp server binary on this platform (GGUF models run on it).
const LLAMA_SERVER: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};

/// stable-diffusion.cpp's server binary on this platform (downloaded image checkpoints run on it).
const SD_SERVER: &str = if cfg!(windows) {
    "sd-server.exe"
} else {
    "sd-server"
};

pub const RECIPES: &[Recipe] = &[
    Recipe {
        id: crate::llm::download::HUB_HELPER,
        title: "Hugging Face model downloads (no MLX)",
        requires: &["uv"],
        program: "",
        base: Base::Install,
        artifact: crate::llm::download::HUB_INTERPRETER,
        methods: &[Method::Uv("huggingface_hub==2.4.0")],
    },
    Recipe {
        id: "bun",
        title: "Bun",
        requires: &[],
        program: "bun",
        base: Base::Install,
        // npm's extensionless .bin/bun on Windows is a POSIX shell shim, not a Win32 image.
        artifact: if cfg!(windows) {
            "node_modules/bun/bin/bun.exe"
        } else {
            "node_modules/.bin/bun"
        },
        methods: &[
            Method::Npm(&["bun"]),
            Method::Brew("bun"),
            Method::Download(prebuilt::BUN),
        ],
    },
    Recipe {
        id: "hindsight",
        title: "Hindsight service",
        requires: &[],
        program: "",
        base: Base::Install,
        artifact: "",
        methods: &[Method::Manual(
            "run ghcr.io/vectorize-io/hindsight with Docker, then set memory.hindsight.endpoint",
        )],
    },
    Recipe {
        id: "mlx-runtime",
        title: "Local MLX runtime",
        requires: &[],
        program: "",
        base: Base::UserDir,
        artifact: "python/.venv/bin/python",
        methods: &[Method::Manual(
            "run `dial setup -m` (needs uv and Apple Silicon)",
        )],
    },
    Recipe {
        id: "horizon-kv",
        title: "HorizonKV (MLX NVMe offload)",
        requires: &[],
        program: "",
        base: Base::UserDir,
        artifact: "python/.venv/bin/python",
        methods: &[Method::Manual(
            "run `/setup horizon-kv yes` (needs Apple Silicon, uv and git)",
        )],
    },
    Recipe {
        id: "espeak-ng",
        title: "eSpeak NG (standalone voice; not needed for Kokoro)",
        requires: &[],
        program: "espeak-ng",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Brew("espeak-ng"),
            Method::Download(prebuilt::ESPEAK_NG),
            Method::Cmake(&espeak::SOURCE),
            Method::Manual(if cfg!(target_os = "linux") {
                "install espeak-ng with your distribution’s package manager (Debian/Ubuntu: apt install espeak-ng), then check again"
            } else {
                "install eSpeak NG from https://github.com/espeak-ng/espeak-ng and put espeak-ng on PATH; Kokoro does not need it"
            }),
        ],
    },
    Recipe {
        id: "piper",
        title: "Piper",
        requires: &["uv"],
        program: "piper",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "bin/piper.exe"
        } else {
            "bin/piper"
        },
        methods: &[
            Method::Uv("piper-tts"),
            Method::Manual("pip install piper-tts"),
        ],
    },
    Recipe {
        id: "whisper-cpp",
        title: "whisper.cpp",
        requires: &[],
        program: "whisper-cli",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Brew("whisper-cpp"),
            Method::Download(prebuilt::WHISPER_CPP),
            Method::Cmake(&source_build::WHISPER_CPP),
            Method::Manual(
                "install whisper-cli from https://github.com/ggml-org/whisper.cpp and put it on PATH, then run setup to download the model",
            ),
        ],
    },
    Recipe {
        // Video frames and audio clips for the `read`, `video` and `audio` tools.
        id: "ffmpeg",
        title: "FFmpeg (video and audio)",
        requires: &[],
        program: "ffmpeg",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Brew("ffmpeg"),
            Method::Download(prebuilt::FFMPEG),
            Method::Manual("install FFmpeg from https://ffmpeg.org/download.html"),
        ],
    },
    Recipe {
        id: "mlx-whisper",
        title: "mlx-whisper",
        requires: &["uv"],
        program: "mlx_whisper",
        base: Base::Install,
        artifact: "bin/mlx_whisper",
        methods: &[Method::Uv("mlx-whisper")],
    },
    Recipe {
        id: "rust-analyzer",
        title: "rust-analyzer",
        requires: &[],
        program: "rust-analyzer",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Rustup("rust-analyzer"),
            Method::Brew("rust-analyzer"),
        ],
    },
    Recipe {
        id: "typescript-language-server",
        title: "typescript-language-server",
        requires: &[],
        program: "typescript-language-server",
        base: Base::Install,
        artifact: "node_modules/.bin/typescript-language-server",
        methods: &[Method::NpmGlobal(LSP_TS)],
    },
    Recipe {
        id: "pyright-langserver",
        title: "pyright",
        requires: &[],
        program: "pyright-langserver",
        base: Base::Install,
        artifact: "node_modules/.bin/pyright-langserver",
        methods: &[Method::NpmGlobal(&["pyright"])],
    },
    Recipe {
        id: "gopls",
        title: "gopls",
        requires: &[],
        program: "gopls",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Go("golang.org/x/tools/gopls@latest"),
            Method::Brew("gopls"),
        ],
    },
    release_lsp!(
        "lua-language-server",
        "lua-language-server",
        "lua-language-server",
        lsp_prebuilt::LUA_LANGUAGE_SERVER,
        if cfg!(target_env = "musl") {
            "lua-language-server publishes no musl build: on Alpine run `apk add lua-language-server`, or build it from https://github.com/LuaLS/lua-language-server and put bin/lua-language-server on PATH"
        } else {
            "install lua-language-server from https://github.com/LuaLS/lua-language-server/releases and put bin/lua-language-server on PATH"
        }
    ),
    release_lsp!(
        "zls",
        "zls",
        "zls",
        lsp_prebuilt::ZLS,
        "install the zls release that matches your Zig version from https://github.com/zigtools/zls/releases and put zls on PATH"
    ),
    npm_lsp!(
        "bash-language-server",
        "bash-language-server",
        &["bash-language-server"]
    ),
    npm_lsp!(
        "yaml-language-server",
        "yaml-language-server",
        &["yaml-language-server"]
    ),
    npm_lsp!(
        "vscode-html-language-server",
        "HTML language server",
        LSP_VSCODE
    ),
    npm_lsp!(
        "vscode-css-language-server",
        "CSS language server",
        LSP_VSCODE
    ),
    npm_lsp!(
        "vscode-json-language-server",
        "JSON language server",
        LSP_VSCODE
    ),
    npm_lsp!(
        "vscode-eslint-language-server",
        "ESLint language server",
        LSP_VSCODE
    ),
    npm_lsp!(
        "svelteserver",
        "Svelte language server",
        &["svelte-language-server"]
    ),
    npm_lsp!(
        "vue-language-server",
        "Vue language server",
        &["@vue/language-server"]
    ),
    npm_lsp!(
        "astro-ls",
        "Astro language server",
        &["@astrojs/language-server"]
    ),
    npm_lsp!("intelephense", "Intelephense", &["intelephense"]),
    npm_lsp!(
        "docker-langserver",
        "Dockerfile language server",
        &["dockerfile-language-server-nodejs"]
    ),
    npm_lsp!(
        "prisma-language-server",
        "Prisma language server",
        &["@prisma/language-server"]
    ),
    npm_lsp!(
        "vim-language-server",
        "Vim language server",
        &["vim-language-server"]
    ),
    npm_lsp!(
        "graphql-lsp",
        "GraphQL language server",
        &["graphql-language-service-cli"]
    ),
    npm_lsp!(
        "tailwindcss-language-server",
        "Tailwind CSS language server",
        &["@tailwindcss/language-server"]
    ),
    npm_lsp!(
        "emmet-language-server",
        "Emmet language server",
        &["emmet-language-server"]
    ),
    npm_lsp!("biome", "Biome", &["@biomejs/biome"]),
    uv_lsp!("pylsp", "python-lsp-server", "python-lsp-server"),
    uv_lsp!("basedpyright-langserver", "basedpyright", "basedpyright"),
    uv_lsp!("ruff", "Ruff", "ruff"),
    uv_lsp!("ty", "ty", "ty"),
    release_lsp!(
        "marksman",
        "marksman",
        "marksman",
        lsp_prebuilt::MARKSMAN,
        "install marksman from https://github.com/artempyanykh/marksman/releases and put it on PATH"
    ),
    release_lsp!(
        "texlab",
        "texlab",
        "texlab",
        lsp_prebuilt::TEXLAB,
        "texlab publishes no build for this system: run `cargo install --locked --git https://github.com/latex-lsp/texlab --tag v5.26.0 texlab` (needs Rust), then check again"
    ),
    Recipe {
        id: "jdtls",
        title: "Eclipse JDT language server",
        requires: &[],
        program: "jdtls",
        base: Base::Install,
        artifact: "",
        // Homebrew's formula brings its own JDK and Python. The pinned release runs on the Java
        // 21+ and Python 3 already on PATH; see `download_runtimes`.
        methods: &[Method::Brew("jdtls"), Method::Download(prebuilt::JDTLS)],
    },
    Recipe {
        id: "elixir-ls",
        title: "ElixirLS",
        requires: &[],
        program: "elixir-ls",
        base: Base::Install,
        artifact: "",
        // The release is a launcher that builds ElixirLS with the user's own Elixir and OTP, so it
        // always matches the BEAM the project compiles with; see `download_runtimes`.
        methods: &[
            Method::Brew("elixir-ls"),
            Method::Download(prebuilt::ELIXIR_LS),
        ],
    },
    release_lsp!(
        "gleam",
        "Gleam",
        "gleam",
        lsp_prebuilt::GLEAM,
        "install Gleam from https://gleam.run/getting-started/installing/ and put gleam on PATH"
    ),
    release_lsp!(
        "helm_ls",
        "helm-ls",
        "helm-ls",
        lsp_prebuilt::HELM_LS,
        "helm-ls publishes no build for this system: run `go install github.com/mrjosh/helm-ls@v0.5.5` and put the result on PATH as helm_ls, then check again"
    ),
    Recipe {
        id: "nixd",
        title: "nixd",
        requires: &[],
        program: "nixd",
        base: Base::Install,
        artifact: "result/bin/nixd",
        methods: if cfg!(windows) {
            &[Method::Manual(
                "nixd needs Nix, which is not supported on native Windows. Use Dial and Nix in a Linux environment such as WSL instead.",
            )]
        } else {
            &[
                Method::Brew("nixd"),
                // nix-community/nixd 2.9.4, with its upstream flake.lock.
                Method::NixBuild(
                    "github:nix-community/nixd/5c2068140c96b62057fd660477fe5864b1f256fc#nixd",
                ),
                Method::Manual(
                    "install Nix from https://nixos.org/download/, then check again to install nixd",
                ),
            ]
        },
    },
    // Delve, the Go debug adapter (`dlv dap`), offered when the `dap` tool needs it.
    Recipe {
        id: "dlv",
        title: "Delve (dlv)",
        requires: &[],
        program: "dlv",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Go("github.com/go-delve/delve/cmd/dlv@latest"),
            Method::Brew("delve"),
        ],
    },
    Recipe {
        id: "debugpy",
        title: "debugpy (Python DAP debugger)",
        requires: &["uv"],
        program: "debugpy-adapter",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "bin/debugpy-adapter.exe"
        } else {
            "bin/debugpy-adapter"
        },
        methods: &[Method::Uv("debugpy")],
    },
    Recipe {
        id: "qemu",
        title: "QEMU (guest VM hypervisor)",
        requires: &[],
        program: "qemu-system-x86_64",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Brew("qemu"),
            Method::Manual("install QEMU from https://www.qemu.org/download/"),
        ],
    },
    Recipe {
        id: "tea",
        title: "Gitea CLI (tea)",
        requires: &[],
        program: "tea",
        base: Base::Install,
        artifact: "",
        methods: &[
            Method::Brew("tea"),
            Method::Go("code.gitea.io/tea@latest"),
            Method::Manual("install Gitea CLI (`tea`) from https://gitea.com/gitea/tea/releases"),
        ],
    },
    Recipe {
        id: "node",
        title: "Node.js",
        requires: &[],
        program: "node",
        base: Base::Install,
        artifact: "",
        methods: &[Method::Brew("node"), Method::Download(prebuilt::NODE)],
    },
    Recipe {
        id: "uv",
        title: "uv",
        requires: &[],
        program: "uv",
        base: Base::Install,
        artifact: "",
        methods: &[Method::Brew("uv"), Method::Download(prebuilt::UV)],
    },
    Recipe {
        id: "ollama",
        title: "Ollama",
        requires: &[],
        program: "ollama",
        base: Base::Install,
        artifact: "",
        // Homebrew first, then the pinned archive (not on musl), then the official page.
        methods: &[
            Method::Brew("ollama"),
            Method::Download(prebuilt::OLLAMA),
            Method::Manual("install Ollama from https://ollama.com/download"),
        ],
    },
    Recipe {
        id: "llama-cpp",
        title: "llama.cpp (llama-server)",
        requires: &[],
        program: LLAMA_SERVER,
        base: Base::Install,
        artifact: LLAMA_SERVER,
        // Homebrew where it exists; otherwise the pinned archive (Windows and glibc Linux x64).
        methods: &[
            Method::Brew("llama.cpp"),
            Method::Download(prebuilt::LLAMA_CPP),
            Method::Manual(
                "install or build llama.cpp for your platform (https://github.com/ggml-org/llama.cpp) and set DIAL_LLAMA_SERVER to the resulting llama-server executable",
            ),
        ],
    },
    Recipe {
        id: "sd-cpp",
        title: "stable-diffusion.cpp (sd-server)",
        requires: &[],
        program: SD_SERVER,
        base: Base::Install,
        artifact: SD_SERVER,
        // No package manager ships sd-server; the pinned release archive covers macOS arm64,
        // glibc Linux x64 and Windows x64.
        methods: &[
            Method::Download(prebuilt::SD_CPP),
            Method::Manual(
                "install or build stable-diffusion.cpp for your platform (https://github.com/leejet/stable-diffusion.cpp) and set DIAL_SD_SERVER to the resulting sd-server executable",
            ),
        ],
    },
    Recipe {
        id: "mlx-serve",
        title: "MLX-Serve (mlx-serve)",
        requires: &[],
        program: "mlx-serve",
        base: Base::Install,
        artifact: "mlx-serve",
        // Runs MLX chat models and image packs on Apple Silicon. Its Homebrew formula needs a
        // third-party tap, so Dial installs the pinned release archive (macOS arm64 only).
        methods: &[
            Method::Download(prebuilt::MLX_SERVE),
            Method::Manual(
                "install MLX-Serve from https://github.com/ddalcu/mlx-serve/releases (macOS on Apple Silicon) and set DIAL_MLX_SERVE to its mlx-serve",
            ),
        ],
    },
    Recipe {
        id: "muse-inference",
        title: "Muse Inference (Glimmer)",
        requires: &["uv"],
        program: "muse-inference",
        base: Base::Install,
        artifact: "bin/muse-inference",
        methods: &[
            Method::Uv("muse-inference==0.1.0rc5"),
            Method::Manual(MUSE_INSTALL_HINT),
        ],
    },
    Recipe {
        id: "vllm-mlx",
        title: "vLLM-MLX (vllm-mlx)",
        requires: &["uv"],
        program: "vllm-mlx",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "Scripts/vllm-mlx.exe"
        } else {
            "bin/vllm-mlx"
        },
        methods: &[
            Method::Uv("vllm-mlx"),
            Method::Manual(
                "install vllm-mlx on Apple Silicon (`uv tool install vllm-mlx`) and set DIAL_VLLM_MLX_SERVER",
            ),
        ],
    },
    Recipe {
        id: "mistral-rs",
        title: "mistral.rs (mistralrs-server)",
        requires: &[],
        program: "mistralrs-server",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "mistralrs-server.exe"
        } else {
            "mistralrs-server"
        },
        methods: &[
            Method::Brew("mistral.rs"),
            Method::Manual(
                "install mistralrs-server via `cargo install mistralrs-server` or https://github.com/EricLBuehler/mistral.rs/releases and set DIAL_MISTRALRS_SERVER",
            ),
        ],
    },
    Recipe {
        id: "ik-llama",
        title: "ik_llama.cpp (ik-llama-server)",
        requires: &[],
        program: "ik-llama-server",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "ik-llama-server.exe"
        } else {
            "ik-llama-server"
        },
        methods: &[Method::Manual(
            "select ik_llama.cpp in Dial Desktop to download and build it into ~/.dial/tools/ik-llama, or build https://github.com/ikawrakow/ik_llama.cpp and set DIAL_IK_LLAMA_SERVER",
        )],
    },
    Recipe {
        id: "atomic-engine",
        title: "Atomic Engine (atomic-llama-server)",
        requires: &[],
        program: "atomic-llama-server",
        base: Base::Install,
        artifact: "atomic-llama-server",
        methods: &[Method::Manual(
            "select Atomic Engine in Dial Desktop's model picker to download and build it on Apple Silicon, or set DIAL_ATOMIC_SERVER",
        )],
    },
    Recipe {
        id: "vllm",
        title: "vLLM (vllm)",
        requires: &["uv"],
        program: "vllm",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "Scripts/vllm.exe"
        } else {
            "bin/vllm"
        },
        methods: &[
            Method::Uv("vllm"),
            Method::Manual("install vLLM on Linux (https://docs.vllm.ai) and set DIAL_VLLM_SERVER"),
        ],
    },
    Recipe {
        id: "sglang",
        title: "SGLang (sglang)",
        requires: &["uv"],
        program: "sglang",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "Scripts/sglang.exe"
        } else {
            "bin/sglang"
        },
        methods: &[
            Method::Uv("sglang"),
            Method::Manual(
                "install SGLang on Linux (https://docs.sglang.ai) and set DIAL_SGLANG_SERVER",
            ),
        ],
    },
    Recipe {
        id: "exl3",
        title: "ExLlamaV3 (exllamav3-server)",
        requires: &["uv"],
        program: "exllamav3-server",
        base: Base::Install,
        artifact: if cfg!(windows) {
            "Scripts/exllamav3-server.exe"
        } else {
            "bin/exllamav3-server"
        },
        methods: &[
            Method::Uv("exllamav3"),
            Method::Manual(
                "install ExLlamaV3 / TabbyAPI on an NVIDIA CUDA host and set DIAL_EXL3_SERVER",
            ),
        ],
    },
    Recipe {
        id: "kokoro",
        title: "Kokoro-82M local voice",
        requires: &[],
        program: "",
        base: Base::Install,
        artifact: "",
        methods: &[Method::Download(kokoro::RUNTIME)],
    },
    Recipe {
        id: "hey-dial",
        title: "Hey Dial local wake detector",
        requires: &[],
        program: "",
        base: Base::Install,
        artifact: "",
        methods: &[Method::Download(kokoro::RUNTIME)],
    },
];

pub fn recipe(id: &str) -> Option<&'static Recipe> {
    RECIPES.iter().find(|recipe| recipe.id == id)
}

/// A program a downloaded release launches through rather than bundles. It must be on `PATH`
/// (Java also from `JAVA_HOME`) before Dial downloads the release, and new enough to run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Runtime {
    pub title: &'static str,
    pub program: &'static str,
    pub version_args: &'static [&'static str],
    pub min: (u64, u64, u64),
    /// How to install it on this platform; Dial does not install language runtimes itself.
    pub hint: &'static str,
}

const JAVA: Runtime = Runtime {
    title: "Java 21+ (JDK)",
    program: "java",
    version_args: &["--version"],
    min: (21, 0, 0),
    hint: if cfg!(windows) {
        "install a JDK 21 or newer (for example `winget install EclipseAdoptium.Temurin.21.JDK`) so java is on PATH or JAVA_HOME is set"
    } else if cfg!(target_os = "macos") {
        "install Homebrew so Dial can use its jdtls formula, or install a JDK 21 or newer (https://adoptium.net) and set JAVA_HOME"
    } else {
        "install a JDK 21 or newer with your package manager (Debian/Ubuntu: apt install openjdk-21-jdk-headless) or from https://adoptium.net"
    },
};

/// jdtls' launcher is a Python script: `bin/jdtls` runs `python3`, `bin/jdtls.bat` runs `python`.
const PYTHON: Runtime = Runtime {
    title: "Python 3.9+",
    program: if cfg!(windows) { "python" } else { "python3" },
    version_args: &["--version"],
    min: (3, 9, 0),
    hint: if cfg!(windows) {
        "install Python 3 from https://www.python.org/downloads/windows/ (or `winget install Python.Python.3.12`) with \"Add python.exe to PATH\"; the Microsoft Store alias does not work"
    } else if cfg!(target_os = "macos") {
        "install Homebrew so Dial can use its jdtls formula, or install Python 3 from https://www.python.org/downloads/macos/"
    } else {
        "install python3 with your package manager (Debian/Ubuntu: apt install python3)"
    },
};

/// ElixirLS 0.31 builds with Elixir 1.16 or newer (Erlang/OTP comes with it).
const ELIXIR: Runtime = Runtime {
    title: "Elixir 1.16+ with Erlang/OTP",
    program: "elixir",
    version_args: &["--short-version"],
    min: (1, 16, 0),
    hint: if cfg!(windows) {
        "install Erlang/OTP and Elixir with the Windows installers from https://elixir-lang.org/install.html#windows so elixir is on PATH"
    } else if cfg!(target_os = "macos") {
        "install Homebrew so Dial can use its elixir-ls formula, or install Elixir and Erlang/OTP (https://elixir-lang.org/install.html, e.g. with asdf or mise)"
    } else {
        "install Elixir 1.16+ and Erlang/OTP from https://elixir-lang.org/install.html (distribution packages are often older; asdf or mise give current versions)"
    },
};

/// ElixirLS' installer fetches its sources with git.
const GIT: Runtime = Runtime {
    title: "git",
    program: "git",
    version_args: &["--version"],
    min: (0, 0, 0),
    hint: if cfg!(windows) {
        "install Git for Windows from https://git-scm.com/download/win (or `winget install Git.Git`)"
    } else if cfg!(target_os = "macos") {
        "install the Xcode Command Line Tools (xcode-select --install) or Homebrew"
    } else {
        "install git with your package manager (Debian/Ubuntu: apt install git)"
    },
};

/// Runtimes the pinned download of `id` needs from the system; empty for self-contained ones.
pub fn download_runtimes(id: &str) -> &'static [Runtime] {
    match id {
        "jdtls" => &[JAVA, PYTHON],
        "elixir-ls" => &[ELIXIR, GIT],
        _ => &[],
    }
}

/// Where a runtime is found: Java honors `JAVA_HOME` first, as jdtls' launcher does.
pub fn find_runtime(runtime: &Runtime, env: &Env, java_home: Option<&Path>) -> Option<PathBuf> {
    if runtime.program == "java"
        && let Some(home) = java_home
        && let Some(java) =
            crate::platform::fs::executable_candidate(&home.join("bin").join("java"))
    {
        return Some(java);
    }
    env.find(runtime.program)
}

/// Dial's own install directory for one dependency.
pub fn install_dir(user_dir: &Path, id: &str) -> PathBuf {
    crate::config::paths::tools_dir(user_dir).join(id)
}

/// `ffmpeg` or `ffprobe`: on `PATH`, or the copy setup downloaded into `user_dir`.
pub fn media_program(name: &str, user_dir: &Path) -> Option<PathBuf> {
    crate::platform::fs::system_program(name).or_else(|| managed_media_program(name, user_dir))
}

/// Setup's own `ffmpeg` or `ffprobe`; `None` for any other name.
pub(crate) fn managed_media_program(name: &str, user_dir: &Path) -> Option<PathBuf> {
    if !matches!(name, "ffmpeg" | "ffprobe") || user_dir.as_os_str().is_empty() {
        return None;
    }
    let program = install_dir(user_dir, "ffmpeg").join(name);
    crate::platform::fs::executable_candidate(&program)
}

/// What `PATH` and the user directory look like at one moment.
#[derive(Clone, Debug)]
pub struct Env {
    pub path: Vec<PathBuf>,
    pub user_dir: PathBuf,
}

impl Env {
    pub fn current(user_dir: &Path) -> Self {
        let path = crate::platform::fs::system_program_dirs();
        Self {
            path,
            user_dir: user_dir.to_path_buf(),
        }
    }

    /// Use the same project boundaries in doctor, previews and installation.
    pub fn for_layout(layout: &crate::config::paths::Layout) -> Self {
        Self::current(&layout.user_dir).outside_workspace(&layout.project_root)
    }

    /// Exclude bootstrap executables under the editable project, including aliases.
    #[must_use]
    pub fn outside_workspace(mut self, workspace: &Path) -> Self {
        let Ok(root) = workspace.canonicalize() else {
            self.path.clear();
            return self;
        };
        let outside = |path: &Path| path.canonicalize().is_ok_and(|p| !p.starts_with(&root));
        self.path.retain(|dir| {
            dir.is_absolute()
                && outside(dir)
                && RECIPES
                    .iter()
                    .map(|recipe| recipe.program)
                    .chain([
                        "npm", "brew", "python3", "python", "go", "rustup", "nix", "tabbyapi",
                    ])
                    .filter(|name| !name.is_empty())
                    .all(|name| {
                        crate::platform::fs::executable_candidate(&dir.join(name))
                            .is_none_or(|p| outside(&p))
                    })
        });
        self
    }

    pub fn find(&self, program: &str) -> Option<PathBuf> {
        crate::platform::fs::system_candidates(program, &self.path).next()
    }
}

/// Where a recipe's artifact lives under `env`: `PATH` first, then a Dial install.
pub fn locate(recipe: &Recipe, env: &Env) -> Option<PathBuf> {
    if crate::llm::local_format::server_variable(recipe.id).is_some() {
        return crate::llm::local_format::server_in(
            recipe.id,
            recipe.program,
            &env.user_dir,
            &env.path,
        );
    }
    if recipe.id == crate::llm::download::HUB_HELPER {
        let python = crate::llm::download::hub_python_in(&env.user_dir, Path::new(""), &env.path);
        return (!python.as_os_str().is_empty()).then_some(python);
    }
    candidates(recipe, env).find(|path| {
        // Browser and computer workers require a native Windows image, not a shell shim.
        if cfg!(windows)
            && recipe.id == "node"
            && !path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com")
            })
        {
            return false;
        }
        !matches!(recipe.id, "node" | "bun" | "uv") || run::health(recipe.id, path, None).is_ok()
    })
}

fn candidates<'a>(recipe: &'a Recipe, env: &'a Env) -> impl Iterator<Item = PathBuf> + 'a {
    crate::platform::fs::system_candidates(recipe.program, &env.path).chain(installed(recipe, env))
}

/// What Dial itself installed for `recipe`: its artifact, or the binary of a direct download or
/// source build.
fn installed(recipe: &Recipe, env: &Env) -> Option<PathBuf> {
    if env.user_dir.as_os_str().is_empty() {
        return None;
    }
    if recipe.id == "hey-dial" {
        return crate::voice::keyword::installed(&env.user_dir);
    }
    if recipe.id == "kokoro" {
        return crate::voice::kokoro::installed(&env.user_dir);
    }
    if recipe.id == "horizon-kv" {
        return horizon_kv_installed(&env.user_dir);
    }
    let dir = install_dir(&env.user_dir, recipe.id);
    if !recipe.artifact.is_empty() {
        let base = match recipe.base {
            Base::Install => dir.clone(),
            Base::UserDir => env.user_dir.clone(),
        };
        let path = base.join(recipe.artifact);
        if let Some(executable) = crate::platform::fs::executable_candidate(&path) {
            return Some(executable);
        }
    }
    recipe
        .methods
        .iter()
        .filter_map(|method| match method {
            Method::Download(prebuilt) => Some(dir.join(prebuilt.binary)),
            Method::Cmake(source) => Some(dir.join(source.binary)),
            _ => None,
        })
        .find_map(|path| crate::platform::fs::executable_candidate(&path))
}

/// Detect whether `horizonkv` is installed inside Dial's private MLX Python environment without
/// spawning Python on every `dial doctor` check.
fn horizon_kv_installed(user_dir: &Path) -> Option<PathBuf> {
    let venv = crate::config::paths::python_dir(user_dir).join(".venv");
    let python = crate::platform::fs::executable_candidate(&venv.join("bin").join("python"))?;
    let lib_dir = venv.join("lib");
    let entries = std::fs::read_dir(&lib_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("python") {
            continue;
        }
        let site_packages = entry.path().join("site-packages");
        if site_packages
            .join("horizonkv")
            .join("__init__.py")
            .is_file()
        {
            return Some(python);
        }
        if let Ok(pkgs) = std::fs::read_dir(&site_packages) {
            for pkg in pkgs.flatten() {
                let pkg_name = pkg.file_name();
                let Some(pkg_name) = pkg_name.to_str() else {
                    continue;
                };
                if pkg_name.starts_with("horizonkv-") && pkg_name.ends_with(".dist-info") {
                    return Some(python);
                }
            }
        }
    }
    None
}

/// The default whisper.cpp model (`ggml-base.en.bin`) from whisper.cpp's own download source.
/// The Hugging Face LFS etag publishes its SHA-256; the download is refused unless it matches.
pub const WHISPER_MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";
pub const WHISPER_MODEL_SHA256: &str =
    "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002";
pub const WHISPER_MODEL_BYTES: u64 = 147_964_211;

/// Where Dial keeps the whisper.cpp model it downloads during setup.
pub fn whisper_model_path(user_dir: &Path) -> PathBuf {
    crate::config::paths::models_dir(user_dir)
        .join("whisper")
        .join("ggml-base.en.bin")
}

/// Installed and usable. whisper.cpp also needs its model file, so a program alone is not enough.
pub fn is_ready(recipe: &Recipe, env: &Env) -> bool {
    ready_location(recipe, env).is_some()
}

fn ready_location(recipe: &Recipe, env: &Env) -> Option<PathBuf> {
    locate(recipe, env)
        .filter(|_| recipe.id != "whisper-cpp" || whisper_model_path(&env.user_dir).is_file())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Missing,
    /// Cannot run on this computer, so there is nothing to set up.
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    pub detail: String,
}

/// Detection for `dial doctor` and the `/setup` list.
pub fn report(env: &Env) -> Vec<Row> {
    RECIPES
        .iter()
        .map(|recipe| {
            let (status, detail) = if let Some(path) = ready_location(recipe, env) {
                (Status::Ready, path.display().to_string())
            } else if let Some(reason) = plan::unavailable(recipe, env) {
                (Status::Unavailable, reason.to_owned())
            } else {
                let hint = recipe.methods.iter().find_map(|method| match method {
                    Method::Manual(hint) => Some(*hint),
                    _ => None,
                });
                (Status::Missing, hint.unwrap_or("not installed").to_owned())
            };
            Row {
                id: recipe.id,
                title: recipe.title,
                status,
                detail,
            }
        })
        .collect()
}

/// Settings written after a dependency is installed and healthy. Empty for prerequisites.
pub fn settings_for(id: &str, location: &Path) -> Vec<(String, String)> {
    let value = location.display().to_string();
    let set = |path: &str| vec![(path.to_owned(), value.clone())];
    match id {
        "espeak-ng" => set("voice.tts.espeak_program"),
        "piper" => set("voice.tts.piper_program"),
        "whisper-cpp" => set("voice.stt.whisper_cpp_program"),
        "node" => set("eval.node"),
        "mlx-whisper" => set("voice.stt.mlx_whisper_program"),
        "rust-analyzer" => lsp("rust-analyzer", &value),
        "typescript-language-server" => lsp("typescript-language-server", &value),
        "pyright-langserver" => lsp("pyright", &value),
        "gopls" => lsp("gopls", &value),
        "lua-language-server" => lsp("lua-language-server", &value),
        "zls" => lsp("zls", &value),
        "jdtls" => lsp("jdtls", &value),
        "elixir-ls" => lsp("elixirls", &value),
        _ => Vec::new(),
    }
}

fn lsp(name: &str, value: &str) -> Vec<(String, String)> {
    vec![(format!("lsp.{name}.program"), value.to_owned())]
}

/// Maps a runtime launcher name (`node`, `npm`, `npx`, `uv`, `uvx`, `bun`, `bunx`) to the
/// dependency recipe id that provides it.
pub fn runtime_recipe_for(program: &str) -> Option<&'static str> {
    if Path::new(program).file_name()? != program {
        return None;
    }
    match program.to_ascii_lowercase().as_str() {
        "node" | "node.exe" | "npm" | "npm.cmd" | "npx" | "npx.cmd" => Some("node"),
        "uv" | "uv.exe" | "uvx" | "uvx.exe" => Some("uv"),
        "bun" | "bun.exe" | "bunx" | "bunx.exe" => Some("bun"),
        _ => None,
    }
}

/// Resolves a runtime executable (`node`, `npm`, `npx`, `uv`, `uvx`, `bun`, `bunx`) from Dial's
/// managed tool installations (or bundled Node) when it is not on the system `PATH`.
pub fn managed_program(user_dir: &Path, program: &str) -> Option<PathBuf> {
    let recipe_id = runtime_recipe_for(program)?;
    let env = Env::current(user_dir);
    let base = program;
    if recipe_id == "node"
        && let Ok(Some(bundled)) = bundled_node::provision()
    {
        if base.eq_ignore_ascii_case("node") || base.eq_ignore_ascii_case("node.exe") {
            return Some(bundled);
        }
        if let Some(dir) = bundled.parent()
            && let Some(sibling) =
                crate::platform::fs::find_program(Path::new(base), Some(dir.as_os_str()))
        {
            return Some(sibling);
        }
    }
    let target = recipe(recipe_id)?;
    let located = installed(target, &env)?;
    if located
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(base))
    {
        return Some(located);
    }
    let dir = located.parent()?;
    crate::platform::fs::find_program(Path::new(base), Some(dir.as_os_str()))
}

/// The `PATH` for a program npm installed into Dial's tools directory
/// (`<tools>/<id>/node_modules/.bin/<program>`), with Dial's own Node.js first. Those launchers
/// start `node` by name, which may not be on the user's `PATH`. `None` for any other program.
pub(crate) fn private_node_path(program: &Path) -> Option<std::ffi::OsString> {
    let bin = program.parent()?;
    if !bin.ends_with("node_modules/.bin") {
        return None;
    }
    let tools = bin.ancestors().nth(3)?;
    let node =
        crate::platform::fs::executable_candidate(&tools.join("node").join(prebuilt::NODE.binary))?;
    let dirs = std::iter::once(node.parent()?.to_path_buf())
        .chain(crate::platform::fs::system_program_dirs());
    std::env::join_paths(dirs).ok()
}

/// Use a compatible Node, provisioning a managed runtime when necessary.
pub fn ensure_managed_node(
    env: &Env,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<PathBuf, String> {
    ensure_managed_node_with_progress(env, cancel, &mut |_| {})
}

pub(crate) fn ensure_managed_node_with_progress(
    env: &Env,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    if let Some(target) = recipe("node")
        && let Some(found) = locate(target, env)
    {
        return Ok(found);
    }
    if env.user_dir.as_os_str().is_empty() {
        return Err("Cannot install Node.js without a Dial user directory".into());
    }
    progress("Installing Node.js…");
    run::install("node", env, cancel, progress)
        .map_err(|e| format!("auto-installing Node.js runtime: {e:#}"))
}

#[cfg(test)]
mod tests;
