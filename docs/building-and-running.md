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
- There is no CI configuration in this repo yet; the above commands are also what you'd wire into one.

## Releasing

Releases are built by [`.github/workflows/release.yml`](../.github/workflows/release.yml) when a version tag is pushed:

1. Bump `[workspace.package] version` in `Cargo.toml` (and the README badge), run `cargo build` so `Cargo.lock` picks it up, and commit.
2. Tag the commit with the same version and push the tag:

   ```sh
   git tag v1.2.11
   git push origin v1.2.11
   ```

The workflow fails early if the tag and `Cargo.toml` disagree. It builds Linux x86_64, macOS (Apple silicon and Intel) and Windows x64 archives, then publishes a GitHub release with notes generated from the merged pull requests and a `SHA256SUMS.txt`. Running the workflow by hand from the Actions tab builds the archives as downloadable artifacts without publishing a release.

The Linux archive includes `install.sh`, which installs the binary to `~/.local/bin` with a menu entry and icon (`--uninstall` removes them). Packaging files live in `packaging/linux/`.
