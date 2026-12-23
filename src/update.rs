//! Updates from the project's GitHub releases: look for one, download it, check it, hand over to its installer.
use crate::config::data_dir;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const LATEST: &str = "https://api.github.com/repos/dexter793/watchtower/releases/latest";
const FILES: &str = "https://github.com/dexter793/watchtower/releases/download/";
const SETUP: &str = "WatchTower-Setup.exe";
/// Exists while WatchTower runs, so the installer can wait for it to close.
#[cfg(windows)]
const RUNNING: &str = "WatchTowerRunning";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading(u8),
    /// The installer is running and waits for this window to close.
    Installing,
    Failed(String),
}

/// Tests may use a server on this computer instead of GitHub, and nothing else.
fn local() -> Option<String> {
    std::env::var("WATCHTOWER_UPDATES").ok().filter(|u| u.starts_with("http://127.0.0.1:"))
}

fn agent(limit: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(limit))
        .https_only(local().is_none())
        .user_agent("WatchTower")
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

fn number(v: &str) -> Option<(u32, u32, u32)> {
    let mut p = v.trim_start_matches('v').split('.').map(|x| x.parse().ok());
    Some((p.next()??, p.next()??, p.next()??))
}

fn offline(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(403 | 429) => "GitHub is busy. Try again in an hour".into(),
        ureq::Error::StatusCode(c) => format!("GitHub answered with error {c}"),
        _ => "GitHub could not be reached. Check the internet connection".into(),
    }
}

/// The newest release, when it is newer than this one.
pub fn check() -> Result<Option<Release>, String> {
    let url = local().map_or(LATEST.to_string(), |u| format!("{u}/latest"));
    let t = agent(Duration::from_secs(40)).get(&url).call().map_err(offline)?.body_mut().read_to_string().map_err(offline)?;
    read(&t, env!("CARGO_PKG_VERSION"), &local().map_or(FILES.to_string(), |u| u + "/"))
}

fn read(json: &str, mine: &str, files: &str) -> Result<Option<Release>, String> {
    let bad = || "GitHub sent an answer WatchTower does not understand".to_string();
    let j: serde_json::Value = serde_json::from_str(json).map_err(|_| bad())?;
    let tag = j["tag_name"].as_str().ok_or_else(bad)?;
    if number(tag).ok_or_else(bad)? <= number(mine).ok_or_else(bad)? {
        return Ok(None);
    }
    let a = j["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == SETUP)).ok_or("The new version has no setup file yet. Try again later")?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(files)).ok_or_else(bad)?;
    let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).ok_or_else(bad)?;
    let size = a["size"].as_u64().filter(|s| (1..500_000_000).contains(s)).ok_or_else(bad)?;
    Ok(Some(Release { version: tag.trim_start_matches('v').into(), url: url.into(), size, sha256: sha256.to_lowercase() }))
}

/// Downloads the setup file and makes sure it is exactly the published one.
pub fn download(r: &Release, progress: impl Fn(u8)) -> Result<PathBuf, String> {
    let dir = data_dir().join("update");
    let _ = std::fs::remove_dir_all(&dir);
    let disk = |e: std::io::Error| format!("The update could not be saved ({e})");
    std::fs::create_dir_all(&dir).map_err(disk)?;
    let path = dir.join(SETUP);
    let mut body = agent(Duration::from_secs(1800)).get(&r.url).call().map_err(offline)?.into_body().into_reader();
    let mut file = std::fs::File::create(&path).map_err(disk)?;
    let (mut hash, mut got, mut shown) = (Sha256::new(), 0u64, 0u8);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body.read(&mut buf).map_err(|_| "The download stopped. Try again")?;
        if n == 0 || got > r.size {
            break;
        }
        file.write_all(&buf[..n]).map_err(disk)?;
        hash.update(&buf[..n]);
        got += n as u64;
        let pct = (got * 100 / r.size).min(100) as u8;
        if pct != shown {
            shown = pct;
            progress(pct);
        }
    }
    file.sync_all().map_err(disk)?;
    drop(file);
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != r.size || sum != r.sha256 {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("The download was damaged, so it was not installed. Try again".into());
    }
    Ok(path)
}

/// Starts the installer. It waits for WatchTower to close, replaces it and opens it again.
pub fn install(setup: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Updates can only be installed on Windows".into());
    }
    std::process::Command::new(setup)
        .args(["/SILENT", "/NORESTART", "/FORCECLOSEAPPLICATIONS", "/UPDATE=1"])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("The installer could not start ({e})"))
}

pub fn mark_running() {
    #[cfg(windows)]
    {
        let name: Vec<u16> = RUNNING.encode_utf16().chain([0]).collect();
        // SAFETY: NUL-terminated name. The handle is kept until the process ends, on purpose.
        unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, url: &str) -> String {
        format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"{SETUP}","size":5,"digest":"sha256:{}","browser_download_url":"{url}"}}]}}"#, "ab".repeat(32))
    }

    /// The real thing, over the internet: cargo test -- --ignored github
    #[test]
    #[ignore]
    fn github_release_downloads_and_matches() {
        let t = match agent(Duration::from_secs(40)).get(LATEST).call() {
            Err(ureq::Error::StatusCode(403 | 429)) => return println!("GitHub is limiting this computer"),
            r => r.unwrap().body_mut().read_to_string().unwrap(),
        };
        let r = read(&t, "0.0.1", FILES).unwrap().unwrap();
        assert!(download(&r, |_| {}).unwrap().exists());
        println!("downloaded and matched {}", r.version);
    }

    #[test]
    fn downloads_only_the_published_file() {
        if std::env::var_os("WATCHTOWER_RIG").is_none() { return }
        let r = check().unwrap().unwrap();
        let seen = std::sync::Mutex::new(vec![]);
        let p = download(&r, |p| seen.lock().unwrap().push(p)).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), r.size);
        assert_eq!(seen.lock().unwrap().last(), Some(&100));
        let e = download(&Release { sha256: "0".repeat(64), ..r }, |_| {}).unwrap_err();
        assert!(e.contains("damaged") && !p.exists(), "{e}");
    }

    #[test]
    fn only_newer_versions_from_the_right_place() {
        let good = format!("{FILES}v0.10.0/{SETUP}");
        assert_eq!(read(&answer("v0.10.0", &good), "0.9.1", FILES).unwrap().unwrap().version, "0.10.0");
        assert_eq!(read(&answer("v0.9.1", &good), "0.9.1", FILES), Ok(None));
        assert_eq!(read(&answer("v0.9.0", &good), "0.9.1", FILES), Ok(None));
        assert!(read(&answer("v0.10.0", "https://example.com/x.exe"), "0.9.1", FILES).is_err());
        assert!(read("oops", "0.9.1", FILES).is_err());
    }
}
