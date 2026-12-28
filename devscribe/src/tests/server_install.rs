use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("devscribe-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn is_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, content) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, content.as_bytes()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

#[test]
fn only_the_expected_file_passes() {
    let download = Download {
        url: "https://example.com/abc.zip",
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    assert_eq!(download.verify(b"abc"), Ok(()));
    let err = download.verify(b"abd").unwrap_err();
    assert!(err.contains("not installed"), "{err}");
}

#[test]
fn every_download_has_a_fixed_version_and_a_hash() {
    for language in LspLanguage::ALL {
        let downloads: Vec<Download> = match spec_for(language).method {
            InstallMethod::GithubRelease { download, .. }
            | InstallMethod::TarGzDirectory { download, .. }
            | InstallMethod::ZipDirectory { download, .. } => vec![download],
            InstallMethod::Npm { packages } => {
                packages.iter().map(|p| Download { url: p.url, sha256: p.sha256 }).collect()
            }
            InstallMethod::Pip { requirements, .. } => {
                for line in requirements.lines() {
                    let (package, hash) = line.split_once(" --hash=sha256:").expect(line);
                    assert!(package.contains("=="), "{line}");
                    assert!(is_sha256(hash), "{line}");
                }
                Vec::new()
            }
            InstallMethod::Rustup | InstallMethod::Manual { .. } | InstallMethod::NpmLock(_) => Vec::new(),
        };
        for download in downloads {
            assert!(download.url.starts_with("https://"), "{}", download.url);
            assert!(!download.url.contains("latest"), "{}", download.url);
            assert!(is_sha256(download.sha256), "{}", download.url);
        }
    }
}

#[test]
fn every_bundled_package_is_pinned_with_a_hash() {
    for bundle in [&WEB_SERVERS, &SHELL_SERVERS] {
        let lock: serde_json::Value = serde_json::from_str(bundle.lock).unwrap();
        let wanted: serde_json::Value = serde_json::from_str(bundle.package).unwrap();
        let packages = lock["packages"].as_object().unwrap();
        assert_eq!(packages[""]["dependencies"], wanted["dependencies"]);
        for (name, package) in packages.iter().filter(|(name, _)| !name.is_empty()) {
            assert!(package["resolved"].as_str().unwrap().starts_with("https://registry.npmjs.org/"), "{name}");
            assert!(package["integrity"].as_str().unwrap().starts_with("sha512-"), "{name}");
        }
    }
}

#[test]
fn a_server_is_found_under_its_other_names() {
    let spec = spec_for(LspLanguage::Qml);
    assert_eq!(spec.find_name(|_| true), Some("qmlls6"));
    assert_eq!(spec.find_name(|name| name == "/usr/lib/qt6/bin/qmlls"), Some("/usr/lib/qt6/bin/qmlls"));
    assert_eq!(spec.find_name(|_| false), None);
}

#[test]
fn a_native_server_is_started_from_its_folder() {
    let lua = managed_binary_path(&spec_for(LspLanguage::Lua)).unwrap();
    assert!(lua.ends_with("servers/lua-language-server/bin/lua-language-server"), "{}", lua.display());
    // This one is started by lsp.rs, from the folder.
    assert!(managed_binary_path(&spec_for(LspLanguage::Java)).unwrap().ends_with("servers/jdtls"));
}

#[test]
fn unpacking_replaces_an_older_version() {
    let dir = TempDir::new("replace");
    let dest = dir.0.join("server");
    unpack_into_place(&tar_gz(&[("bin/run", "1"), ("plugins/old.jar", "")]), &dest, "bin/run", unpack_tar_gz).unwrap();
    unpack_into_place(&tar_gz(&[("bin/run", "2"), ("plugins/new.jar", "")]), &dest, "bin/run", unpack_tar_gz).unwrap();

    assert_eq!(std::fs::read_to_string(dest.join("bin/run")).unwrap(), "2");
    assert!(dest.join("plugins/new.jar").exists());
    assert!(!dest.join("plugins/old.jar").exists());
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1, "nothing else is left behind");
}

#[test]
fn a_failed_unpack_keeps_the_installed_version() {
    let dir = TempDir::new("failed");
    let dest = dir.0.join("server");
    unpack_into_place(&tar_gz(&[("bin/run", "1")]), &dest, "bin/run", unpack_tar_gz).unwrap();

    assert!(unpack_into_place(b"not an archive", &dest, "bin/run", unpack_tar_gz).is_err());
    assert!(unpack_into_place(&tar_gz(&[("readme", "")]), &dest, "bin/run", unpack_tar_gz).is_err(), "no binary in it");

    assert_eq!(std::fs::read_to_string(dest.join("bin/run")).unwrap(), "1");
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
}

/// Downloads a few hundred MB and needs npm and python3. Installs into
/// `XDG_DATA_HOME`, which must be set so it can't touch the real one:
/// `XDG_DATA_HOME=$(mktemp -d) cargo test -p devscribe -- --ignored pinned_servers_install`
#[test]
#[ignore = "downloads the real servers"]
fn pinned_servers_install() {
    assert!(std::env::var_os("XDG_DATA_HOME").is_some(), "set XDG_DATA_HOME to a temporary folder");
    for language in [LspLanguage::Java, LspLanguage::Python, LspLanguage::TypeScript, LspLanguage::Cpp, LspLanguage::Kotlin, LspLanguage::Html, LspLanguage::Eslint, LspLanguage::Tailwind, LspLanguage::Emmet, LspLanguage::Lua, LspLanguage::Shell] {
        let spec = spec_for(language);
        install(&spec).unwrap_or_else(|err| panic!("{}: {err}", spec.binary_name));
        let binary = managed_binary_path(&spec).unwrap();
        assert!(binary.exists(), "{}", binary.display());
    }
}
