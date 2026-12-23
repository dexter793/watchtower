//! Plays a recording file.
use crate::{proc, stream::read_ppm};
use egui::ColorImage;
use std::io::BufReader;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub struct Player {
    pub frame: Arc<Mutex<Option<Arc<ColorImage>>>>,
    pub shown: Arc<AtomicU64>,
    pub ended: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    from: f64,
    pub speed: f64,
}

const FPS: f64 = 20.0;

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl Player {
    /// Plays from `from` seconds into the file. With `still`, only shows that one picture.
    pub fn open(file: &Path, from: f64, speed: f64, still: bool, ctx: egui::Context) -> Self {
        let p = Self { frame: Default::default(), shown: Default::default(), ended: Default::default(), stop: Default::default(), from, speed };
        let mut cmd = proc::ffmpeg();
        if !still {
            cmd.args(["-readrate", &speed.to_string()]);
        }
        cmd.args(["-ss", &format!("{from:.3}"), "-i"]).arg(file).args(["-map", "0:v:0"]);
        cmd.args(["-vf", &format!("fps={},scale=w='min(1920,iw)':h=-2:flags=fast_bilinear", FPS / speed)]);
        if still {
            cmd.args(["-frames:v", "1"]);
        }
        cmd.args(["-pix_fmt", "rgb24", "-c:v", "ppm", "-f", "image2pipe", "pipe:1"]).stdout(Stdio::piped());
        let (frame, shown, ended, stop) = (p.frame.clone(), p.shown.clone(), p.ended.clone(), p.stop.clone());
        std::thread::spawn(move || {
            if let Ok(mut child) = proc::spawn(&mut cmd) {
                let mut r = BufReader::with_capacity(1 << 18, child.stdout.take().unwrap());
                let mut buf = vec![];
                while !stop.load(Relaxed)
                    && let Ok((w, h)) = read_ppm(&mut r, &mut buf)
                {
                    *frame.lock().unwrap() = Some(Arc::new(ColorImage::from_rgb([w, h], &buf)));
                    shown.fetch_add(1, Relaxed);
                    ctx.request_repaint();
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            ended.store(true, Relaxed);
            ctx.request_repaint();
        });
        p
    }

    /// Seconds into the file.
    pub fn position(&self) -> f64 {
        self.from + self.shown.load(Relaxed).saturating_sub(1) as f64 * self.speed / FPS
    }
}
