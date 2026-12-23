//! Whole-engine tests against the simulated cameras in tests/rig. They run when WATCHTOWER_RIG is set to its port.
use crate::config::{Camera, Config};
use crate::events::{Kind, Log};
use crate::stream::{Spec, Status, Stream};
use crate::{onvif, player, recorder};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn on() -> bool {
    std::env::var_os("WATCHTOWER_RIG").is_some()
}

fn port() -> u16 {
    std::env::var("WATCHTOWER_RIG").ok().and_then(|p| p.parse().ok()).unwrap_or(8654)
}

fn cam(n: u64) -> Camera {
    let u = |s| format!("rtsp://127.0.0.1:{}/cam{n}/unicast/c1/s{s}/live", port());
    Camera { id: n, name: format!("Test {n}"), host: "127.0.0.1".into(), user: "testcam".into(), password: "t3st@p#ss".into(), main_url: u(0), sub_url: u(1), ..Default::default() }
}

fn spec(c: &Camera, url: String, log: Option<Arc<Log>>) -> Spec {
    Spec { cam: c.id, name: c.name.clone(), url, password: c.password.clone(), max_width: 1920, hw: false, motion: Some(0.5), log }
}

fn wait(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed().as_secs() < secs, "waited {secs} s for: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn get(path: &str) -> String {
    ureq::get(format!("http://127.0.0.1:{}{path}", port() + 1)).call().unwrap().body_mut().read_to_string().unwrap()
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wt-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn live_h264_and_h265_with_motion() {
    if !on() { return }
    let ctx = egui::Context::default();
    let streams: Vec<_> = [cam(1).main_auth(), cam(2).main_auth(), cam(4).grid_auth()].into_iter().map(|u| Stream::start(spec(&cam(1), u, None), ctx.clone())).collect();
    for (s, size) in streams.iter().zip([[1920, 1080], [1920, 1080], [640, 480]]) {
        wait("live picture", 20, || s.status() == Status::Live);
        assert_eq!(s.frame.lock().unwrap().as_ref().unwrap().resolution(), size);
        wait("motion", 10, || s.moving(Duration::from_secs(5)));
        wait("frame rate", 10, || (12..=18).contains(&s.fps.load(Relaxed)));
    }
}

#[test]
fn wrong_password_is_tried_once() {
    if !on() { return }
    let c = Camera { password: "nope".into(), ..cam(1) };
    let s = Stream::start(spec(&c, c.main_auth(), None), egui::Context::default());
    wait("denied", 20, || s.status() == Status::Denied);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(s.status(), Status::Denied, "it must not keep trying");
}

#[test]
fn onvif_setup_and_movement() {
    if !on() { return }
    let ask = Camera { main_url: String::new(), sub_url: String::new(), http_port: port() + 1, ..cam(1) };
    let mut found = onvif::setup(&ask).unwrap();
    assert_eq!(found.len(), 1);
    let (mut c, png) = found.remove(0);
    let png = png.unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert!(c.main_url.ends_with("/cam1/unicast/c1/s0/live") && c.sub_url.ends_with("/s1/live"), "{c:?}");
    assert!(c.ptz && c.model == "TEST IPC-1");
    assert_eq!(onvif::presets(&c), [("1".to_string(), "Door".to_string())]);
    onvif::control(&c, &onvif::Move::Go { x: 0.5, y: 0.0, zoom: 0.0 }).unwrap();
    onvif::control(&c, &onvif::Move::Stop).unwrap();
    assert_eq!(get("/moves"), "ContinuousMove,Stop");
    c.password = "nope".into();
    assert_eq!(onvif::describe(&c), Err(onvif::Fail::Denied));
}

/// A recorder whose first channel is empty, with cameras on the other three.
#[test]
fn recorder_gives_every_camera() {
    if !on() { return }
    let ask = Camera { main_url: String::new(), sub_url: String::new(), http_port: port() + 2, ..cam(1) };
    let found = onvif::setup(&ask).unwrap();
    assert_eq!(found.iter().map(|f| f.1.is_ok()).collect::<Vec<_>>(), [false, true, true, true]);
    for (n, (c, _)) in found.iter().enumerate().skip(1) {
        let n = n + 1;
        assert!(c.main_url.contains(&format!("/cam{n}/")) && c.main_url.ends_with("/s0/live"), "{}", c.main_url);
        assert!(c.sub_url.contains(&format!("/cam{n}/")) && c.sub_url.ends_with("/s1/live"), "{}", c.sub_url);
    }
}

/// A camera with two lenses that only mentions the first.
#[test]
fn finds_the_second_lens() {
    if !on() { return }
    let ask = Camera { main_url: String::new(), sub_url: String::new(), http_port: port() + 3, ..cam(1) };
    let found = onvif::setup(&ask).unwrap();
    assert!(found.iter().all(|f| f.1.is_ok()));
    let end = |u: &str| u.rsplit('/').next().unwrap().split('?').next().unwrap().to_string();
    let paths: Vec<_> = found.iter().map(|f| (end(&f.0.main_url), end(&f.0.sub_url))).collect();
    assert_eq!(paths, [("101".into(), "102".into()), ("201".into(), "202".into())]);
}

/// Every answer comes seconds late, as on weak Wi-Fi.
#[test]
fn waits_for_a_slow_camera() {
    if !on() { return }
    let ask = Camera { main_url: String::new(), sub_url: String::new(), http_port: port() + 4, ..cam(1) };
    let t = Instant::now();
    let found = onvif::setup(&ask).unwrap();
    assert!(found.len() == 1 && found[0].1.is_ok());
    assert!(t.elapsed() > Duration::from_secs(12), "the camera was not slow");
    let c = &found[0].0;
    let s = Stream::start(spec(c, c.grid_auth(), None), egui::Context::default());
    wait("live picture", 40, || s.status() == Status::Live);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!((s.status(), s.drops.load(Relaxed)), (Status::Live, 0));
}

#[test]
fn record_play_export_snapshot() {
    if !on() { return }
    let ctx = egui::Context::default();
    let root = temp("rec");
    let log = Arc::new(Log::open());
    let c = cam(1);
    let live = Stream::start(spec(&c, c.grid_auth(), None), ctx.clone());
    let cfg = Config { storage: root.clone(), ..Default::default() };
    let r = recorder::Recorder::start(c.clone(), &cfg, live.0.clone(), log, ctx.clone());
    r.0.manual.store(true, Relaxed);
    wait("recording", 20, || r.0.active.load(Relaxed));
    std::thread::sleep(Duration::from_secs(9));
    r.0.manual.store(false, Relaxed);
    wait("recording to stop", 10, || !r.0.active.load(Relaxed));

    let segs = recorder::segments(&recorder::camera_dir(&root, &c), chrono::Local::now().date_naive());
    assert_eq!(segs.len(), 1, "{segs:?}");
    let s = &segs[0];
    assert!((6.0..20.0).contains(&(s.end - s.start)), "{s:?}");

    let p = player::Player::open(&s.path, 2.0, 1.0, false, ctx.clone());
    wait("playback", 10, || p.position() > 3.0);
    assert_eq!(p.frame.lock().unwrap().as_ref().unwrap().resolution(), [1920, 1080]);
    let still = player::Player::open(&s.path, 4.0, 1.0, true, ctx.clone());
    wait("still picture", 10, || still.ended.load(Relaxed));
    assert!(still.frame.lock().unwrap().is_some());

    let out = root.join("it's a clip.mp4");
    recorder::export(&segs, s.start + 2.0, s.start + 6.0, &out).unwrap();
    let info = String::from_utf8(crate::proc::ffmpeg().args(["-loglevel", "info", "-i"]).arg(&out).stderr(std::process::Stdio::piped()).output().unwrap().stderr).unwrap();
    assert!(info.contains("h264") && info.contains("aac"), "{info}");

    let jpg = recorder::snapshot(&c, &root.join("snaps")).unwrap();
    let b = std::fs::read(jpg).unwrap();
    assert!(b.len() > 5000 && b.starts_with(&[0xff, 0xd8]));
    // Windows cannot delete files that are still open: close the players first.
    drop((p, still, r, live));
    wait("files to be released", 10, || std::fs::remove_dir_all(&root).is_ok());
}

/// Unplugs every camera, so it runs on its own (see tests/run.sh).
#[test]
#[ignore]
fn comes_back_after_an_outage() {
    if !on() { return }
    let ctx = egui::Context::default();
    let root = temp("outage");
    let log = Arc::new(Log::open());
    let c = Camera { id: 77, ..cam(3) };
    let s = Stream::start(spec(&c, c.grid_auth(), Some(log.clone())), ctx.clone());
    let r = recorder::Recorder::start(c.clone(), &Config { storage: root.clone(), ..Default::default() }, s.0.clone(), log.clone(), ctx);
    r.0.manual.store(true, Relaxed);
    wait("live and recording", 20, || s.status() == Status::Live && r.0.active.load(Relaxed));
    std::thread::sleep(Duration::from_secs(3));
    get("/down");
    wait("the drop to be noticed", 15, || matches!(s.status(), Status::Lost(_)) && !r.0.active.load(Relaxed));
    std::thread::sleep(Duration::from_secs(3));
    get("/up");
    wait("live and recording again", 30, || s.status() == Status::Live && r.0.active.load(Relaxed));
    assert_eq!(s.drops.load(Relaxed), 1);
    let kinds: Vec<_> = log.recent(50, |e| e.cam == 77 && matches!(e.kind, Kind::Online | Kind::Offline)).iter().map(|e| e.kind).collect();
    assert_eq!(kinds[..3], [Kind::Online, Kind::Offline, Kind::Online]);
    drop((r, s));
    wait("files to be released", 10, || std::fs::remove_dir_all(&root).is_ok());
}

/// Clicks through the real interface like a person would. Moves cameras, so it has its own rig.
#[test]
#[ignore]
fn clicks_through_the_interface() {
    if !on() { return }
    use crate::app::{App, Page};
    use egui_kittest::{kittest::Queryable, Harness};
    type H = Harness<'static, Option<App>>;
    let _ = std::fs::remove_dir_all(crate::config::data_dir());
    let root = temp("ui");
    let mut c = Config { storage: root.join("rec"), snapshots: root.join("snap"), ..Default::default() };
    for n in 1..=3 {
        c.cameras.push(Camera { ptz: n == 1, ptz_url: format!("http://127.0.0.1:{}/onvif/ptz_service", port() + 1), profile: "m".into(), http_port: port() + 1, ..cam(n) });
    }
    c.save().unwrap();
    let mut h: H = Harness::builder().with_size([1280.0, 800.0]).build_ui_state(
        |ui, app: &mut Option<App>| match app {
            Some(a) => a.draw(ui),
            None => *app = Some(App::new(ui.ctx().clone())), // fonts arrive with the next pass
        },
        None,
    );
    fn until(h: &mut H, what: &str, secs: u64, f: impl Fn(&App) -> bool) {
        let t = Instant::now();
        loop {
            h.step();
            if f(h.state().as_ref().unwrap()) { return }
            let d = h.state().as_ref().unwrap().dialog.as_ref().map(|d| (&d.cam.host, &d.cam.main_url, &d.cam.user, d.cam.password.len(), d.testing, &d.error));
            assert!(t.elapsed().as_secs() < secs, "waited {secs} s for: {what}; dialog: {d:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    fn click(h: &mut H, label: &str) {
        h.run_steps(6); // let the layout settle
        h.get_by_label(label).click();
        h.run_steps(3);
    }
    fn fill(h: &mut H, label: &str, text: &str) {
        click(h, label);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.step();
        h.get_by_label(label).type_text(text);
        h.run_steps(2);
    }
    h.step();
    until(&mut h, "all cameras online", 20, |a| a.cams.len() == 3 && a.cams.iter().all(|c| c.online()));

    // One camera: full quality, record, snapshot, move, back.
    click(&mut h, "Open Test 1");
    until(&mut h, "full quality", 20, |a| a.open == Some(1) && a.cams[0].big.tex.as_ref().is_some_and(|t| t.resolution()[0] == 1920));
    click(&mut h, "Record");
    until(&mut h, "recording", 20, |a| a.cams[0].recording());
    click(&mut h, "Snapshot");
    until(&mut h, "snapshot file", 20, |a| std::fs::read_dir(&a.cfg.snapshots).is_ok_and(|d| d.count() == 1));
    until(&mut h, "saved positions", 10, |a| a.presets.is_some());
    let at = h.get_by_label("Left").rect().center();
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
    h.run_steps(4);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
    h.run_steps(4);
    click(&mut h, "Door");
    until(&mut h, "camera moves in order", 10, |_| get("/moves") == "ContinuousMove,Stop,GotoPreset");
    std::thread::sleep(Duration::from_secs(4));
    click(&mut h, "Stop recording");
    until(&mut h, "recording to stop", 10, |a| !a.cams[0].recording());
    h.key_press(egui::Key::Escape);
    until(&mut h, "back to the grid", 5, |a| a.open.is_none());

    // Recordings play.
    click(&mut h, "Recordings");
    until(&mut h, "recordings", 10, |a| a.page == Page::Recordings && a.recs.showing().0 == 1);
    let start = h.state().as_ref().unwrap().recs.showing().1;
    click(&mut h, "Play or pause (Space)");
    until(&mut h, "playback to advance", 10, |a| a.recs.showing().1 > start + 1.0);

    // Adding a camera: a wrong password is explained, the right one works.
    click(&mut h, "Cameras");
    click(&mut h, "Add camera");
    until(&mut h, "search to finish", 30, |a| a.dialog.as_ref().is_some_and(|d| !d.searching));
    fill(&mut h, "Camera address", &format!("rtsp://127.0.0.1:{}/cam4/unicast/c1/s0/live", port()));
    fill(&mut h, "User name", "testcam");
    fill(&mut h, "Password", "wrong");
    click(&mut h, "Connect");
    until(&mut h, "the refusal", 25, |a| a.dialog.as_ref().is_some_and(|d| d.error.as_ref().is_some_and(|e| e.contains("Wrong user name"))));
    fill(&mut h, "Password", "t3st@p#ss");
    click(&mut h, "Connect");
    until(&mut h, "the connection", 25, |a| a.dialog.as_ref().is_some_and(|d| d.proven.is_some()));
    // The cursor is already in the name box: just type.
    h.run_steps(30);
    h.event(egui::Event::Text("Back office".into()));
    h.run_steps(6);
    // The dialog's own button comes after the one on the page behind it.
    h.get_all_by_label("Add camera").last().unwrap().click();
    until(&mut h, "the new camera online", 20, |a| a.dialog.is_none() && a.cams.len() == 4 && a.cams[3].online());
    let saved = Config::load();
    assert_eq!((saved.cameras[3].name.as_str(), saved.cameras[3].password.as_str()), ("Back office", "t3st@p#ss"));

    // A camera with two lenses: both are added in one go.
    click(&mut h, "Add camera");
    until(&mut h, "search to finish", 30, |a| a.dialog.as_ref().is_some_and(|d| !d.searching));
    fill(&mut h, "Camera address", "127.0.0.1");
    fill(&mut h, "User name", "testcam");
    fill(&mut h, "Password", "t3st@p#ss");
    let web = port() + 3;
    h.state_mut().as_mut().unwrap().dialog.as_mut().unwrap().cam.http_port = web;
    click(&mut h, "Connect");
    until(&mut h, "both lenses", 40, |a| a.dialog.as_ref().is_some_and(|d| d.sources.len() == 2));
    click(&mut h, "Add 2 cameras");
    until(&mut h, "both lenses online", 20, |a| a.dialog.is_none() && a.cams.len() == 6 && a.cams[4..].iter().all(|c| c.online()));
    let ids: std::collections::BTreeSet<_> = h.state().as_ref().unwrap().cfg.cameras.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), 6);

    // Removing asks first.
    h.run_steps(6);
    h.get_all_by_label("Remove camera").nth(1).unwrap().click();
    h.run_steps(8);
    assert_eq!(h.state().as_ref().unwrap().cams.len(), 6);
    h.get_all_by_label("Remove camera").last().unwrap().click();
    until(&mut h, "removal", 5, |a| a.cams.len() == 5 && a.cfg.cameras.iter().all(|c| c.id != 2));

    // An update is found and offered.
    click(&mut h, "Settings");
    h.run_steps(6);
    h.get_by_label("Check for updates").scroll_to_me();
    click(&mut h, "Check for updates");
    until(&mut h, "the update", 15, |a| matches!(&a.update, crate::update::State::Available(r) if r.version == "99.0.0"));
    h.run_steps(6);
    h.get_by_label("Update now");
    h.get_by_role_and_label(egui::Role::CheckBox, "Fill the tiles").scroll_to_me();

    // A setting is saved straight away.
    h.run_steps(6);
    h.get_by_role_and_label(egui::Role::CheckBox, "Fill the tiles").click();
    h.run_steps(3);
    assert!(Config::load().fill_tiles);
    click(&mut h, "Activity");
    h.run_steps(2);
    drop(h);
    std::thread::sleep(Duration::from_secs(1));
    let _ = std::fs::remove_dir_all(root);
}
