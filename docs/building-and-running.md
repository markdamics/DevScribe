# Building and running DevScribe

DevScribe is a Rust workspace with two crates:

- `devscribe-core` — library crate: text buffer, syntax highlighting, git diffing, search, and LSP client logic.
- `devscribe` — binary crate: the `iced`-based desktop UI, built on top of `devscribe-core`.

## Prerequisites

- `rustc`/`cargo` 1.96.

## Build

From the repo root (workspace):

```sh
cargo build            # debug build
cargo build --release  # optimized build
```

This builds both workspace members. Build artifacts land in `target/debug` or `target/release`.

## Run

```sh
cargo run -p devscribe            # debug
cargo run -p devscribe --release  # release
```

`devscribe` is the only binary in the workspace, so `cargo run` (without `-p`) also works from the repo root.

## Notes

- Fonts and icons are bundled under `devscribe/assets/` and embedded via `include_bytes!`/`iced` font loading — no separate asset install step.
- Errors are logged to `~/.local/state/devscribe/logs/`, one file per run that had any; the newest 10 are kept. "Open Log" in the command palette opens the latest one.

## Checks

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs these on every push and pull request:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings   # with Rust 1.96.0
cargo audit                                                      # cargo install cargo-audit
```

## Language server downloads

The versions DevScribe installs are fixed in `devscribe/src/server_install.rs`, each with its SHA-256. A file that doesn't match is not installed. After changing a version and its hash, check that it installs (a few hundred MB, needs npm and python3):

```sh
XDG_DATA_HOME=$(mktemp -d) cargo test -p devscribe -- --ignored pinned_servers_install
```

## Releasing

Releases are built by [`.github/workflows/release.yml`](../.github/workflows/release.yml) when a version tag is pushed:

1. Bump `[workspace.package] version` in `Cargo.toml` (and the README badge), run `cargo build` so `Cargo.lock` picks it up, and commit.
2. Tag the commit with the same version and push the tag:

   ```sh
   git tag v1.2.11
   git push origin v1.2.11
   ```

The workflow fails early if the tag and `Cargo.toml` disagree. It builds one Linux x86_64 binary on Ubuntu 22.04 (glibc 2.35) and packages it as a `.tar.gz`, an AppImage, a `.deb`, an `.rpm` and an Arch `.pkg.tar.zst`. The `.deb`, `.rpm` and Arch packages come from [`packaging/linux/nfpm.yaml`](../packaging/linux/nfpm.yaml). Each package is then installed and run (`devscribe --version`) in Ubuntu 22.04/24.04, Debian 12, Fedora, openSUSE Tumbleweed and Arch containers. The release also runs the [checks](#checks) above. Only when all of that passes does it publish a GitHub release, with notes generated from the merged pull requests and a `SHA256SUMS.txt`. Running the workflow by hand from the Actions tab builds and tests the packages as downloadable artifacts without publishing a release. macOS and Windows aren't built for now.

The Linux archive includes `install.sh`, which installs the binary to `~/.local/bin` with a menu entry and icon (`--uninstall` removes them). Packaging files live in `packaging/linux/`.
