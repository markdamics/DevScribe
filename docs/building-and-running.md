# Building and running DevScribe

DevScribe is a Rust workspace with three crates:

- `devscribe-core` — library crate: text buffer, syntax highlighting, git diffing, search, and LSP client logic.
- `devscribe` — the code editor, and the `iced`-based UI and state that both apps share (as a library), built on top of `devscribe-core`.
- `devscribe-notes` — the DevScribe Notes app: a small binary on top of the `devscribe` library.

## Prerequisites

- `rustc`/`cargo` 1.96.

## Build

From the repo root (workspace):

```sh
cargo build --workspace            # debug build
cargo build --workspace --release  # optimized build
```

This builds both apps. Without `--workspace`, only the code editor is built. Build artifacts land in `target/debug` or `target/release`.

## Run

```sh
cargo run -p devscribe                  # the code editor, debug
cargo run -p devscribe --release        # release
cargo run -p devscribe-notes            # DevScribe Notes
```

`cargo run` (without `-p`) starts the code editor. An app looks for the other one next to its own executable, then on the `PATH`, and hides the buttons for it if it isn't there. Build both to try those.

## Notes

- Fonts and icons are bundled under `devscribe/assets/` and embedded via `include_bytes!`/`iced` font loading — no separate asset install step.
- Errors are logged to `~/.local/state/devscribe/logs/`, one file per run that had any; the newest 10 are kept. "Open Log" in the command palette opens the latest one.

## Checks

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs these on every push and pull request:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --features devscribe/demo --locked -- -D warnings   # with Rust 1.96.0
cargo audit                                                                                # cargo install cargo-audit
```

## README screenshots

```sh
cargo run -p devscribe --features demo --example screenshots                     # all of them, into docs/
cargo run -p devscribe --features demo --example screenshots -- search settings  # only these
```

This draws both apps offscreen, so no window opens and your own settings aren't used. It needs a GPU or a software Vulkan driver. `--scale` sets the pixel density (1.5 by default) and `--out` another folder.

The images show the sample project and notes in `devscribe/demo/`. `demo/changes/` is copied over the project after its commit, as uncommitted changes. To add a screenshot, add a `Scene` to `devscribe/src/demo.rs`: it lists the messages to send before the picture is taken.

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

Packages for a distro repository should be built with `DEVSCRIBE_REPO_INSTALL=1` set. The update notice then says to update with the package manager. Inside Flatpak the update check is off.

The workflow fails early if the tag and `Cargo.toml` disagree. It builds the two Linux binaries for x86_64 and ARM64, each on its own Ubuntu 22.04 runner (glibc 2.35), and packages each app separately as a `.tar.gz`, an AppImage, a `.deb`, an `.rpm` and an Arch `.pkg.tar.zst`. The `.deb`, `.rpm` and Arch packages come from [`packaging/linux/nfpm.yaml`](../packaging/linux/nfpm.yaml) and [`nfpm-notes.yaml`](../packaging/linux/nfpm-notes.yaml). Each app is then installed and run on its own (`--version`), and then together with the other one, in Ubuntu 22.04/24.04, Debian 12, Fedora, openSUSE Tumbleweed and Arch containers (on ARM64 all but Arch, which has no official ARM image). The release also runs the [checks](#checks) above. Only when all of that passes does it publish a GitHub release, with notes generated from the merged pull requests and a `SHA256SUMS.txt`. Running the workflow by hand from the Actions tab builds and tests the packages as downloadable artifacts without publishing a release. macOS and Windows aren't built for now.

Each Linux archive includes `install.sh`, which installs its app to `~/.local/bin` with a menu entry and icon. Packaging files live in `packaging/linux/`.

### openSUSE repository

`packaging/opensuse/` holds the package for the [Open Build Service](https://build.opensuse.org) (OBS). It builds both apps from source, for Tumbleweed and Leap 16.0. OBS builds have no network, so the source and all crates are uploaded with it.

First time only, with an openSUSE account (replace `<user>`):

```sh
sudo zypper install osc obs-service-cargo obs-service-download_files
osc checkout home:<user>
cd home:<user>
osc mkpac devscribe
```

In the project's settings on the website, add the Tumbleweed and Leap 16.0 repositories with `x86_64` and `aarch64`.

For each release, after GitHub has published it:

1. In `packaging/opensuse/`, set `Version` in `devscribe.spec` and add an entry at the top of `devscribe.changes`.
2. In the `devscribe` folder of the OBS checkout, delete the old `devscribe-*.tar.gz`, copy in everything from `packaging/opensuse/` (`_service` and `_constraints` too) and run:

   ```sh
   osc service manualrun   # downloads the source, makes vendor.tar.zst
   osc build openSUSE_Tumbleweed x86_64
   osc addremove
   osc commit
   ```

3. `osc results` shows how the builds are going.
