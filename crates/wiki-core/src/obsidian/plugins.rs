//! Staged plugin data, bundled code and pinned downloads.
//!
//! Both kinds of managed release use the same publication and rollback.
//! Failure to fetch, verify or stage a download only warns. Once publication
//! starts, any failure stops setup.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fmt;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use sha2::Digest as _;
use sha2::Sha256;
use tempfile::TempDir;
use wiki_pytext::path;
use wiki_pytext::text;

use crate::asset;
use crate::child;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::FileId;
use crate::obsidian;
use crate::obsidian::ConfigError;
use crate::obsidian::OFFLINE_MODE;
use crate::path_error::IoResultExt as _;
use crate::path_error::PathError;

const CODE: &str = "main.js";
const MANIFEST: &str = "manifest.json";

/// Managed plugins publish their code first, then its manifest.
pub(super) const RELEASE_FILES: [&str; 2] = [CODE, MANIFEST];
pub(super) const BUNDLED: &[&str] = &["wiki-root-links"];

/// Upstream can replace a release asset. Trust the pinned SHA-256 digest.
pub(super) const PINNED: &[Pinned] = &[Pinned {
    id: "obsidian-front-matter-title-plugin",
    url: "https://github.com/snezhig/obsidian-front-matter-title/releases/download/4.1.0/{asset}",
    code_sha256: "56c4a50a9536a42144902a9e0ba8250db768f6ed92592ab85ae8e98ec3335393",
    manifest_sha256: "d6df75d19bb005e9b4b05b7f5edc175070420dd85fab11950b9e39f5aebe4648",
}];

/// Curl applies the same timeout to connecting and to a stalled transfer.
const TIMEOUT_SECONDS: &str = "10";
const MIN_BYTES_PER_SECOND: &str = "1";

/// The warning shows a short prefix. Verification uses the whole digest.
const DIGEST_PREFIX_CHARS: usize = 16;

pub(super) struct Pinned {
    pub(super) id: &'static str,
    url: &'static str,
    code_sha256: &'static str,
    manifest_sha256: &'static str,
}

pub(super) fn pinned(name: &OsStr) -> Option<&'static Pinned> {
    PINNED.iter().find(|plugin| OsStr::new(plugin.id) == name)
}

