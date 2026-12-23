//! Settings on disk. Camera passwords are encrypted for the current Windows user (DPAPI).
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RecordMode {
    #[default]
    Off,
    Motion,
    Always,
}

impl RecordMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Only when I press record",
            Self::Motion => "When something moves",
            Self::Always => "All the time",
        }
    }
    pub fn summary(self) -> &'static str {
        match self {
            Self::Off => "Records on request",
            Self::Motion => "Records movement",
            Self::Always => "Records all the time",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Camera {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub http_port: u16,
    pub user: String,
    #[serde(skip)]
    pub password: String,
    /// Encrypted password, as written to disk.
    pub secret: String,
    /// Stream addresses, never containing the login.
    pub main_url: String,
    pub sub_url: String,
    pub record: RecordMode,
    pub motion: bool,
    pub sensitivity: f32,
    pub ptz: bool,
    pub ptz_url: String,
    pub profile: String,
    pub model: String,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            host: String::new(),
            http_port: 80,
            user: "admin".into(),
            password: String::new(),
            secret: String::new(),
            main_url: String::new(),
            sub_url: String::new(),
            record: RecordMode::Off,
            motion: true,
            sensitivity: 0.5,
            ptz: false,
            ptz_url: String::new(),
            profile: String::new(),
            model: String::new(),
        }
    }
}

impl Camera {
    pub fn main_auth(&self) -> String {
        with_login(&self.main_url, &self.user, &self.password)
    }
    pub fn grid_auth(&self) -> String {
        let u = if self.sub_url.trim().is_empty() { &self.main_url } else { &self.sub_url };
        with_login(u, &self.user, &self.password)
    }
    /// Host and port of the video service, for the reachability check.
    pub fn stream_addr(&self) -> Option<(String, u16)> {
        split_host(&self.main_url)
    }
}

pub fn split_host(url: &str) -> Option<(String, u16)> {
    let rest = url.split_once("://")?.1;
    let auth = rest.split(['/', '?']).next()?;
    let hp = auth.rsplit('@').next()?;
    match hp.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None if !hp.is_empty() => Some((hp.to_string(), 554)),
        None => None,
    }
}

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(v) = hex {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn with_login(url: &str, user: &str, pass: &str) -> String {
    let (clean, _) = strip_login(url);
    match clean.split_once("://") {
        Some((scheme, rest)) if !user.is_empty() => format!("{scheme}://{}:{}@{rest}", encode(user), encode(pass)),
        _ => clean,
    }
}

/// Removes a login typed inside an address, returning it separately.
pub fn strip_login(url: &str) -> (String, Option<(String, String)>) {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else { return (url.to_string(), None) };
    let end = rest.find('/').unwrap_or(rest.len());
    let Some(at) = rest[..end].rfind('@') else { return (url.to_string(), None) };
    let (u, p) = rest[..at].split_once(':').unwrap_or((&rest[..at], ""));
    (format!("{scheme}://{}", &rest[at + 1..]), Some((decode(u), decode(p))))
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    pub cameras: Vec<Camera>,
    pub storage: PathBuf,
    pub snapshots: PathBuf,
    pub max_gb: u32,
    pub max_days: u32,
    pub segment_minutes: u32,
    pub hw_decode: bool,
    pub columns: usize,
    pub fill_tiles: bool,
}

impl Default for Config {
    fn default() -> Self {
        let videos = dirs::video_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into()).join("WatchTower");
        Self {
            cameras: vec![],
            storage: videos.join("Recordings"),
            snapshots: videos.join("Snapshots"),
            max_gb: 100,
            max_days: 14,
            segment_minutes: 10,
            hw_decode: true,
            columns: 0,
            fill_tiles: false,
        }
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("WATCHTOWER_DATA") {
        return d.into();
    }
    dirs::config_dir().unwrap_or_else(|| ".".into()).join("WatchTower")
}

impl Config {
    pub fn load() -> Self {
        let path = data_dir().join("settings.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut c) => {
                for cam in &mut c.cameras {
                    cam.password = unseal(&cam.secret).unwrap_or_default();
                }
                c
            }
            Err(_) => {
                // Keep the damaged file so nothing is lost, and start clean.
                let _ = std::fs::rename(&path, path.with_extension("damaged.json"));
                Self::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let mut c = self.clone();
        for cam in &mut c.cameras {
            cam.secret = seal(&cam.password);
        }
        let dir = data_dir();
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("settings.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&c)?)?;
        std::fs::rename(tmp, dir.join("settings.json"))
    }

    pub fn new_id(&self) -> u64 {
        self.cameras.iter().map(|c| c.id).max().unwrap_or(0) + 1
    }
}

fn seal(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    #[cfg(windows)]
    {
        dpapi(s.as_bytes(), true).map(|b| format!("win:{}", B64.encode(b))).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        format!("raw:{}", B64.encode(s))
    }
}

fn unseal(s: &str) -> Option<String> {
    #[cfg(windows)]
    if let Some(b) = s.strip_prefix("win:") {
        return String::from_utf8(dpapi(&B64.decode(b).ok()?, false)?).ok();
    }
    String::from_utf8(B64.decode(s.strip_prefix("raw:")?).ok()?).ok()
}

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let (n, nm) = (std::ptr::null(), std::ptr::null_mut());
    // SAFETY: input outlives the call; Windows allocates `out`, which is copied and then freed.
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, n, std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, nm, std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_round_trip() {
        let u = with_login("rtsp://10.0.0.5:554/a/b?x=1", "ad min", "p@ss:/#1");
        assert_eq!(u, "rtsp://ad%20min:p%40ss%3A%2F%231@10.0.0.5:554/a/b?x=1");
        let (clean, login) = strip_login(&u);
        assert_eq!(clean, "rtsp://10.0.0.5:554/a/b?x=1");
        assert_eq!(login, Some(("ad min".into(), "p@ss:/#1".into())));
        assert_eq!(split_host(&u), Some(("10.0.0.5".into(), 554)));
    }

    #[test]
    fn password_is_not_stored_readable() {
        let s = seal("hunter2é");
        assert!(!s.contains("hunter2"));
        assert_eq!(unseal(&s).as_deref(), Some("hunter2é"));
        #[cfg(windows)]
        assert!(s.starts_with("win:"));
    }
}
