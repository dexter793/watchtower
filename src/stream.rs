//! One live video connection. Each stream has its own ffmpeg process and supervisor,
//! so a camera that drops never affects the others or the window.
use crate::events::{Kind, Log};
use crate::{motion::Detector, proc};
use egui::ColorImage;
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Connecting,
    Live,
    Lost(String),
    /// Wrong login. Not retried automatically: cameras lock the account after a few bad tries.
    Denied,
}

pub struct Spec {
    pub cam: u64,
    pub name: String,
    pub url: String,
    pub password: String,
    pub max_width: u32,
    pub hw: bool,
    /// Sensitivity, when this stream should watch for movement.
    pub motion: Option<f32>,
    /// Write connects and drops to the activity log.
    pub log: Option<Arc<Log>>,
}

pub struct Shared {
    pub frame: Mutex<Option<Arc<ColorImage>>>,
    pub seq: AtomicU64,
    status: Mutex<Status>,
    pub drops: AtomicU32,
    pub fps: AtomicU32,
    pub live_since: Mutex<Option<Instant>>,
    pub last_motion: Mutex<Option<Instant>>,
    last_frame: Mutex<Instant>,
    stop: AtomicBool,
    kick: AtomicBool,
}

impl Shared {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn moving(&self, hold: Duration) -> bool {
        self.last_motion.lock().unwrap().is_some_and(|t| t.elapsed() < hold)
    }
    pub fn retry_now(&self) {
        self.kick.store(true, Relaxed);
    }
}

pub struct Stream(pub Arc<Shared>);

