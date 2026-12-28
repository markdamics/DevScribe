//! Auto-install of LSP server binaries. Each `LspLanguage` maps to a
//! `ServerSpec` that describes where to find and how to install its server.
//! All blocking work (subprocess spawning, HTTP downloads) runs on a
//! background OS thread via `iced_runtime::task::blocking` — never the UI
//! thread.
//!
//! Resolution order in `resolve_binary`:
//! 1. System PATH — user's own install always wins.
//! 2. DevScribe-managed dir (under `~/.local/share/devscribe/`), or rustup's
//!    own `~/.cargo/bin` for rust-analyzer specifically.
//!
//! Managed install locations vary by method to avoid root-permission issues:
//! - Pip    → `venvs/<package>/bin/<binary>` (dedicated venv, avoids PEP 668)
//! - Npm    → `servers/npm/bin/<binary>`     (`--prefix`, avoids /usr/lib)
//! - Rustup → `~/.cargo/bin/<binary>` (rustup's own, not DevScribe-managed)
//! - Download → `servers/<binary>`
//!
//! Everything DevScribe downloads is a fixed version, checked against the
//! SHA-256 written down here before any of it is unpacked or run. To move to
//! a newer version, change the URL and the hash together, then run
//! `cargo test -p devscribe -- --ignored pinned_servers_install`. Rustup is
//! the exception: it verifies its own downloads.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use devscribe_core::lsp::LspLanguage;
use sha2::{Digest, Sha256};

/// A file to download, and what it must contain.
pub struct Download {
    pub url: &'static str,
    /// Lowercase hex.
    pub sha256: &'static str,
}

impl Download {
    fn fetch(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        ureq::get(self.url)
            .call()
            .map_err(|e| format!("download failed: {e}"))?
            .into_body()
            .as_reader()
            .read_to_end(&mut bytes)
            .map_err(|e| format!("download read error: {e}"))?;
        self.verify(&bytes)?;
        Ok(bytes)
    }

    fn verify(&self, bytes: &[u8]) -> Result<(), String> {
        let actual = format!("{:x}", Sha256::digest(bytes));
        if actual == self.sha256 {
            return Ok(());
        }
        Err(format!(
            "{} isn't the file DevScribe expects, so it was not installed (SHA-256 {actual}, expected {})",
            self.url, self.sha256
        ))
    }

    fn file_name(&self) -> &'static str {
        self.url.rsplit('/').next().unwrap_or(self.url)
    }
}

