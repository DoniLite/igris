//! Igris releases: where they are, how to verify them, and how to replace
//! the installed executable. A release publishes one binary per target,
//! a `VERSION` file, and `SHA256SUMS` covering both, under one URL prefix
//! (`<source>/<asset>`), which is GitHub's `releases/latest/download`.

pub mod install;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_SOURCE: &str = "https://github.com/DoniLite/igris/releases/latest/download";

/// The release asset built for this platform, if releases cover it.
pub fn asset_name() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("igris-x86_64-pc-windows-msvc.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("igris-x86_64-unknown-linux-musl")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("igris-aarch64-unknown-linux-musl")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("igris-aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("igris-x86_64-apple-darwin")
    } else {
        None
    }
}

/// Release binaries are a few megabytes; refuse anything far larger.
const DOWNLOAD_LIMIT: u64 = 256 * 1024 * 1024;

fn get(source: &str, name: &str) -> Result<Vec<u8>, String> {
    let url = format!("{}/{name}", source.trim_end_matches('/'));
    let mut response = ureq::get(&url)
        .call()
        .map_err(|error| format!("cannot download {url}: {error}"))?;
    response
        .body_mut()
        .with_config()
        .limit(DOWNLOAD_LIMIT)
        .read_to_vec()
        .map_err(|error| format!("cannot read {url}: {error}"))
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn verify(release: &Release, name: &str, bytes: &[u8]) -> Result<(), String> {
    let expected = release
        .sums
        .get(name)
        .ok_or_else(|| format!("SHA256SUMS of the release does not list {name}"))?;
    if &sha256(bytes) == expected {
        Ok(())
    } else {
        Err(format!(
            "{name} does not match its checksum in SHA256SUMS; refusing it"
        ))
    }
}

fn parse_sums(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.split_once(char::is_whitespace)?;
            let name = name.trim_start().trim_start_matches('*');
            Some((name.to_owned(), hash.to_ascii_lowercase()))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Expected SHA-256 (lowercase hex) by asset name.
    pub sums: HashMap<String, String>,
}

/// Reads `SHA256SUMS` and the `VERSION` it covers.
pub fn fetch_release(source: &str) -> Result<Release, String> {
    let sums = String::from_utf8(get(source, "SHA256SUMS")?)
        .map_err(|_| "SHA256SUMS is not text".to_owned())?;
    let mut release = Release {
        version: String::new(),
        sums: parse_sums(&sums),
    };
    let version = get(source, "VERSION")?;
    verify(&release, "VERSION", &version)?;
    release.version = String::from_utf8(version)
        .map_err(|_| "VERSION is not text".to_owned())?
        .trim()
        .to_owned();
    Ok(release)
}

/// The source commit the release was built from: its `COMMIT` asset,
/// verified against the release checksums. An evolved install rebuilds
/// its evolutions on exactly that commit.
pub fn release_commit(source: &str, release: &Release) -> Result<String, String> {
    if !release.sums.contains_key("COMMIT") {
        return Err("this release records no source commit (COMMIT), so an evolved install cannot be rebuilt on it".to_owned());
    }
    let bytes = get(source, "COMMIT")?;
    verify(release, "COMMIT", &bytes)?;
    let commit = String::from_utf8(bytes)
        .map_err(|_| "COMMIT is not text".to_owned())?
        .trim()
        .to_owned();
    if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("COMMIT does not hold a commit id".to_owned());
    }
    Ok(commit.to_ascii_lowercase())
}

/// `true` when `candidate` is a newer release than `current`. A
/// pre-release (`0.2.0-rc`) never counts as newer than its release.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some((new, new_pre)), Some((old, old_pre))) => {
            new > old || (new == old && old_pre && !new_pre)
        }
        _ => false,
    }
}

