//! Pinned prebuilt language servers for systems without Homebrew (Windows, most Linux).
//!
//! Each asset is the project's own GitHub release file; the SHA-256 is GitHub's published asset
//! digest, checked again after download. Programs land in `~/.dial/tools/<id>/`, where the
//! `lsp` tool also looks (see `servers::installed_dirs`). Platforms without an entry fall back to
//! the recipe's manual hint.

use super::prebuilt::{Asset, Format, Prebuilt};

/// lua-language-server 3.19.2. Archives hold `bin/` (program plus `main.lua`) and the server's
/// scripts at their root. Linux builds need glibc 2.17+; Windows on Arm runs the x64 build under
/// Windows 11's x64 emulation (the project publishes no Arm64 Windows build).
pub const LUA_LANGUAGE_SERVER: Prebuilt = Prebuilt {
    version: "3.19.2",
    binary: if cfg!(windows) {
        "bin/lua-language-server.exe"
    } else {
        "bin/lua-language-server"
    },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-darwin-arm64.tar.gz",
            sha256: "79149584320a23bd5fcd5bc31f47a1975acd8a4560a0e89036bb1016fa61687f",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-darwin-x64.tar.gz",
            sha256: "6f2174ece5ec63bcd9d5b22b2c902445c1cd9045fafe48c62602448ebf4c09cc",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-linux-x64.tar.gz",
            sha256: "93ad326b10f6c00911dd8c450fa098332dbd8f9f45d1052f5636a2d54479b947",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-linux-arm64.tar.gz",
            sha256: "17b8e401a874440adeb649e5024c364f2bb9d15156c74a40e56d1ae9a1b2e4f2",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-win32-x64.zip",
            sha256: "4a3dc851b3b31e7b75a23f645d1ba4a2137579a55f5fa4edbb17a3e2a6254044",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.2/lua-language-server-3.19.2-win32-x64.zip",
            sha256: "4a3dc851b3b31e7b75a23f645d1ba4a2137579a55f5fa4edbb17a3e2a6254044",
            format: Format::FlatZip,
        },
    ],
};

/// zls 0.17.0, statically linked (so the Linux builds also serve musl), with native Arm64 builds.
/// zls only fully supports the Zig release with the same version (Zig 0.17).
pub const ZLS: Prebuilt = Prebuilt {
    version: "0.17.0",
    binary: if cfg!(windows) { "zls.exe" } else { "zls" },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-aarch64-macos.tar.xz",
            sha256: "2e451358b4f7e2d4b1fccb65db177dbb321c5a98e95f67e09aa72d6ecfb39d20",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-x86_64-macos.tar.xz",
            sha256: "0801481ebf0027620db6729968c069401c7b80f376d35f9f91f480d72c393523",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-x86_64-linux.tar.xz",
            sha256: "dfa4514e1868803fdf2ae56832c88b9d400094d70ea6bb136b57bcc91af10258",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-aarch64-linux.tar.xz",
            sha256: "0d314f3cab30da770328e1b8c84ab89bb308e56dbc26a85ac82429ff02b44873",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-x86_64-linux.tar.xz",
            sha256: "dfa4514e1868803fdf2ae56832c88b9d400094d70ea6bb136b57bcc91af10258",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-aarch64-linux.tar.xz",
            sha256: "0d314f3cab30da770328e1b8c84ab89bb308e56dbc26a85ac82429ff02b44873",
            format: Format::FlatTarXz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-x86_64-windows.zip",
            sha256: "b0e557b13032322f530a818ea4eb899a51a2e738808397a8cf3868fd56b73972",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/zigtools/zls/releases/download/0.17.0/zls-aarch64-windows.zip",
            sha256: "98869d1d2e9532044a3bbb25be16a932041bdc2f422fe074cc499fd20d1b6f53",
            format: Format::FlatZip,
        },
    ],
};

/// marksman 2026-02-08: self-contained single executables (one universal macOS build, glibc and
/// musl Linux builds). Windows on Arm runs the x64 build under Windows 11's x64 emulation.
pub const MARKSMAN: Prebuilt = Prebuilt {
    version: "2026-02-08",
    binary: MARKSMAN_PROGRAM,
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-macos",
            sha256: "6a801c17b5ac0dba69787c5282b3b3bd416e66c96253fae098d311c6bbd1833b",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-macos",
            sha256: "6a801c17b5ac0dba69787c5282b3b3bd416e66c96253fae098d311c6bbd1833b",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-linux-x64",
            sha256: "be5098e8213219269c47fc0d916a66fa31ce0602ec967475c722260aabf26087",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-linux-arm64",
            sha256: "db8e124527f7f8048e3e6c91821b9c52ef173d92c01e47d221bf1337afd962fb",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-linux-musl-x64",
            sha256: "d33df4544bb1f9f1b93b862ea78375ca8c04cd467ed2bcee354d605fc483ceee",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman-linux-musl-arm64",
            sha256: "cd3b91b630042cc09b20505583203f875fbb4bf2fdf74dd6d87fddc3238d2798",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman.exe",
            sha256: "a6d05beb08ebe41b0a9f09c98a438540421436fa5531424c22e0bb1d22529705",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/artempyanykh/marksman/releases/download/2026-02-08/marksman.exe",
            sha256: "a6d05beb08ebe41b0a9f09c98a438540421436fa5531424c22e0bb1d22529705",
            format: Format::Binary(MARKSMAN_PROGRAM),
        },
    ],
};

