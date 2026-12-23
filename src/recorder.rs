//! Recording: copies the camera's full-quality stream to disk without re-encoding,
//! in short MKV files that stay playable even after a power cut.
use crate::config::{Camera, Config, RecordMode};
use crate::events::{Kind, Log};
use crate::{proc, stream};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const NAME: &str = "%Y-%m-%d_%H-%M-%S";
/// Keep recording this long after the last movement.
const AFTER_MOTION: Duration = Duration::from_secs(20);
const MIN_FREE: u64 = 3 << 30;

pub struct State {
    pub manual: AtomicBool,
    /// True only while data is really reaching the disk.
    pub active: AtomicBool,
    pub since: Mutex<Option<Instant>>,
    stop: AtomicBool,
    pub done: AtomicBool,
}

pub struct Recorder(pub Arc<State>);

impl Drop for Recorder {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

impl Recorder {
    pub fn start(cam: Camera, cfg: &Config, live: Arc<stream::Shared>, log: Arc<Log>, ctx: egui::Context) -> Self {
        let st = Arc::new(State {
            manual: AtomicBool::new(false),
            active: AtomicBool::new(false),
            since: Mutex::new(None),
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
        });
        let (s, root, minutes) = (st.clone(), cfg.storage.clone(), cfg.segment_minutes.clamp(1, 60));
        std::thread::spawn(move || {
            run(&cam, &root, minutes, &live, &s, &log, &ctx);
            s.active.store(false, Relaxed);
            s.done.store(true, Relaxed);
        });
        Self(st)
    }
}

fn run(cam: &Camera, root: &Path, minutes: u32, live: &stream::Shared, st: &State, log: &Log, ctx: &egui::Context) {
    let wanted = || {
        !st.stop.load(Relaxed)
            && (st.manual.load(Relaxed)
                || match cam.record {
                    RecordMode::Off => false,
                    RecordMode::Always => true,
                    RecordMode::Motion => live.moving(AFTER_MOTION),
                })
    };
    let mut fails = 0u32;
    let mut said = false;
    while !st.stop.load(Relaxed) {
        if !wanted() {
            said = false;
            fails = 0;
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let problem = |said: &mut bool, t: &str| {
            if !*said {
                log.add(cam.id, &cam.name, Kind::Problem, t);
                *said = true;
            }
        };
        let pause = |fails: &mut u32| {
            *fails += 1;
            let t = Instant::now();
            while wanted() && t.elapsed() < Duration::from_secs((2 * *fails as u64).min(15)) {
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        // Do not hammer a camera that refuses the login (it would lock the account).
        if live.status() == stream::Status::Denied {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let dir = camera_dir(root, cam);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            problem(&mut said, &format!("Cannot record: the folder is not writable ({e})"));
            pause(&mut fails);
            continue;
        }
        let mut cmd = proc::ffmpeg();
        cmd.args(["-fflags", "+genpts"]).args(stream::input_args(&cam.main_auth()));
        cmd.args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-f", "segment", "-segment_format", "matroska"]);
        cmd.args(["-segment_time", &(minutes * 60).to_string(), "-reset_timestamps", "1", "-strftime", "1"]);
        cmd.arg(dir.join(format!("{NAME}.mkv")));
        cmd.stdin(Stdio::piped());
        let started = SystemTime::now();
        let mut child = match proc::spawn(&mut cmd) {
            Ok(c) => c,
            Err(e) => {
                problem(&mut said, &format!("Cannot record: the video engine could not start ({e})"));
                pause(&mut fails);
                continue;
            }
        };
        let (mut last_size, mut last_growth, mut check) = ((PathBuf::new(), 0u64), Instant::now(), Instant::now());
        let mut broke = false;
        while wanted() {
            std::thread::sleep(Duration::from_millis(100));
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                broke = true;
                break;
            }
            if check.elapsed() > Duration::from_millis(700) {
                check = Instant::now();
                let now = newest(&dir, started);
                if now.1 > 0 && now != last_size {
                    last_size = now;
                    last_growth = Instant::now();
                    if !st.active.swap(true, Relaxed) {
                        *st.since.lock().unwrap() = Some(Instant::now());
                        fails = 0;
                        said = false;
                        log.add(cam.id, &cam.name, Kind::Recording, "Recording started");
                        ctx.request_repaint();
                    }
                } else if last_growth.elapsed() > Duration::from_secs(20) {
                    broke = true;
                    break;
                }
            }
        }
        // Ask ffmpeg to finish the file properly, then insist.
        if let Some(mut i) = child.stdin.take() {
            let _ = i.write_all(b"q\n");
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1500) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(40));
        }
        let _ = child.kill();
        let _ = child.wait();
        if st.active.swap(false, Relaxed) {
            *st.since.lock().unwrap() = None;
            log.add(cam.id, &cam.name, Kind::Recording, if broke { "Recording interrupted, restarting" } else { "Recording saved" });
            ctx.request_repaint();
        } else if broke {
            problem(&mut said, "Recording could not start: the camera is not sending video");
        }
        if broke {
            pause(&mut fails);
        }
    }
}

fn newest(dir: &Path, after: SystemTime) -> (PathBuf, u64) {
    let after = after - Duration::from_secs(2);
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| parse_name(&e.path()).is_some())
        // Ask the file itself: Windows folder listings show stale sizes for open files.
        .filter_map(|e| std::fs::metadata(e.path()).ok().map(|m| (e.path(), m)))
        .filter(|(_, m)| m.modified().is_ok_and(|t| t >= after))
        .max_by_key(|(p, _)| p.clone())
        .map(|(p, m)| (p, m.len()))
        .unwrap_or_default()
}