/// Copies each staged plugin before downloading its pinned release, if any.
pub(super) fn install_staged(
    root: &Path,
    staged: &Path,
    plugins: &Path,
    offline: bool,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Result<Vec<String>, ConfigError> {
    let mut warnings = Vec::new();
    if !staged.is_dir() {
        return Ok(warnings);
    }
    for name in obsidian::sorted_names(staged)? {
        let source = staged.join(&name);
        if !source.is_dir() {
            continue;
        }
        let target = plugins.join(&name);
        let pinned = pinned(&name);
        // Only bundled code or a verified download may replace a release.
        let bundled = BUNDLED.iter().any(|id| OsStr::new(id) == name.as_os_str());
        let reserved: &[&str] = if bundled || pinned.is_some() {
            &RELEASE_FILES
        } else {
            &[]
        };
        copy_tree(root, &source, &target, reserved, context)?;

        let Some(pinned) = pinned else {
            continue;
        };
        if offline {
            warnings.push(format!(
                "Skipped {} download ({OFFLINE_MODE}). Re-run `wiki config` online to \
                finish setup.",
                pinned.id
            ));
        } else if let Some(warning) = download(pinned, &target, env, context)? {
            warnings.push(warning);
        }
    }
    Ok(warnings)
}

/// Reserved asset names apply only at a managed plugin's root.
fn copy_tree(
    root: &Path,
    source: &Path,
    target: &Path,
    reserved: &[&str],
    context: Context<'_>,
) -> Result<(), ConfigError> {
    filesystem::make_folders(target)?;
    for name in obsidian::sorted_names(source)? {
        if reserved
            .iter()
            .any(|asset| name.as_bytes().eq_ignore_ascii_case(asset.as_bytes()))
        {
            continue;
        }
        let from = source.join(&name);
        let to = target.join(&name);
        if from.is_dir() {
            copy_tree(root, &from, &to, &[], context)?;
        } else {
            let bytes = obsidian::read_regular(root, &from)?;
            filesystem::write_atomic(&to, &bytes, context)?;
        }
    }
    Ok(())
}

pub(super) fn install_bundled(plugins: &Path, context: Context<'_>) -> Result<(), ConfigError> {
    for &id in BUNDLED {
        let target = plugins.join(id);
        filesystem::make_folders(&target)?;
        let [code, manifest] = RELEASE_FILES.map(|name| {
            let path = format!("{id}/{name}");
            let file = asset::PLUGINS
                .get_file(&path)
                .expect("each bundled plugin should hold its assets");
            filesystem::write_staged(&target.join(name), file.contents())
        });
        publish_assets(&target.join(CODE), code?, manifest?, context)?;
    }
    Ok(())
}

/// Verifies both files before staging either, so a failed fetch or a digest
/// mismatch leaves the installed release intact.
fn download(
    pinned: &Pinned,
    target: &Path,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Result<Option<String>, ConfigError> {
    let id = pinned.id;
    let assets = [
        (CODE, pinned.code_sha256),
        (MANIFEST, pinned.manifest_sha256),
    ];
    let mut fetched = assets.map(|(name, _)| (target.join(name), Vec::new()));
    for ((name, expected), (_, asset)) in assets.into_iter().zip(&mut fetched) {
        let url = pinned.url.replace("{asset}", name);
        let bytes = match fetch(&url, env, context)? {
            Ok(bytes) => bytes,
            Err(reason) => return Ok(Some(download_warning(id, reason))),
        };
        let mut digest = String::with_capacity(expected.len());
        for byte in Sha256::digest(&bytes) {
            write!(digest, "{byte:02x}").expect("writing to a string cannot fail");
        }
        if digest != expected {
            return Ok(Some(format!(
                "Refused {id}: {name} digest {}... does not match the pinned release. The \
                published asset changed since it was pinned -- verify upstream before re-pinning.",
                &digest[..DIGEST_PREFIX_CHARS]
            )));
        }
        *asset = bytes;
    }
    install_assets(id, &fetched, context)
}

fn download_warning(id: &str, reason: impl fmt::Display) -> String {
    format!("Could not download {id} ({reason}). Re-run `wiki config` to finish setup.")
}

/// Returns curl's output or the failure to report as a warning. An interrupt
/// must propagate to the caller even when curl failed.
fn fetch(
    url: &str,
    env: &[(OsString, OsString)],
    context: Context<'_>,
) -> Result<Result<Vec<u8>, String>, Interrupted> {
    // `--disable` first keeps curl from reading a config file of the user's,
    // whose options could write the asset elsewhere or change its bytes.
    let args = [
        "--disable",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--connect-timeout",
        TIMEOUT_SECONDS,
        "--speed-limit",
        MIN_BYTES_PER_SECOND,
        "--speed-time",
        TIMEOUT_SECONDS,
        "--",
        url,
    ];
    match child::run("curl", &args, env, None, context) {
        Ok(finished) if finished.status.success() => Ok(Ok(finished.stdout)),
        Ok(finished) => {
            let stderr = String::from_utf8_lossy(&finished.stderr);
            Ok(Err(text::strip(&stderr).to_owned()))
        }
        Err(RunChildError::Interrupted(interrupted)) => Err(interrupted),
        Err(error) => Ok(Err(error.to_string())),
    }
}

fn install_assets(
    id: &str,
    fetched: &[(PathBuf, Vec<u8>); RELEASE_FILES.len()],
    context: Context<'_>,
) -> Result<Option<String>, ConfigError> {
    let [(code_path, code), (manifest_path, manifest)] = fetched;
    let staged = filesystem::write_staged(code_path, code).and_then(|code| {
        let manifest = filesystem::write_staged(manifest_path, manifest)?;
        Ok((code, manifest))
    });
    let (code, manifest) = match staged {
        Ok(files) => files,
        Err(error) => return Ok(Some(download_warning(id, error))),
    };
    publish_assets(code_path, code, manifest, context)?;
    Ok(None)
}

/// Restores the code if publishing the manifest fails or is interrupted.
/// Each rename is atomic. A reader between renames or a process crash can
/// still see a mixed pair.
fn publish_assets(
    path: &Path,
    code: filesystem::Staged,
    manifest: filesystem::Staged,
    context: Context<'_>,
) -> Result<(), ConfigError> {
    let previous = backup_code(path)?;
    let identity = code.identity()?;
    code.replace(context)?;
    if let Err(error) = manifest.replace(context) {
        restore_code(path, identity, previous)?;
        return Err(error.into());
    }
    Ok(())
}

fn backup_code(path: &Path) -> Result<Option<TempDir>, PathError> {
    let entry = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result.with_path(path)?,
    };
    let parent = path.parent().expect("a plugin should live in a folder");
    let folder = tempfile::Builder::new()
        .prefix(".wiki-")
        .tempdir_in(parent)
        .with_path(parent)?;
    let backup = folder.path().join(CODE);

    // Preserve the link itself. On a volume without hard links, copy a
    // regular file but never try reading a special file.
    if entry.is_symlink() {
        let target = fs::read_link(path).with_path(path)?;
        unix::fs::symlink(target, &backup).with_path(&backup)?;
    } else if let Err(error) = fs::hard_link(path, &backup) {
        if !entry.is_file() {
            return Err(error).with_path(path);
        }
        fs::copy(path, &backup).with_path(path)?;
    }
    Ok(Some(folder))
}

/// Rolls back only this run's replacement. Another installer may already
/// have published its own code and manifest at the same names.
fn restore_code(
    path: &Path,
    identity: FileId,
    previous: Option<TempDir>,
) -> Result<(), ConfigError> {
    if !fs::symlink_metadata(path).is_ok_and(|entry| FileId::of(&entry) == identity) {
        let mut reason = String::from("Cannot roll back plugin code that changed during setup");
        if let Some(folder) = previous {
            let backup = folder.keep().join(CODE);
            write!(
                reason,
                " (previous code saved at {})",
                path::py_repr(&backup)
            )
            .expect("writing to a string cannot fail");
        }
        return Err(ConfigError::Io {
            path: path.to_path_buf(),
            error: io::Error::other(reason),
        });
    }
    if let Some(folder) = previous {
        let backup = folder.path().join(CODE);
        if let Err(error) = fs::rename(&backup, path) {
            // Leave the only copy where the diagnostic names it.
            let _ = folder.keep();
            return Err(ConfigError::Io {
                path: backup,
                error,
            });
        }
    } else {
        fs::remove_file(path).with_path(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::AtomicBool;

    use test_case::test_case;

    use super::*;

    /// Checks that a corrupt second asset leaves the installed pair intact,
    /// then a verified retry replaces both files.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies a local curl and installed files"
    )]
    fn both_assets_must_match_before_either_is_replaced() -> anyhow::Result<()> {
        // The digests of "code" and "{}".
        let pinned = Pinned {
            id: "notes",
            url: "https://example.invalid/{asset}",
            code_sha256: "5694d08a2e53ffcae0c3103e5ad6f6076abd960eb1f8a56577040bc1028f702b",
            manifest_sha256: "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
        };
        let folder = TempDir::new()?;
        let curl = folder.path().join("curl");
        fs::write(
            &curl,
            r#"#!/bin/sh
case "$*" in
  *https://example.invalid/main.js) printf code ;;
  *https://example.invalid/manifest.json) printf %s "$MANIFEST" ;;
  *) exit 1 ;;
esac
"#,
        )?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        let plugin = folder.path().join("notes");
        fs::create_dir(&plugin)?;
        let code = plugin.join("main.js");
        let manifest = plugin.join("manifest.json");
        fs::write(&code, "old")?;
        fs::write(&manifest, r#"{"v": 1}"#)?;
        let stopped = AtomicBool::new(false);
        let install = |body: &str| {
            let env = [
                (OsString::from("PATH"), folder.path().as_os_str().to_owned()),
                (OsString::from("MANIFEST"), OsString::from(body)),
            ];
            download(&pinned, &plugin, &env, Context::new(&stopped))
        };
        let warning = install("wrong")?.expect("a failed digest check");
        assert!(
            warning.contains("Refused notes: manifest.json digest"),
            "{warning}"
        );
        assert_eq!(fs::read(&code)?, b"old");
        assert_eq!(fs::read(&manifest)?, br#"{"v": 1}"#);
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);

        fs::remove_file(&manifest)?;
        assert_eq!(install("{}")?, None);
        assert_eq!(fs::read(&code)?, b"code");
        assert_eq!(fs::read(&manifest)?, b"{}");
        let mode = |path: &Path| fs::metadata(path).map(|file| file.permissions().mode() & 0o777);
        assert_eq!(mode(&manifest)?, mode(&code)?);
        assert_eq!(fs::read_dir(&plugin)?.count(), 2);
        Ok(())
    }

    /// Checks that a failed second write discards the first temporary file
    /// and warns without replacing the running plugin.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies the installed code"
    )]
    fn a_staging_failure_keeps_the_installed_plugin() -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let code = folder.path().join("main.js");
        fs::write(&code, "old")?;
        let fetched = [
            (code.clone(), b"new".to_vec()),
            (folder.path().join("missing/manifest.json"), b"{}".to_vec()),
        ];
        let stopped = AtomicBool::new(false);
        let warning = install_assets("notes", &fetched, Context::new(&stopped))?
            .expect("missing destination folder");
        assert!(
            warning.starts_with("Could not download notes ("),
            "{warning}"
        );
        assert_eq!(fs::read(code)?, b"old");
        assert_eq!(fs::read_dir(folder.path())?.count(), 1);
        Ok(())
    }

    /// Checks that a read-only plugin folder leaves the previous release
    /// available at the backup path named by the rollback error.
    #[test]
    fn a_failed_rollback_keeps_the_reported_backup() -> anyhow::Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let folder = TempDir::new()?;
        let saved = TempDir::new_in(folder.path())?;
        let backup = saved.path().join("main.js");
        let code = folder.path().join("main.js");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        filesystem::write_atomic(&backup, b"old", context)?;
        let staged = filesystem::write_staged(&code, b"new")?;
        let identity = staged.identity()?;
        staged.replace(context)?;

        let permissions = fs::metadata(folder.path())?.permissions();
        fs::set_permissions(folder.path(), Permissions::from_mode(0o555))?;
        let result = restore_code(&code, identity, Some(saved));
        fs::set_permissions(folder.path(), permissions)?;
        let error = result.expect_err("the folder is read-only");
        assert!(error.to_string().contains(&path::py_repr(&backup)));
        assert_eq!(fs::read(backup)?, b"old");
        assert_eq!(fs::read(code)?, b"new");
        Ok(())
    }

    /// A second install between our code rename and rollback keeps both
    /// of its files. A previous release stays at the reported backup path.
    #[test_case(false ; "first install")]
    #[test_case(true ; "refresh")]
    fn rollback_leaves_a_later_install_intact(refresh: bool) -> anyhow::Result<()> {
        let folder = TempDir::new()?;
        let code = folder.path().join("main.js");
        let manifest = folder.path().join("manifest.json");
        let stopped = AtomicBool::new(false);
        let context = Context::new(&stopped);
        let previous = if refresh {
            let saved = TempDir::new_in(folder.path())?;
            let backup = saved.path().join("main.js");
            filesystem::write_atomic(&backup, b"old", context)?;
            Some(saved)
        } else {
            None
        };
        let backup = previous
            .as_ref()
            .map(|folder| folder.path().join("main.js"));
        let staged = filesystem::write_staged(&code, b"interrupted")?;
        let identity = staged.identity()?;
        staged.replace(context)?;
        let release = [
            (code.clone(), b"later".to_vec()),
            (manifest.clone(), b"{}".to_vec()),
        ];
        assert_eq!(install_assets("notes", &release, context)?, None);
        let error = restore_code(&code, identity, previous).expect_err("the code changed");
        assert!(error.to_string().contains("changed during setup"));
        assert_eq!(fs::read(&code)?, b"later");
        assert_eq!(fs::read(manifest)?, b"{}");
        if let Some(backup) = backup {
            assert!(error.to_string().contains(&path::py_repr(&backup)));
            assert_eq!(fs::read(backup)?, b"old");
        }
        Ok(())
    }

    /// Checks that a local curl config cannot redirect downloaded bytes to a file.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test supplies a local release and curl config"
    )]
    fn a_download_ignores_the_users_curl_config() -> anyhow::Result<()> {
        let home = TempDir::new()?;
        let asset = home.path().join("main.js");
        let output = home.path().join("unexpected");
        fs::write(&asset, "release\n")?;
        fs::write(
            home.path().join(".curlrc"),
            format!("output = \"{}\"\n", output.display()),
        )?;
        let env = [
            (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
            (OsString::from("HOME"), home.path().as_os_str().to_owned()),
        ];
        let url = format!("file://{}", asset.display());
        let stopped = AtomicBool::new(false);
        let fetched = fetch(&url, &env, Context::new(&stopped))?;
        assert_eq!(fetched.as_deref(), Ok(&b"release\n"[..]));
        assert!(!output.exists());
        Ok(())
    }
}
