//! Is the camera itself reachable? Separates network trouble from video trouble.
use crate::config::Camera;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Health {
    /// Milliseconds, or 0 when not measured.
    pub ms: AtomicU32,
    pub sent: AtomicU32,
    pub lost: AtomicU32,
    pub reachable: AtomicBool,
    stop: AtomicBool,
}

pub struct Probe(pub Arc<Health>);

impl Drop for Probe {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

impl Probe {
    pub fn start(cam: &Camera) -> Self {
        let h = Arc::new(Health::default());
        let (h2, addr) = (h.clone(), cam.stream_addr());
        std::thread::spawn(move || {
            let Some(addr) = addr else { return };
            while !h2.stop.load(Relaxed) {
                let r = connect(&addr.0, addr.1, Duration::from_secs(3));
                h2.sent.fetch_add(1, Relaxed);
                h2.reachable.store(r.is_some(), Relaxed);
                match r {
                    Some(d) => h2.ms.store((d.as_millis() as u32).max(1), Relaxed),
                    None => {
                        h2.ms.store(0, Relaxed);
                        h2.lost.fetch_add(1, Relaxed);
                    }
                }
                for _ in 0..50 {
                    if h2.stop.load(Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        });
        Self(h)
    }
}

pub fn connect(host: &str, port: u16, limit: Duration) -> Option<Duration> {
    let a = (host, port).to_socket_addrs().ok()?.next()?;
    let t = Instant::now();
    TcpStream::connect_timeout(&a, limit).ok().map(|_| t.elapsed())
}