/// Folder of a camera. Found by its number, so renaming a camera keeps its recordings.
pub fn camera_dir(root: &Path, cam: &Camera) -> PathBuf {
    let tail = format!(" #{}", cam.id);
    if let Some(d) = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.path().is_dir() && e.file_name().to_string_lossy().ends_with(&tail))
    {
        return d.path();
    }
    root.join(format!("{}{tail}", safe_name(&cam.name)))
}

pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '-' }).collect();
    let t = t.trim();
    if t.is_empty() { "Camera".into() } else { t.into() }
}

fn parse_name(p: &Path) -> Option<NaiveDateTime> {
    if p.extension()? != "mkv" {
        return None;
    }
    NaiveDateTime::parse_from_str(p.file_stem()?.to_str()?, NAME).ok()
}

#[derive(Clone, PartialEq, Debug)]
pub struct Segment {
    pub path: PathBuf,
    /// Seconds after midnight.
    pub start: f64,
    pub end: f64,
    pub bytes: u64,
}

/// Recordings of a camera on a day, in order.
pub fn segments(dir: &Path, day: NaiveDate) -> Vec<Segment> {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap();
    let mut v: Vec<Segment> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let at = parse_name(&path)?;
            let m = std::fs::metadata(&path).ok()?;
            // The file is written in real time, so its last change is its end.
            let end: DateTime<Local> = m.modified().ok()?.into();
            let len = (end.naive_local() - at).as_seconds_f64().clamp(0.0, 3700.0);
            let start = (at - midnight).as_seconds_f64();
            (m.len() > 0 && len >= 1.0 && start < 86400.0 && start + len > 0.0)
                .then_some(Segment { path, start, end: start + len, bytes: m.len() })
        })
        .collect();
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v
}

pub fn days(dir: &Path) -> std::collections::BTreeSet<NaiveDate> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| parse_name(&e.path()).map(|d| d.date())).collect()
}

/// Every recording under the folder: (path, start, size). Only files WatchTower made.
fn all(root: &Path) -> Vec<(PathBuf, NaiveDateTime, u64)> {
    let mut v = vec![];
    for d in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if !d.file_name().to_string_lossy().contains(" #") {
            continue;
        }
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if let (Some(at), Ok(m)) = (parse_name(&p), std::fs::metadata(&p)) {
                v.push((p, at, m.len()));
            }
        }
    }
    v.sort_by_key(|x| x.1);
    v
}

/// Deletes the oldest recordings beyond the limits. Returns bytes in use and files removed.
pub fn tidy(root: &Path, max_gb: u32, max_days: u32) -> (u64, usize) {
    let files = all(root);
    let mut used: u64 = files.iter().map(|f| f.2).sum();
    let mut free = proc::free_bytes(root).unwrap_or(u64::MAX);
    let oldest = Local::now().naive_local() - chrono::Duration::days(max_days as i64);
    let recent = Local::now().naive_local() - chrono::Duration::minutes(65);
    let mut removed = 0;
    for (p, at, size) in files {
        let over = (max_gb > 0 && used > (max_gb as u64) << 30) || free < MIN_FREE || (max_days > 0 && at < oldest);
        if !over || at > recent {
            break; // sorted by age: nothing further is older
        }
        if std::fs::remove_file(&p).is_ok() {
            used -= size;
            free = free.saturating_add(size);
            removed += 1;
        }
    }
    (used, removed)
}