impl std::ops::Deref for Stream {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.0
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

impl Stream {
    pub fn start(spec: Spec, ctx: egui::Context) -> Self {
        let sh = Arc::new(Shared {
            frame: Mutex::new(None),
            seq: AtomicU64::new(0),
            status: Mutex::new(Status::Connecting),
            drops: AtomicU32::new(0),
            fps: AtomicU32::new(0),
            live_since: Mutex::new(None),
            last_motion: Mutex::new(None),
            last_frame: Mutex::new(Instant::now()),
            stop: AtomicBool::new(false),
            kick: AtomicBool::new(false),
        });
        let s = sh.clone();
        std::thread::spawn(move || supervise(spec, s, ctx));
        Self(sh)
    }
}

// Generous on purpose: on busy Wi-Fi a camera may need several seconds for each answer.
const FIRST_FRAME: Duration = Duration::from_secs(45);
const FROZEN: Duration = Duration::from_secs(15);

pub fn input_args(url: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    if url.starts_with("rtsp") {
        v.extend(["-rtsp_transport", "tcp", "-timeout", "15000000"].map(String::from));
    }
    v.extend(["-i".into(), url.into()]);
    v
}

/// The same, but asks for the picture only: fewer questions to the camera and less data.
pub fn picture_args(url: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    if url.starts_with("rtsp") {
        v.extend(["-allowed_media_types", "video"].map(String::from));
    }
    v.extend(input_args(url));
    v
}

fn supervise(spec: Spec, sh: Arc<Shared>, ctx: egui::Context) {
    let mut failures = 0u32;
    let mut was_live = false;
    let mut hw = spec.hw;
    let set = |s: Status| {
        *sh.status.lock().unwrap() = s;
        ctx.request_repaint();
    };
    let log = |k: Kind, t: String| {
        if let Some(l) = &spec.log {
            l.add(spec.cam, &spec.name, k, t);
        }
    };
    while !sh.stop.load(Relaxed) {
        let mut cmd = proc::ffmpeg();
        if hw {
            cmd.args(["-hwaccel", "auto"]);
        }
        cmd.args(["-fflags", "nobuffer", "-flags", "low_delay", "-threads", "2"]);
        cmd.args(["-probesize", "1000000", "-analyzeduration", "2000000"]);
        cmd.args(picture_args(&spec.url)).args(["-map", "0:v:0", "-an", "-sn", "-dn"]);
        cmd.args(["-vf", &format!("scale=w='min({},iw)':h=-2:flags=fast_bilinear", spec.max_width)]);
        cmd.args(["-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-c:v", "ppm", "-f", "image2pipe", "pipe:1"]);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut frames_seen = false;
        let reason = match proc::spawn(&mut cmd) {
            Err(e) => format!("The video engine could not start ({e})"),
            Ok(mut child) => {
                let session = Arc::new(AtomicU64::new(0));
                let out = child.stdout.take().unwrap();
                let err = child.stderr.take().unwrap();
                let errs = std::thread::spawn(move || {
                    let mut last: Vec<String> = vec![];
                    for l in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                        last.push(String::from_utf8_lossy(&l).trim().to_string());
                        if last.len() > 30 {
                            last.remove(0);
                        }
                    }
                    last
                });
                let (s2, c2, n2) = (sh.clone(), ctx.clone(), session.clone());
                let motion = spec.motion;
                let mlog = spec.log.clone().map(|l| (l, spec.cam, spec.name.clone()));
                let reader = std::thread::spawn(move || read_frames(out, &s2, &c2, &n2, motion, mlog));
                *sh.last_frame.lock().unwrap() = Instant::now();
                let mut frozen = false;
                loop {
                    std::thread::sleep(Duration::from_millis(80));
                    if sh.stop.load(Relaxed) {
                        break;
                    }
                    if !frames_seen && session.load(Relaxed) > 0 {
                        frames_seen = true;
                        *sh.live_since.lock().unwrap() = Some(Instant::now());
                        set(Status::Live);
                        if !was_live {
                            log(Kind::Online, if sh.drops.load(Relaxed) > 0 { "Back online".into() } else { "Connected".into() });
                        }
                        was_live = true;
                    }
                    if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                        break;
                    }
                    let idle = sh.last_frame.lock().unwrap().elapsed();
                    if idle > if frames_seen { FROZEN } else { FIRST_FRAME } {
                        frozen = true;
                        break;
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                let lines = errs.join().unwrap_or_default();
                if frozen { "The picture stopped arriving".to_string() } else { explain(&lines, &spec.password) }
            }
        };
        sh.fps.store(0, Relaxed);
        if sh.stop.load(Relaxed) {
            break;
        }
        let healthy = sh.live_since.lock().unwrap().take().is_some_and(|t| t.elapsed() > Duration::from_secs(20));
        failures = if healthy { 1 } else { failures + 1 };
        if !frames_seen {
            hw = false; // some graphics drivers fail: fall back to the processor
        }
        let denied = reason == DENIED;
        if was_live || failures == 1 {
            if was_live {
                sh.drops.fetch_add(1, Relaxed);
            }
            log(Kind::Offline, reason.clone());
        }
        was_live = false;
        set(if denied { Status::Denied } else { Status::Lost(reason) });
        let wait = Duration::from_secs(match failures {
            0 | 1 => 1,
            2 => 2,
            3 => 4,
            4..=8 => 8,
            _ => 15,
        });
        let t = Instant::now();
        while !sh.stop.load(Relaxed) && (denied || t.elapsed() < wait) {
            if sh.kick.swap(false, Relaxed) {
                set(Status::Connecting);
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

pub const WRONG_ADDRESS: &str = "The camera is there, but this video address is not";
pub const DENIED: &str = "Wrong user name or password";

/// Turns ffmpeg's messages into something a person can act on. Never contains the password.
pub fn explain(lines: &[String], password: &str) -> String {
    let all = lines.join("\n").to_lowercase();
    let has = |s: &str| all.contains(s);
    if has("401 unauthorized") || has("403 forbidden") || has("authorization failed") {
        return DENIED.into();
    }
    if has("404 not found") || has("454 session") {
        return WRONG_ADDRESS.into();
    }
    if has("453 not enough") || has("503 service") {
        return "The camera has too many viewers connected".into();
    }
    if has("connection refused") || has("error number -138") && has("refused") {
        return "The camera refused the connection".into();
    }
    if has("timed out") || has("no route") || has("unreachable") || has("host is down") || has("error number -138") || has("error number -10060") {
        return "The camera is not answering on the network".into();
    }
    if has("reset by peer") || has("broken pipe") || has("error number -10054") {
        return "The camera closed the connection without sending video".into();
    }
    let last = lines.iter().rev().find(|l| l.to_lowercase().contains("error")).or(lines.last());
    match last {
        Some(l) if !l.is_empty() && !l.contains("://") => {
            let mut l = l.clone();
            for p in [password.to_string(), crate::config::encode(password)] {
                if !p.is_empty() {
                    l = l.replace(&p, "***");
                }
            }
            format!("Connection ended ({})", l.chars().take(120).collect::<String>())
        }
        _ => "The connection ended".into(),
    }
}

/// Reads one picture (binary PPM). Returns its size; pixels go into `buf`.
pub fn read_ppm(r: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<(usize, usize)> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a picture");
    let token = |r: &mut dyn BufRead| -> std::io::Result<String> {
        let mut s = String::new();
        loop {
            let mut b = [0u8];
            r.read_exact(&mut b)?;
            if b[0].is_ascii_whitespace() {
                if !s.is_empty() {
                    return Ok(s);
                }
            } else if s.len() < 12 {
                s.push(b[0] as char);
            } else {
                return Err(bad());
            }
        }
    };
    if token(r)? != "P6" {
        return Err(bad());
    }
    let w: usize = token(r)?.parse().map_err(|_| bad())?;
    let h: usize = token(r)?.parse().map_err(|_| bad())?;
    if token(r)? != "255" || w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(bad());
    }
    buf.resize(w * h * 3, 0);
    r.read_exact(buf)?;
    Ok((w, h))
}

fn read_frames(out: impl Read, sh: &Shared, ctx: &egui::Context, count: &AtomicU64, motion: Option<f32>, log: Option<(Arc<Log>, u64, String)>) {
    let mut r = BufReader::with_capacity(1 << 18, out);
    let mut buf = vec![];
    let mut det = Detector::default();
    let mut next_check = Instant::now();
    let (mut t0, mut n) = (Instant::now(), 0u32);
    while let Ok((w, h)) = read_ppm(&mut r, &mut buf) {
        if sh.stop.load(Relaxed) {
            break;
        }
        let now = Instant::now();
        if let Some(sens) = motion
            && now >= next_check
        {
            next_check = now + Duration::from_millis(200);
            if det.feed(&buf, w, h, sens) {
                let mut last = sh.last_motion.lock().unwrap();
                let fresh = last.is_none_or(|t| t.elapsed() > Duration::from_secs(15));
                *last = Some(now);
                drop(last);
                if fresh && let Some((l, id, name)) = &log {
                    l.add(*id, name, Kind::Motion, "Movement seen");
                }
            }
        }
        *sh.frame.lock().unwrap() = Some(Arc::new(ColorImage::from_rgb([w, h], &buf)));
        *sh.last_frame.lock().unwrap() = now;
        sh.seq.fetch_add(1, Relaxed);
        count.fetch_add(1, Relaxed);
        n += 1;
        let e = t0.elapsed().as_secs_f32();
        if e >= 2.0 {
            sh.fps.store((n as f32 / e).round() as u32, Relaxed);
            (t0, n) = (Instant::now(), 0);
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_reads_back_to_back_pictures() {
        let data = b"P6\n2 1\n255\nabcdefP6\n1 1\n255\nxyz".to_vec();
        let mut r = &data[..];
        let mut b = vec![];
        assert_eq!(read_ppm(&mut r, &mut b).unwrap(), (2, 1));
        assert_eq!(b, b"abcdef");
        assert_eq!(read_ppm(&mut r, &mut b).unwrap(), (1, 1));
        assert_eq!(b, b"xyz");
        assert!(read_ppm(&mut r, &mut b).is_err());
    }

    #[test]
    fn messages_hide_the_password() {
        let l = vec!["Some error with p@ss and p%40ss".to_string()];
        let m = explain(&l, "p@ss");
        assert!(!m.contains("p@ss") && !m.contains("p%40ss"), "{m}");
        assert_eq!(explain(&["Server returned 401 Unauthorized".into()], "x"), DENIED);
    }
}