/// `(major, minor, patch)` and whether it is a pre-release.
fn parse_version(text: &str) -> Option<([u64; 3], bool)> {
    let text = text.trim().trim_start_matches('v');
    let (core, pre) = match text.split_once('-') {
        Some((core, _)) => (core, true),
        None => (text, false),
    };
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((version, pre))
}

/// Downloads `asset` and checks it against the release checksums.
pub fn download_verified(source: &str, release: &Release, asset: &str) -> Result<Vec<u8>, String> {
    if !release.sums.contains_key(asset) {
        return Err(format!("SHA256SUMS of the release does not list {asset}"));
    }
    let bytes = get(source, asset)?;
    verify(release, asset, &bytes)?;
    Ok(bytes)
}

/// A replacement in progress: the new executable is at `target`, the one
/// it replaced at `.previous`, and the one kept before that, if any, at
/// `.hold` until the replacement is committed or undone.
struct Staged {
    previous: PathBuf,
    hold: Option<PathBuf>,
}

/// Puts `bytes` at `target`, moving the running executable to `.previous`
/// (Windows allows renaming a running executable) and the one kept before
/// to `.hold`. Every failure puts back what it moved, or says where the
/// executable is when it cannot.
fn stage(target: &Path, bytes: &[u8]) -> Result<Staged, String> {
    let new = sibling(target, "new");
    fs::write(&new, bytes).map_err(|error| format!("cannot write {}: {error}", new.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&new, fs::Permissions::from_mode(0o755)) {
            let _ = fs::remove_file(&new);
            return Err(format!("cannot make {} executable: {error}", new.display()));
        }
    }
    let previous = previous_path(target);
    let hold = sibling(target, "hold");
    let held = if previous.exists() {
        let _ = fs::remove_file(&hold);
        if let Err(error) = fs::rename(&previous, &hold) {
            let _ = fs::remove_file(&new);
            return Err(format!(
                "cannot set {} aside (is an older Igris still running?): {error}",
                previous.display()
            ));
        }
        Some(hold)
    } else {
        None
    };
    let put_back_hold = |held: &Option<PathBuf>| {
        if let Some(hold) = held {
            let _ = fs::rename(hold, &previous);
        }
    };
    if target.exists()
        && let Err(error) = fs::rename(target, &previous)
    {
        let _ = fs::remove_file(&new);
        put_back_hold(&held);
        return Err(format!("cannot move {} aside: {error}", target.display()));
    }
    if let Err(error) = fs::rename(&new, target) {
        let _ = fs::remove_file(&new);
        return Err(match fs::rename(&previous, target) {
            Ok(()) => {
                put_back_hold(&held);
                format!("cannot install {}: {error}", target.display())
            }
            Err(back) => format!(
                "cannot install {}: {error}; putting the previous executable back failed too ({back}): it is at {}, move it to {} by hand",
                target.display(),
                previous.display(),
                target.display()
            ),
        });
    }
    Ok(Staged {
        previous,
        hold: held,
    })
}

impl Staged {
    /// Keeps the replacement: the executable kept before it goes.
    fn commit(self) {
        if let Some(hold) = self.hold {
            let _ = fs::remove_file(hold);
        }
    }

    /// Puts the replaced executable back at `target` and the one kept
    /// before back at `.previous`; the new one is discarded.
    fn undo(self, target: &Path) -> Result<(), String> {
        let discard = sibling(target, "discard");
        let _ = fs::remove_file(&discard);
        fs::rename(target, &discard)
            .map_err(|error| format!("cannot move {} aside: {error}", target.display()))?;
        if let Err(error) = fs::rename(&self.previous, target) {
            let _ = fs::rename(&discard, target);
            return Err(format!(
                "cannot put back {}: {error}",
                self.previous.display()
            ));
        }
        // Still locked on Windows if it runs; a later run removes it.
        let _ = fs::remove_file(&discard);
        if let Some(hold) = self.hold {
            fs::rename(&hold, &self.previous).map_err(|error| {
                format!(
                    "the executable kept before is at {} ({error}); the next Igris run puts it back",
                    hold.display()
                )
            })?;
        }
        Ok(())
    }
}