/// Saves one full-quality picture.
pub fn snapshot(cam: &Camera, folder: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let out = folder.join(format!("{} {}.jpg", safe_name(&cam.name), Local::now().format("%Y-%m-%d %H-%M-%S")));
    let mut cmd = proc::ffmpeg();
    cmd.args(stream::picture_args(&cam.main_auth())).args(["-map", "0:v:0", "-frames:v", "1", "-q:v", "2", "-update", "1", "-y"]).arg(&out);
    finish(cmd, Duration::from_secs(40), &cam.password).map(|_| out)
}

/// Runs ffmpeg to the end with a time limit.
pub fn finish(cmd: std::process::Command, limit: Duration, password: &str) -> Result<(), String> {
    engine(cmd, limit, password).map_err(|e| e.0)
}

/// The error comes in plain words and as the video engine wrote it.
pub fn engine(mut cmd: std::process::Command, limit: Duration, password: &str) -> Result<(), (String, Vec<String>)> {
    cmd.stderr(Stdio::piped());
    let mut child = proc::spawn(&mut cmd).map_err(|e| (format!("The video engine could not start ({e})"), vec![]))?;
    let mut err = child.stderr.take().unwrap();
    let t = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = std::io::Read::read_to_end(&mut err, &mut b);
        String::from_utf8_lossy(&b).lines().map(String::from).collect::<Vec<_>>()
    });
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let lines = t.join().unwrap_or_default();
                return Err(("It took too long, the camera is not answering".into(), lines));
            }
        }
    };
    let lines = t.join().unwrap_or_default();
    if ok { Ok(()) } else { Err((stream::explain(&lines, password), lines)) }
}

/// Joins the part of a day between two times into one MP4 that plays anywhere.
pub fn export(segs: &[Segment], from: f64, to: f64, out: &Path) -> Result<(), String> {
    let parts: Vec<&Segment> = segs.iter().filter(|s| s.end > from && s.start < to).collect();
    if parts.is_empty() {
        return Err("There is no recording between these two times".into());
    }
    let mut list = String::from("ffconcat version 1.0\n");
    for s in parts {
        let p = s.path.to_string_lossy().replace('\\', "/").replace('\'', r"'\''");
        list += &format!("file 'file:{p}'\n");
        if from > s.start {
            list += &format!("inpoint {:.3}\n", from - s.start);
        }
        if to < s.end {
            list += &format!("outpoint {:.3}\n", to - s.start);
        }
    }
    let tmp = crate::config::data_dir().join(format!("export-{}.txt", Local::now().timestamp_millis()));
    std::fs::create_dir_all(crate::config::data_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, list).map_err(|e| e.to_string())?;
    let mut cmd = proc::ffmpeg();
    cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&tmp);
    cmd.args(["-map", "0:v:0", "-map", "0:a:0?", "-c:v", "copy", "-c:a", "aac", "-movflags", "+faststart", "-y"]).arg(out);
    let r = finish(cmd, Duration::from_secs(1800), "");
    let _ = std::fs::remove_file(tmp);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_removes_only_old_recordings() {
        let root = std::env::temp_dir().join(format!("wt-tidy-{}", std::process::id()));
        let cam = Camera { id: 7, name: "Front/Door".into(), ..Default::default() };
        let d = camera_dir(&root, &cam);
        assert!(d.ends_with("Front-Door #7"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::create_dir_all(root.join("Holiday")).unwrap();
        let name = |days: i64| format!("{}.mkv", (Local::now() - chrono::Duration::days(days)).format(NAME));
        for n in [name(30), name(20), name(1), "2020-01-01_00-00-00.mp4".into(), "my film.mkv".into()] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        std::fs::write(root.join("Holiday").join(name(40)), b"x").unwrap();
        // Renamed cameras keep their folder.
        assert_eq!(camera_dir(&root, &Camera { name: "Gate".into(), ..cam }), d);
        let (_, removed) = tidy(&root, 0, 14);
        assert_eq!(removed, 2);
        assert!(d.join(name(1)).exists() && d.join("my film.mkv").exists() && root.join("Holiday").join(name(40)).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
