//! Listening to a camera's microphone.
use crate::{proc, stream};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Queue = Arc<Mutex<VecDeque<f32>>>;

pub struct Listen {
    stop: Arc<AtomicBool>,
    pub problem: Arc<Mutex<Option<String>>>,
    over: Arc<AtomicBool>,
}

impl Drop for Listen {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl Listen {
    pub fn ended(&self) -> bool {
        self.over.load(Relaxed)
    }

    pub fn start(url: String, password: String, ctx: egui::Context) -> Self {
        let l = Self { stop: Default::default(), problem: Default::default(), over: Default::default() };
        let (stop, problem, over) = (l.stop.clone(), l.problem.clone(), l.over.clone());
        std::thread::spawn(move || {
            if let Err(e) = run(&url, &password, &stop) {
                *problem.lock().unwrap() = Some(e);
                over.store(true, Relaxed);
                ctx.request_repaint();
            }
        });
        l
    }
}

fn run(url: &str, password: &str, stop: &AtomicBool) -> Result<(), String> {
    let dev = cpal::default_host().default_output_device().ok_or("This computer has no speakers")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let q: Queue = Default::default();
    let (fmt, conf) = (cfg.sample_format(), cfg.config());
    let rate = conf.sample_rate;
    let out = match fmt {
        SampleFormat::F32 => open::<f32>(&dev, conf, q.clone()),
        SampleFormat::I16 => open::<i16>(&dev, conf, q.clone()),
        SampleFormat::I32 => open::<i32>(&dev, conf, q.clone()),
        f => Err(format!("The speakers use an unsupported format ({f})")),
    }?;
    out.play().map_err(|e| e.to_string())?;

    let mut cmd = proc::ffmpeg();
    cmd.args(["-fflags", "nobuffer", "-allowed_media_types", "audio"]).args(stream::input_args(url));
    cmd.args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = proc::spawn(&mut cmd).map_err(|e| e.to_string())?;
    let mut pipe = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let errs = std::thread::spawn(move || {
        let mut s = vec![];
        let _ = err.read_to_end(&mut s);
        String::from_utf8_lossy(&s).into_owned()
    });
    let max = rate as usize / 2;
    let q2 = q.clone();
    let reader = std::thread::spawn(move || {
        let mut b = [0u8; 4096];
        while pipe.read_exact(&mut b).is_ok() {
            let mut q = q2.lock().unwrap();
            q.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
            let extra = q.len().saturating_sub(max);
            q.drain(..extra); // stay close to live
        }
    });
    while !stop.load(Relaxed) && !reader.is_finished() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    if stop.load(Relaxed) {
        return Ok(());
    }
    let e = errs.join().unwrap_or_default();
    if e.contains("matches no streams") || e.contains("does not contain any stream") {
        return Err("This camera sends no sound".into());
    }
    Err(stream::explain(&e.lines().map(String::from).collect::<Vec<_>>(), password))
}

fn open<T: SizedSample + FromSample<f32>>(dev: &cpal::Device, conf: cpal::StreamConfig, q: Queue) -> Result<cpal::Stream, String> {
    let ch = conf.channels.max(1) as usize;
    dev.build_output_stream::<T, _, _>(
        conf,
        move |data: &mut [T], _| {
            let mut q = q.lock().unwrap();
            for f in data.chunks_mut(ch) {
                f.fill(T::from_sample(q.pop_front().unwrap_or(0.0)));
            }
        },
        |_| {},
        None,
    )
    .map_err(|e| e.to_string())
}