/// How a server gets installed when it isn't already available.
pub enum InstallMethod {
    /// Create a dedicated Python venv named after `package` and install
    /// `requirements` into it: pip's own format, every package (dependencies
    /// included) with its version and hash.
    Pip { package: &'static str, requirements: &'static str },
    /// Run `npm install --prefix <managed_dir>` (avoids needing root for
    /// `-g`) on these package tarballs. They must have no dependencies, as
    /// npm would fetch those unpinned.
    Npm { packages: &'static [Download] },
    /// Servers with dependencies. `npm ci` installs exactly what the bundle's
    /// `package-lock.json` lists and checks each package against its hash
    /// there; `--ignore-scripts` keeps them from running anything. One
    /// install has all of the bundle's servers.
    NpmLock(&'static NpmBundle),
    /// Download a zip from a GitHub release and take the one binary out of
    /// it. Linux x86_64 only.
    GithubRelease {
        download: Download,
        /// Path inside the archive where the binary lives.
        binary_in_archive: &'static str,
    },
    /// Installs via `rustup component add rust-analyzer`. Rustup places a
    /// proxy binary for the active toolchain at `~/.cargo/bin/rust-analyzer`,
    /// which is typically already on PATH — so `resolve_binary`'s PATH check
    /// finds it right after install without needing a managed copy, though
    /// `managed_binary_path` also points there directly as a fallback for a
    /// `~/.cargo/bin`-less PATH.
    Rustup,
    /// Download a `.tar.gz` and unpack the entire archive into a managed
    /// subdirectory. `binary_relative` is the path to the executable within
    /// the unpacked tree (e.g. `"bin/jdtls"`).
    TarGzDirectory {
        download: Download,
        binary_relative: &'static str,
        /// The executable is a program for Linux x86_64, to be run directly.
        /// Otherwise `lsp.rs` gets the folder and starts what's in it.
        native: bool,
    },
    /// Download a `.zip` and unpack the entire archive into a managed
    /// subdirectory — same shape as `TarGzDirectory` but for servers
    /// (e.g. kotlin-language-server) whose release asset is a zip. Unlike
    /// `TarGzDirectory`, `managed_binary_path` points straight at
    /// `binary_relative` inside that directory rather than the directory
    /// itself, since there's no jdtls-style special launch command to build
    /// — the unpacked script can be spawned directly.
    ZipDirectory {
        download: Download,
        binary_relative: &'static str,
    },
    /// No automatic install — the server ships as part of a larger toolchain
    /// install this app doesn't manage (e.g. sourcekit-lsp comes with the
    /// Swift toolchain). `resolve_binary` only ever finds this on PATH;
    /// `install` fails with `instructions` so the user knows what to do.
    Manual { instructions: &'static str },
}

pub struct ServerSpec {
    /// Bare binary name used for PATH lookup (e.g. `"clangd"`).
    pub binary_name: &'static str,
    /// What else it's called, or full paths where it can be, tried in order.
    pub other_names: &'static [&'static str],
    pub method: InstallMethod,
}

impl ServerSpec {
    fn find_name(&self, exists: impl Fn(&str) -> bool) -> Option<&'static str> {
        std::iter::once(&self.binary_name).chain(self.other_names).copied().find(|name| exists(name))
    }
}

/// npm packages installed together, from `assets/<name>-servers`.
pub struct NpmBundle {
    name: &'static str,
    package: &'static str,
    lock: &'static str,
}

static WEB_SERVERS: NpmBundle = NpmBundle {
    name: "web",
    package: include_str!("../assets/web-servers/package.json"),
    lock: include_str!("../assets/web-servers/package-lock.json"),
};
static SHELL_SERVERS: NpmBundle = NpmBundle {
    name: "shell",
    package: include_str!("../assets/shell-servers/package.json"),
    lock: include_str!("../assets/shell-servers/package-lock.json"),
};

impl NpmBundle {
    /// Named after the lock file, so a DevScribe with newer servers installs
    /// them instead of finding the old ones.
    fn dir(&self) -> Option<PathBuf> {
        let hash = format!("{:x}", Sha256::digest(self.lock));
        Some(dirs::data_dir()?.join("devscribe").join("servers").join(format!("{}-{}", self.name, &hash[..12])))
    }
}

pub fn spec_for(language: LspLanguage) -> ServerSpec {
    match language {
        LspLanguage::Rust => ServerSpec {
            binary_name: "rust-analyzer",
            other_names: &[],
            method: InstallMethod::Rustup,
        },
        LspLanguage::Java => ServerSpec {
            binary_name: "jdtls",
            other_names: &[],
            // A milestone: unlike the snapshots, these stay available. The
            // hash is also published next to the archive (`.sha256`).
            // The archive extracts flat (no top-level wrapper dir) so bin/jdtls
            // is directly inside the unpack destination.
            method: InstallMethod::TarGzDirectory {
                download: Download {
                    url: "https://download.eclipse.org/jdtls/milestones/1.64.0/jdt-language-server-1.64.0-202612071418.tar.gz",
                    sha256: "3621cbc4649c676873676bfde8bcf07bf3ed08da19e04bd98ab8aff5debdf6fd",
                },
                binary_relative: "bin/jdtls",
                native: false,
            },
        },
        LspLanguage::Python => ServerSpec {
            binary_name: "pyright-langserver",
            other_names: &[],
            method: InstallMethod::Pip {
                package: "pyright",
                requirements: "\
pyright==1.1.414 --hash=sha256:2a6b4b3298c9eec174c5ed83bd338de6eee82df2992f3e1930e6199d381be36f
nodeenv==1.12.0 --hash=sha256:80644d65c10cc2be12e3e4b54b3367ff288c7ad24ae75c2dcc65454fc7449d4d
typing-extensions==4.16.0 --hash=sha256:481caa481374e813c1b176ada14e97f1f67a4539ce9cfeb3f350d78d6370c2e8
",
            },
        },
        LspLanguage::JavaScript | LspLanguage::TypeScript => ServerSpec {
            binary_name: "typescript-language-server",
            other_names: &[],
            method: InstallMethod::Npm {
                packages: &[
                    Download {
                        url: "https://registry.npmjs.org/typescript-language-server/-/typescript-language-server-6.1.0.tgz",
                        sha256: "7e32f3958f4ce9f6e5d7169dd091602456896d2768a62a32b5abc62ea51767b0",
                    },
                    // typescript@7+ (Go rewrite) has no tsserver.js — stay
                    // on 5.x, which typescript-language-server requires.
                    Download {
                        url: "https://registry.npmjs.org/typescript/-/typescript-5.9.3.tgz",
                        sha256: "10e108c9cf7d5f2879053dff18515fb405abf2ccef63eaaf017d9c571687a1d3",
                    },
                ],
            },
        },
        LspLanguage::Cpp => ServerSpec {
            binary_name: "clangd",
            other_names: &[],
            method: InstallMethod::GithubRelease {
                download: Download {
                    url: "https://github.com/clangd/clangd/releases/download/18.1.3/clangd-linux-18.1.3.zip",
                    sha256: "775f6ac798d9c599258e3f4fa14d0af908b1801d38250e72a18fb907b28a1be6",
                },
                binary_in_archive: "clangd_18.1.3/bin/clangd",
            },
        },
        LspLanguage::Kotlin => ServerSpec {
            binary_name: "kotlin-language-server",
            other_names: &[],
            // Asset is always `server.zip` (no per-platform or per-version
            // name changes); unpacks to a top-level `server/` dir.
            method: InstallMethod::ZipDirectory {
                download: Download {
                    url: "https://github.com/fwcd/kotlin-language-server/releases/download/1.3.13/server.zip",
                    sha256: "4fe7d71d087b307c7869036171bd9d8c6a4284cd7c25b89098b0a24eb2d9b6d2",
                },
                binary_relative: "server/bin/kotlin-language-server",
            },
        },
        LspLanguage::Swift => ServerSpec {
            binary_name: "sourcekit-lsp",
            other_names: &[],
            // sourcekit-lsp ships inside the Swift toolchain (swift.org
            // install, swiftly, or Xcode on macOS) rather than as a
            // standalone release — nothing sensible for this app to
            // download and manage on its own.
            method: InstallMethod::Manual {
                instructions: "sourcekit-lsp not found — install the Swift toolchain \
                    from https://swift.org/install (or Xcode on macOS) so it's on PATH",
            },
        },
        LspLanguage::Html
        | LspLanguage::Css
        | LspLanguage::Json
        | LspLanguage::Eslint
        | LspLanguage::Tailwind
        | LspLanguage::Emmet => ServerSpec { binary_name: language.command(), other_names: &[], method: InstallMethod::NpmLock(&WEB_SERVERS) },
        LspLanguage::Shell => ServerSpec { binary_name: language.command(), other_names: &[], method: InstallMethod::NpmLock(&SHELL_SERVERS) },
        LspLanguage::Qml => ServerSpec {
            // Distributions with Qt 5 too add the 6, and some keep Qt's tools
            // off PATH.
            binary_name: "qmlls6",
            other_names: &["qmlls", "/usr/lib64/qt6/bin/qmlls", "/usr/lib/qt6/bin/qmlls"],
            // It has to be the version of the Qt that's installed.
            method: InstallMethod::Manual {
                instructions: "qmlls not found — install Qt's QML tools (qt6-declarative-tools on openSUSE, \
                    qt6-declarative on Arch, qt6-qtdeclarative-devel on Fedora)",
            },
        },
        LspLanguage::Lua => ServerSpec {
            binary_name: "lua-language-server",
            other_names: &[],
            method: InstallMethod::TarGzDirectory {
                download: Download {
                    url: "https://github.com/LuaLS/lua-language-server/releases/download/3.19.4/lua-language-server-3.19.4-linux-x64.tar.gz",
                    sha256: "a43117ea088ff99c5b312e57c2d491d5fe4d31c9014550778d95aee1e356a558",
                },
                binary_relative: "bin/lua-language-server",
                native: true,
            },
        },
    }
}

/// Returns the managed install path for `spec`, or `None` on platforms
/// without a data directory. Paths differ per install method:
/// - Pip    → `~/.local/share/devscribe/venvs/<package>/bin/<binary>`
/// - Npm    → `~/.local/share/devscribe/servers/npm/bin/<binary>`
/// - NpmLock → `~/.local/share/devscribe/servers/<bundle>-<hash>/node_modules/.bin/<binary>`
/// - Rustup → `~/.cargo/bin/<binary>` (rustup's own proxy location, not a
///   DevScribe-managed dir — there is nothing for us to manage, this is just
///   where to look for what rustup already installed)
/// - Download → `~/.local/share/devscribe/servers/<binary>`
pub fn managed_binary_path(spec: &ServerSpec) -> Option<PathBuf> {
    match &spec.method {
        InstallMethod::Pip { package, .. } => Some(
            dirs::data_dir()?
                .join("devscribe")
                .join("venvs")
                .join(package)
                .join("bin")
                .join(spec.binary_name),
        ),
        InstallMethod::Npm { .. } => Some(
            dirs::data_dir()?
                .join("devscribe")
                .join("servers")
                .join("npm")
                .join("bin")
                .join(spec.binary_name),
        ),
        InstallMethod::NpmLock(bundle) => Some(bundle.dir()?.join("node_modules").join(".bin").join(spec.binary_name)),
        InstallMethod::Rustup => Some(dirs::home_dir()?.join(".cargo").join("bin").join(spec.binary_name)),
        InstallMethod::TarGzDirectory { binary_relative, native: true, .. } => {
            Some(dirs::data_dir()?.join("devscribe").join("servers").join(spec.binary_name).join(binary_relative))
        }
        // The entire archive is extracted into this directory; lsp.rs receives
        // the directory path and builds the java -jar command from it.
        InstallMethod::TarGzDirectory { .. } => {
            Some(dirs::data_dir()?.join("devscribe").join("servers").join(spec.binary_name))
        }
        InstallMethod::GithubRelease { .. } => {
            Some(dirs::data_dir()?.join("devscribe").join("servers").join(spec.binary_name))
        }
        // Unlike `TarGzDirectory`, this points straight at the executable
        // inside the extracted tree — lsp.rs spawns it directly, no
        // jdtls-style command building needed.
        InstallMethod::ZipDirectory { binary_relative, .. } => Some(
            dirs::data_dir()?
                .join("devscribe")
                .join("servers")
                .join(spec.binary_name)
                .join(binary_relative),
        ),
        InstallMethod::Manual { .. } => None,
    }
}

/// Resolves the binary for `spec`: PATH first, then the managed dir.
/// Returns `None` when neither location has the binary.
pub fn resolve_binary(spec: &ServerSpec) -> Option<PathBuf> {
    // 1. System PATH — user's own install always wins.
    if let Some(name) = spec.find_name(which_binary) {
        return Some(PathBuf::from(name));
    }
    // 2. DevScribe-managed install location.
    let managed = managed_binary_path(spec)?;
    if managed.exists() {
        return Some(managed);
    }
    None
}

pub fn which_binary(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Installs the server described by `spec` into the managed dir. Blocking —
/// must be called from `iced_runtime::task::blocking`.
pub fn install(spec: &ServerSpec) -> Result<(), String> {
    match &spec.method {
        InstallMethod::Rustup => install_via_rustup(),
        InstallMethod::TarGzDirectory { native: true, .. } if !cfg!(all(target_os = "linux", target_arch = "x86_64")) => Err(format!(
            "DevScribe can't install {0} on this system. Install it with your package manager so that it's on your PATH",
            spec.binary_name
        )),
        InstallMethod::TarGzDirectory { download, binary_relative, .. } => {
            install_directory(spec, download, binary_relative, unpack_tar_gz)
        }
        InstallMethod::Pip { package, requirements } => install_via_pip(package, requirements),
        InstallMethod::Npm { packages } => install_via_npm(packages),
        InstallMethod::NpmLock(bundle) => install_bundle(bundle),
        InstallMethod::GithubRelease { download, binary_in_archive } => {
            install_binary_release(spec, download, binary_in_archive)
        }
        InstallMethod::ZipDirectory { download, binary_relative } => {
            install_directory(spec, download, binary_relative, unpack_zip)
        }
        InstallMethod::Manual { instructions } => Err(instructions.to_string()),
    }
}

/// Creates a dedicated Python venv and `pip install`s `requirements` into it.
/// `--require-hashes` makes pip refuse anything not listed there, and wheels
/// only, since building a source package would fetch unpinned build tools.
/// Avoids the PEP 668 "externally-managed-environment" error that blocks
/// `pip install --user` on modern distros (openSUSE, Ubuntu 23.04+, etc.).
fn install_via_pip(package: &str, requirements: &str) -> Result<(), String> {
    let python = find_on_path(&["python3", "python"]).ok_or_else(|| {
        "python3 not found — install Python first: https://python.org".to_string()
    })?;

    let venv_dir = dirs::data_dir()
        .ok_or_else(|| "no data directory available".to_string())?
        .join("devscribe")
        .join("venvs")
        .join(package);

    // Create the venv (idempotent — safe to call if it already exists).
    let out = Command::new(&python)
        .arg("-m")
        .arg("venv")
        .arg(&venv_dir)
        .output()
        .map_err(|e| format!("failed to run python -m venv: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "venv creation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    // Use the venv's own pip — no system-wide permissions needed.
    let venv_pip = venv_dir.join("bin").join("pip");
    let requirements_file = venv_dir.join("devscribe-requirements.txt");
    std::fs::write(&requirements_file, requirements)
        .map_err(|e| format!("cannot write the requirements file: {e}"))?;
    let out = Command::new(&venv_pip)
        .args(["install", "--require-hashes", "--only-binary", ":all:", "-r"])
        .arg(&requirements_file)
        .output()
        .map_err(|e| format!("failed to run venv pip: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// Installs rust-analyzer as a rustup component for the active toolchain.
/// Unlike the other methods, this doesn't unpack anything into a
/// DevScribe-managed directory — rustup owns the install and drops its own
/// proxy binary at `~/.cargo/bin/rust-analyzer` (see `managed_binary_path`),
/// which is why `resolve_binary`'s plain PATH check picks it up right after
/// this returns on any machine where `~/.cargo/bin` is on PATH, same as
/// `cargo`/`rustc` themselves.
fn install_via_rustup() -> Result<(), String> {
    let rustup = find_on_path(&["rustup"]).ok_or_else(|| {
        "rustup not found — install Rust via https://rustup.rs first".to_string()
    })?;

    let out = Command::new(&rustup)
        .args(["component", "add", "rust-analyzer"])
        .output()
        .map_err(|e| format!("failed to run rustup: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// Installs via `npm install --prefix <managed_dir>` to avoid the EACCES
/// error that `npm install -g` causes when `/usr/lib/node_modules` is
/// root-owned.
fn install_via_npm(packages: &[Download]) -> Result<(), String> {
    let npm = find_on_path(&["npm"]).ok_or_else(|| {
        "npm not found — install Node.js first: https://nodejs.org".to_string()
    })?;

    let prefix = dirs::data_dir()
        .ok_or_else(|| "no data directory available".to_string())?
        .join("devscribe")
        .join("servers")
        .join("npm");

    std::fs::create_dir_all(&prefix)
        .map_err(|e| format!("cannot create npm prefix dir: {e}"))?;

    // Downloaded and checked here, so npm only ever sees verified files.
    let downloads = prefix.join("downloads");
    std::fs::create_dir_all(&downloads)
        .map_err(|e| format!("cannot create download dir: {e}"))?;

    let mut cmd = Command::new(&npm);
    // -g installs binaries into <prefix>/bin/ (not node_modules/.bin/).
    // --prefix redirects the global root to our user-owned dir, no root needed.
    cmd.arg("install").arg("-g").arg("--prefix").arg(&prefix);
    for package in packages {
        let tarball = downloads.join(package.file_name());
        std::fs::write(&tarball, package.fetch()?)
            .map_err(|e| format!("write failed: {e}"))?;
        cmd.arg(tarball);
    }

    let out = cmd
        .output()
        .map_err(|e| format!("failed to run npm: {e}"))?;
    let _ = std::fs::remove_dir_all(&downloads);

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn install_bundle(bundle: &NpmBundle) -> Result<(), String> {
    // Opening an HTML file asks for several of them at once.
    static INSTALLING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INSTALLING.lock().unwrap_or_else(|e| e.into_inner());

    let dest = bundle.dir().ok_or_else(|| "no data directory available".to_string())?;
    if dest.exists() {
        return Ok(());
    }
    let npm = find_on_path(&["npm"]).ok_or_else(|| {
        "npm not found — install Node.js first: https://nodejs.org".to_string()
    })?;
    let partial = partial_path(&dest);
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial).map_err(|e| format!("cannot create install dir: {e}"))?;
    let installed = std::fs::write(partial.join("package.json"), bundle.package)
        .and_then(|()| std::fs::write(partial.join("package-lock.json"), bundle.lock))
        .and_then(|()| {
            Command::new(&npm).args(["ci", "--ignore-scripts", "--no-audit", "--no-fund"]).current_dir(&partial).output()
        })
        .map_err(|e| format!("failed to run npm: {e}"))
        .and_then(|out| {
            if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
        })
        .and_then(|()| std::fs::rename(&partial, &dest).map_err(|e| format!("cannot move into place: {e}")));
    if installed.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
        return installed;
    }
    // What an older DevScribe installed.
    let others = dest.parent().and_then(|servers| std::fs::read_dir(servers).ok()).into_iter().flatten().flatten();
    let prefix = format!("{}-", bundle.name);
    for other in others.filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix) && entry.path() != dest) {
        let _ = std::fs::remove_dir_all(other.path());
    }
    Ok(())
}

fn install_binary_release(
    spec: &ServerSpec,
    download: &Download,
    binary_in_archive: &str,
) -> Result<(), String> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err(format!(
            "DevScribe can't install {0} on this system. Install it with your package manager \
             (the package is often called clangd, clang-tools-extra or clang) so that {0} is on your PATH",
            spec.binary_name
        ));
    }
    let dest = managed_binary_path(spec)
        .ok_or_else(|| "no data directory available".to_string())?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create install dir: {e}"))?;
    }

    let bytes = download.fetch()?;
    let partial = partial_path(&dest);
    extract_from_zip(&bytes, binary_in_archive, &partial)?;
    make_executable(&partial)?;
    std::fs::rename(&partial, &dest).map_err(|e| format!("cannot move into place: {e}"))
}

/// Downloads an archive and unpacks its entire contents into
/// `<devscribe_data>/servers/<binary_name>/`, preserving the directory tree.
/// For servers like jdtls and kotlin-language-server, which need sibling
/// directories (plugins, config, jars) at known relative paths.
fn install_directory(
    spec: &ServerSpec,
    download: &Download,
    binary_relative: &str,
    unpack: fn(&[u8], &Path) -> Result<(), String>,
) -> Result<(), String> {
    let dest = dirs::data_dir()
        .ok_or_else(|| "no data directory available".to_string())?
        .join("devscribe")
        .join("servers")
        .join(spec.binary_name);

    let bytes = download.fetch()?;
    unpack_into_place(&bytes, &dest, binary_relative, unpack)
}

/// Unpacks next to `dest` and swaps it in at the end, so a failure halfway
/// never looks like an installed server, and files of an older version don't
/// mix with the new ones.
fn unpack_into_place(
    bytes: &[u8],
    dest: &Path,
    binary_relative: &str,
    unpack: fn(&[u8], &Path) -> Result<(), String>,
) -> Result<(), String> {
    let partial = partial_path(dest);
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial)
        .map_err(|e| format!("cannot create install dir: {e}"))?;

    let unpacked = unpack(bytes, &partial).and_then(|()| make_executable(&partial.join(binary_relative)));
    if let Err(err) = unpacked {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(err);
    }

    if dest.exists() {
        std::fs::remove_dir_all(dest)
            .map_err(|e| format!("cannot remove the old version: {e}"))?;
    }
    std::fs::rename(&partial, dest).map_err(|e| format!("cannot move into place: {e}"))
}

fn partial_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    dest.with_file_name(name)
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod failed: {e}"))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn unpack_tar_gz(bytes: &[u8], dest: &Path) -> Result<(), String> {
    tar::Archive::new(flate2::read::GzDecoder::new(bytes))
        .unpack(dest)
        .map_err(|e| format!("extract failed: {e}"))
}

fn unpack_zip(bytes: &[u8], dest: &Path) -> Result<(), String> {
    zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("zip open failed: {e}"))?
        .extract(dest)
        .map_err(|e| format!("extract failed: {e}"))
}

fn extract_from_zip(bytes: &[u8], path_in_archive: &str, dest: &Path) -> Result<(), String> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| format!("zip open failed: {e}"))?;

    let mut file = archive
        .by_name(path_in_archive)
        .map_err(|_| format!("'{path_in_archive}' not found in archive"))?;

    let mut out = std::fs::File::create(dest)
        .map_err(|e| format!("create failed: {e}"))?;
    std::io::copy(&mut file, &mut out)
        .map_err(|e| format!("extract failed: {e}"))?;

    Ok(())
}

fn find_on_path(names: &[&str]) -> Option<String> {
    for name in names {
        if which_binary(name) {
            return Some(name.to_string());
        }
    }
    None
}

#[cfg(test)]
#[path = "tests/server_install.rs"]
mod tests;