const MARKSMAN_PROGRAM: &str = if cfg!(windows) {
    "marksman.exe"
} else {
    "marksman"
};

/// texlab 5.26.0. The glibc Linux builds need glibc 2.34+; x64 musl uses the Alpine build. There is
/// no arm64 musl build.
pub const TEXLAB: Prebuilt = Prebuilt {
    version: "v5.26.0",
    binary: if cfg!(windows) {
        "texlab.exe"
    } else {
        "texlab"
    },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-aarch64-macos.tar.gz",
            sha256: "af7972ffd230711ba04ada9b69cc32ce9111d9196ba69538062872faefdbee56",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-x86_64-macos.tar.gz",
            sha256: "6091611f756b28e1a57612b130c196df4b0bb6e22dde5cf5d890578513397daf",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-x86_64-linux.tar.gz",
            sha256: "8697bd5e479d4584b14b7eed5c320c80ec4e1d91ebefbb6801e6bf38e9971300",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-aarch64-linux.tar.gz",
            sha256: "a85cdfcd22454b8d8550f4b0f0620c45ab51760f302fac7a12bc18a890f70f8c",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-x86_64-alpine.tar.gz",
            sha256: "66ed15ef745076a2d50594a13badbb9e8d54dd4eda2e2bbcf2bf9f8d97d27896",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-x86_64-windows.zip",
            sha256: "cb028d44c3d2b85d36a2ed52d41a0ff43a341b1f04c500c56c4524c4eb72b316",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/latex-lsp/texlab/releases/download/v5.26.0/texlab-aarch64-windows.zip",
            sha256: "99b215e9a44169eb8d786c33484b963055e1c3dd40f68e14fcc47ae1c84e92c1",
            format: Format::FlatZip,
        },
    ],
};

/// Gleam 1.19.2 (`gleam lsp`). The Linux builds are static musl executables, so they serve glibc
/// systems too. Running Gleam projects also needs Erlang/OTP; the language server does not.
pub const GLEAM: Prebuilt = Prebuilt {
    version: "v1.19.2",
    binary: if cfg!(windows) { "gleam.exe" } else { "gleam" },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-aarch64-apple-darwin.tar.gz",
            sha256: "fa7c6113e162ab1d979f72e7dde3e907b87e4b30c518af178768e577d180324d",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-x86_64-apple-darwin.tar.gz",
            sha256: "c578192530507b868c4a6c8cb7ad5d2ab0830890257f41036f17c82853f19d05",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-x86_64-unknown-linux-musl.tar.gz",
            sha256: "2ba2afb66ca9f6dcc01a4a6e9169b6942963bad6483bec9571ddc078cfe6f41f",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-aarch64-unknown-linux-musl.tar.gz",
            sha256: "d1d1a9d53f6b317c0563a4806873c8ccace54291ead023373728af379402d4f1",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-x86_64-unknown-linux-musl.tar.gz",
            sha256: "2ba2afb66ca9f6dcc01a4a6e9169b6942963bad6483bec9571ddc078cfe6f41f",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-aarch64-unknown-linux-musl.tar.gz",
            sha256: "d1d1a9d53f6b317c0563a4806873c8ccace54291ead023373728af379402d4f1",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-x86_64-pc-windows-msvc.zip",
            sha256: "21744a7fb040f64142c1b45b7a0149bf2c46b4aa46b435abd35848f9821ce729",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/gleam-lang/gleam/releases/download/v1.19.2/gleam-v1.19.2-aarch64-pc-windows-msvc.zip",
            sha256: "f9bb658ab191bb0f85e21045dcef36c2900ce83be50aef84dcf2a88c88cd5e32",
            format: Format::FlatZip,
        },
    ],
};

/// helm-ls 0.5.5: single executables. The Linux builds link glibc, so there is no musl build;
/// Windows on Arm runs the x64 build under Windows 11's x64 emulation.
pub const HELM_LS: Prebuilt = Prebuilt {
    version: "v0.5.5",
    binary: HELM_LS_PROGRAM,
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_darwin_arm64",
            sha256: "eff31a57f802f1c6ad1b25eb48ffd7c387cee50dca3f21beb17330878318d158",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_darwin_amd64",
            sha256: "6c38c4796089f81f01112965bec3da06b33fb2002e9941df5e0d93778007cebb",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_linux_amd64",
            sha256: "b99a078b0dcc8b63aac5b4cc6c34248bee6c66933cfa7e2fc2ed98f5a667a0e4",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_linux_arm64",
            sha256: "655471f1850a4b7532edea948dc73f08476362a4c826b549b8e70e6d7b9ed0ea",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_windows_amd64.exe",
            sha256: "40c2ac3d87714d4ee187c8a6ae21f813c7208640e8a2ce7917c23ea9ee9a530a",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/mrjosh/helm-ls/releases/download/v0.5.5/helm_ls_windows_amd64.exe",
            sha256: "40c2ac3d87714d4ee187c8a6ae21f813c7208640e8a2ce7917c23ea9ee9a530a",
            format: Format::Binary(HELM_LS_PROGRAM),
        },
    ],
};

const HELM_LS_PROGRAM: &str = if cfg!(windows) {
    "helm_ls.exe"
} else {
    "helm_ls"
};

#[cfg(test)]
mod tests;