/// Replaces the executable at `target` with `bytes` and keeps the one it
/// replaces as `<target>.previous` for a rollback. Returns where that is.
pub fn replace_executable(target: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let staged = stage(target, bytes)?;
    let previous = staged.previous.clone();
    staged.commit();
    Ok(previous)
}

/// Activates `bytes` as the executable at `target`, then runs `verify`
/// (the daemon answers, doctor passes). When `verify` fails, the active
/// executable and the kept previous one are both put back as they were,
/// and the error says so. `verify` stops anything it started from the new
/// executable before failing.
pub fn activate(
    target: &Path,
    bytes: &[u8],
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let staged = stage(target, bytes)?;
    match verify() {
        Ok(()) => {
            staged.commit();
            Ok(())
        }
        Err(problem) => match staged.undo(target) {
            Ok(()) => Err(format!("{problem}; rolled back to the previous executable")),
            Err(error) => Err(format!("{problem}; the rollback failed too: {error}")),
        },
    }
}

/// Where the executable an update replaced is kept.
pub fn previous_path(target: &Path) -> PathBuf {
    sibling(target, "previous")
}

/// Puts the kept executable back at `target`, keeping the one it replaces
/// in its place, so a second rollback undoes the first.
pub fn rollback(target: &Path) -> Result<(), String> {
    let previous = previous_path(target);
    if !previous.is_file() {
        return Err(format!(
            "no previous executable to go back to ({} does not exist)",
            previous.display()
        ));
    }
    let swap = sibling(target, "swap");
    let _ = fs::remove_file(&swap);
    fs::rename(target, &swap)
        .map_err(|error| format!("cannot move {} aside: {error}", target.display()))?;
    if let Err(error) = fs::rename(&previous, target) {
        return Err(match fs::rename(&swap, target) {
            Ok(()) => format!("cannot put back {}: {error}", previous.display()),
            Err(back) => format!(
                "cannot put back {}: {error}; restoring the active executable failed too ({back}): it is at {}, move it to {} by hand",
                previous.display(),
                swap.display(),
                target.display()
            ),
        });
    }
    fs::rename(&swap, &previous).map_err(|error| {
        format!(
            "rolled back, but the replaced executable is at {} ({error}); the next Igris run keeps it as {}",
            swap.display(),
            previous.display()
        )
    })
}

/// Tidies what an earlier run left beside the executable: `.old` from
/// older versions and a discarded build go; a replaced executable left at
/// `.swap` or `.hold` by an interrupted run becomes the kept `.previous`
/// when there is none.
pub fn tidy(target: &Path) {
    let previous = previous_path(target);
    let _ = fs::remove_file(sibling(target, "old"));
    let _ = fs::remove_file(sibling(target, "discard"));
    for leftover in ["swap", "hold"] {
        let path = sibling(target, leftover);
        if !path.exists() {
            continue;
        }
        if previous.exists() {
            let _ = fs::remove_file(&path);
        } else {
            let _ = fs::rename(&path, &previous);
        }
    }
}

fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{suffix}"));
    target.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Serves `files` over HTTP until the test ends.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request = String::new();
                reader.read_line(&mut request).expect("request line");
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).expect("header") <= 2 {
                        break;
                    }
                }
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut stream = stream;
                match files
                    .iter()
                    .find(|(name, _)| path == format!("/download/{name}"))
                {
                    Some((_, body)) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                }
            }
        });
        format!("http://{address}/download")
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn release_files(version: &str, binary: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let version_file = format!("{version}\n").into_bytes();
        let sums = format!(
            "{}  igris-test-target\n{}  VERSION\n",
            sha(binary),
            sha(&version_file)
        );
        vec![
            ("igris-test-target", binary.to_vec()),
            ("VERSION", version_file),
            ("SHA256SUMS", sums.into_bytes()),
        ]
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-update-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn this_platform_has_a_release_asset() {
        let name = asset_name().expect("covered platform");
        assert!(name.starts_with("igris-"), "{name}");
        assert_eq!(name.ends_with(".exe"), cfg!(windows));
    }

    #[test]
    fn versions_compare_numerically_and_pre_releases_lose() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("0.2.0-rc.1", "0.2.0"));
        assert!(is_newer("0.2.0", "0.2.0-rc.1"));
        assert!(!is_newer("0.0.0-dry-run", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn a_release_is_read_and_its_asset_verified() {
        let source = serve(release_files("0.2.0", b"new igris"));
        let release = fetch_release(&source).expect("release");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            download_verified(&source, &release, "igris-test-target").expect("asset"),
            b"new igris"
        );
    }

    #[test]
    fn a_tampered_asset_or_version_is_refused() {
        let mut files = release_files("0.2.0", b"new igris");
        files[0].1 = b"evil igris".to_vec();
        let source = serve(files);
        let release = fetch_release(&source).expect("release");
        let error =
            download_verified(&source, &release, "igris-test-target").expect_err("tampered");
        assert!(error.contains("checksum"), "{error}");

        let mut files = release_files("0.2.0", b"new igris");
        files[1].1 = b"9.9.9\n".to_vec();
        let error = fetch_release(&serve(files)).expect_err("tampered version");
        assert!(error.contains("VERSION"), "{error}");
    }

    #[test]
    fn a_release_names_its_source_commit_only_when_its_checksums_cover_it() {
        let commit = "a".repeat(40);
        let mut files = release_files("0.2.0", b"new igris");
        let commit_file = format!("{commit}\n").into_bytes();
        let sums = format!(
            "{}{}  COMMIT\n",
            String::from_utf8(files[2].1.clone()).expect("sums"),
            sha(&commit_file)
        );
        files[2].1 = sums.into_bytes();
        files.push(("COMMIT", commit_file));
        let release = fetch_release(&serve(files.clone())).expect("release");
        assert_eq!(
            release_commit(&serve(files.clone()), &release).expect("commit"),
            commit
        );

        // Tampered, or not covered by the checksums: no commit.
        let mut tampered = files.clone();
        tampered[3].1 = format!("{}\n", "b".repeat(40)).into_bytes();
        let source = serve(tampered);
        let error = release_commit(&source, &release).expect_err("tampered");
        assert!(error.contains("checksum"), "{error}");
        let plain = serve(release_files("0.2.0", b"new igris"));
        let release = fetch_release(&plain).expect("release");
        let error = release_commit(&plain, &release).expect_err("no commit");
        assert!(error.contains("COMMIT"), "{error}");
    }

    #[test]
    fn an_asset_missing_from_the_checksums_is_refused() {
        let source = serve(release_files("0.2.0", b"new igris"));
        let release = fetch_release(&source).expect("release");
        let error =
            download_verified(&source, &release, "igris-other-target").expect_err("missing");
        assert!(error.contains("igris-other-target"), "{error}");
    }

    #[test]
    fn an_update_keeps_the_previous_executable_and_a_rollback_swaps_them_back() {
        let dir = TempDir::new("previous");
        let target = dir
            .0
            .join(if cfg!(windows) { "igris.exe" } else { "igris" });
        fs::write(&target, b"igris 0.1.0").expect("old");
        let previous = replace_executable(&target, b"igris 0.2.0").expect("replace");
        assert_eq!(previous, previous_path(&target));
        assert_eq!(fs::read(&target).expect("new"), b"igris 0.2.0");
        assert_eq!(fs::read(&previous).expect("kept"), b"igris 0.1.0");
        tidy(&target);
        assert!(
            previous.is_file(),
            "the previous executable stays for a rollback"
        );
        rollback(&target).expect("rollback");
        assert_eq!(fs::read(&target).expect("back"), b"igris 0.1.0");
        assert_eq!(fs::read(&previous).expect("swapped"), b"igris 0.2.0");
        // The next update replaces the kept one.
        replace_executable(&target, b"igris 0.3.0").expect("again");
        assert_eq!(fs::read(&previous).expect("kept"), b"igris 0.1.0");
        let other = TempDir::new("no-previous");
        let alone = other.0.join("igris");
        fs::write(&alone, b"x").expect("alone");
        let refused = rollback(&alone).expect_err("nothing to go back to");
        assert!(refused.contains("no previous"), "{refused}");
    }

    #[test]
    fn an_executable_left_aside_by_an_interrupted_run_becomes_the_kept_one() {
        let dir = TempDir::new("tidy");
        let target = dir.0.join("igris");
        fs::write(&target, b"igris 0.2.0").expect("active");
        fs::write(sibling(&target, "swap"), b"igris 0.1.0").expect("swap");
        fs::write(sibling(&target, "discard"), b"broken").expect("discard");
        tidy(&target);
        assert_eq!(
            fs::read(previous_path(&target)).expect("kept"),
            b"igris 0.1.0"
        );
        assert!(!sibling(&target, "swap").exists());
        assert!(!sibling(&target, "discard").exists());
        // With a kept one already, a leftover goes.
        fs::write(sibling(&target, "hold"), b"igris 0.0.9").expect("hold");
        tidy(&target);
        assert_eq!(
            fs::read(previous_path(&target)).expect("kept"),
            b"igris 0.1.0"
        );
        assert!(!sibling(&target, "hold").exists());
    }

    #[test]
    fn an_activation_that_fails_its_checks_puts_everything_back() {
        let dir = TempDir::new("activate");
        let target = dir
            .0
            .join(if cfg!(windows) { "igris.exe" } else { "igris" });
        fs::write(&target, b"igris 0.2.0").expect("active");
        fs::write(previous_path(&target), b"igris 0.1.0").expect("kept");
        let refused = activate(&target, b"igris broken", || {
            Err("daemon did not answer".to_owned())
        })
        .expect_err("checks failed");
        assert!(refused.contains("daemon did not answer"), "{refused}");
        assert!(refused.contains("rolled back"), "{refused}");
        assert_eq!(fs::read(&target).expect("active"), b"igris 0.2.0");
        assert_eq!(
            fs::read(previous_path(&target)).expect("kept"),
            b"igris 0.1.0"
        );
        let names: Vec<String> = fs::read_dir(&dir.0)
            .expect("dir")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");

        let mut checked = false;
        activate(&target, b"igris 0.2.0+evolved", || {
            checked = true;
            Ok(())
        })
        .expect("activated");
        assert!(checked);
        assert_eq!(fs::read(&target).expect("active"), b"igris 0.2.0+evolved");
        assert_eq!(
            fs::read(previous_path(&target)).expect("kept"),
            b"igris 0.2.0"
        );
    }

    #[test]
    fn the_executable_is_replaced_and_old_leftovers_cleaned_up() {
        let dir = TempDir::new("replace");
        let target = dir
            .0
            .join(if cfg!(windows) { "igris.exe" } else { "igris" });
        fs::write(&target, b"old igris").expect("old");
        replace_executable(&target, b"new igris").expect("replace");
        assert_eq!(fs::read(&target).expect("new"), b"new igris");
        fs::write(sibling(&target, "old"), b"from an older update").expect("old");
        tidy(&target);
        let mut leftovers: Vec<_> = fs::read_dir(&dir.0)
            .expect("dir")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        leftovers.sort();
        assert_eq!(
            leftovers.len(),
            2,
            "the executable and the kept one: {leftovers:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&target).expect("meta").permissions().mode() & 0o111,
                0o111
            );
        }
    }
}
