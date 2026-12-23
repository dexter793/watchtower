//! ONVIF: the common language of network cameras. Finding them, asking for their
//! video addresses, and moving them.
use crate::config::{split_host, strip_login, Camera};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{DateTime, TimeZone, Utc};
use roxmltree::{Document, Node};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub ip: String,
    pub http_port: u16,
    pub name: String,
}

/// What happened during the last connection attempt, for "Copy details". Never contains the login.
static STEPS: Mutex<Vec<String>> = Mutex::new(vec![]);

fn note(s: impl Into<String>) {
    let mut v = STEPS.lock().unwrap();
    if v.len() < 200 {
        v.push(s.into());
    }
}

pub fn details() -> String {
    format!("WatchTower {}\n{}", env!("CARGO_PKG_VERSION"), STEPS.lock().unwrap().join("\n"))
}

fn unique() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.finish()
}

fn local_ips() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if a.ip.is_private() => Some((a.ip, a.netmask)),
            _ => None,
        })
        .collect()
}

/// Looks for cameras on the local network: asks politely (ONVIF), and checks which
/// neighbours have a video port open for cameras with ONVIF turned off.
pub fn discover() -> Vec<Found> {
    let ips = local_ips();
    let scan = {
        let ips = ips.clone();
        std::thread::spawn(move || scan_video_port(&ips))
    };
    let threads: Vec<_> = ips.iter().map(|(ip, _)| *ip).map(|ip| std::thread::spawn(move || ask(ip, &[Ipv4Addr::new(239, 255, 255, 250)]))).collect();
    let mut all: BTreeMap<Ipv4Addr, Found> = BTreeMap::new();
    for f in threads.into_iter().flat_map(|t| t.join().unwrap_or_default()) {
        if let Ok(ip) = f.ip.parse() {
            all.insert(ip, f);
        }
    }
    // Slow devices miss the general question: ask those by address.
    let hits = scan.join().unwrap_or_default();
    let shy: Vec<Ipv4Addr> = hits.iter().filter(|ip| !all.contains_key(ip)).copied().collect();
    if !shy.is_empty() {
        for f in ask(Ipv4Addr::UNSPECIFIED, &shy) {
            if let Ok(ip) = f.ip.parse() {
                all.insert(ip, f);
            }
        }
    }
    for ip in hits {
        all.entry(ip).or_insert_with(|| Found { ip: ip.to_string(), http_port: 80, name: "Camera".into() });
    }
    all.into_values().collect()
}

/// Asks from one of our addresses. Stops early when every single device asked has answered.
fn ask(ip: Ipv4Addr, to: &[Ipv4Addr]) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    let Ok(s) = UdpSocket::bind(SocketAddr::new(IpAddr::V4(ip), 0)) else { return out };
    let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
    let t = Instant::now();
    let mut sent = 0;
    let mut buf = [0u8; 16384];
    while t.elapsed() < Duration::from_millis(5000) && (to[0].is_multicast() || out.len() < to.len()) {
        if sent < 3 && t.elapsed() >= Duration::from_millis(sent * 1000) {
            sent += 1;
            let id = unique();
            let kind = if sent == 2 { "" } else { "<d:Types>dn:NetworkVideoTransmitter</d:Types>" };
            let msg = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:dn="http://www.onvif.org/ver10/network/wsdl"><e:Header><w:MessageID>uuid:{:08x}-0000-4000-8000-{:012x}</w:MessageID><w:To e:mustUnderstand="true">urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To><w:Action e:mustUnderstand="true">http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</w:Action></e:Header><e:Body><d:Probe>{kind}</d:Probe></e:Body></e:Envelope>"#,
                id as u32,
                id & 0xffff_ffff_ffff
            );
            for a in to {
                let _ = s.send_to(msg.as_bytes(), (*a, 3702));
            }
        }
        if let Ok((n, from)) = s.recv_from(&mut buf)
            && let Some(f) = parse_match(&String::from_utf8_lossy(&buf[..n]), from.ip())
            && !out.iter().any(|x| x.ip == f.ip)
        {
            out.push(f);
        }
    }
    out
}

fn parse_match(xml: &str, from: IpAddr) -> Option<Found> {
    let d = Document::parse(xml).ok()?;
    let addrs = text(d.root(), "XAddrs")?;
    if !addrs.contains("onvif") {
        return None; // printers and PCs answer this question too
    }
    // The sender is the camera; addresses inside the answer may be from another network.
    let ip = from.to_string();
    let port = addrs.split_whitespace().filter_map(split_http).find(|(h, _)| *h == ip).or_else(|| addrs.split_whitespace().find_map(split_http)).map_or(80, |x| x.1);
    let scopes = text(d.root(), "Scopes").unwrap_or_default();
    let scope = |k: &str| {
        let pre = format!("onvif://www.onvif.org/{k}/");
        scopes.split_whitespace().find_map(|s| s.strip_prefix(pre.as_str())).map(|s| s.replace("%20", " ").replace("%2F", "/").replace('_', " "))
    };
    let (name, hw) = (scope("name").unwrap_or_default(), scope("hardware").unwrap_or_default());
    let recorder = scopes.contains("type/Network%20Video%20Storage");
    let name = if recorder && !hw.is_empty() { String::new() } else { name };
    let name = match (name.is_empty(), hw.is_empty() || name.contains(&hw)) {
        (true, true) => "Camera".into(),
        (true, false) => hw,
        (false, true) => name,
        (false, false) => format!("{name} {hw}"),
    };
    let lenses = scope("VideoSourceNumber").and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
    let name = match lenses {
        _ if recorder => format!("{name} (recorder)"),
        0 | 1 => name,
        n => format!("{name} ({n} lenses)"),
    };
    Some(Found { ip, http_port: port, name })
}

fn split_http(u: &str) -> Option<(String, u16)> {
    let rest = u.strip_prefix("http://")?.split('/').next()?;
    match rest.rsplit_once(':') {
        Some((h, p)) => Some((h.into(), p.parse().ok()?)),
        None => Some((rest.into(), 80)),
    }
}

fn scan_video_port(ips: &[(Ipv4Addr, Ipv4Addr)]) -> Vec<Ipv4Addr> {
    let mut targets: Vec<Ipv4Addr> = vec![];
    for (ip, mask) in ips {
        // Only the nearest 254 addresses, even on larger networks.
        let mask = u32::from(*mask) | 0xffff_ff00;
        let base = u32::from(*ip) & mask;
        targets.extend((1..=254u32).map(|i| base | i).filter(|a| a & mask == base && *a != u32::from(*ip)).map(Ipv4Addr::from));
    }
    targets.sort();
    targets.dedup();
    let targets = std::sync::Mutex::new(targets);
    let hits = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..96 {
            s.spawn(|| {
                loop {
                    let Some(ip) = targets.lock().unwrap().pop() else { break };
                    if crate::net::connect(&ip.to_string(), 554, Duration::from_millis(1500)).is_some() {
                        hits.lock().unwrap().push(ip);
                    }
                }
            });
        }
    });
    hits.into_inner().unwrap()
}

fn text(n: Node, name: &str) -> Option<String> {
    n.descendants().find(|x| x.tag_name().name() == name).and_then(|x| x.text()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Denied,
    Other(String),
}

pub struct Client {
    agent: ureq::Agent,
    host: String,
    port: u16,
    user: String,
    pass: String,
    /// Camera clock minus ours: logins are refused when clocks differ.
    skew: chrono::Duration,
}

impl Client {
    pub fn new(host: &str, port: u16, user: &str, pass: &str) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
        let mut c = Self { agent, host: host.into(), port, user: user.into(), pass: pass.into(), skew: chrono::Duration::zero() };
        if let Some(t) = c.device_time() {
            c.skew = t - Utc::now();
        }
        c
    }

    fn device(&self) -> String {
        format!("http://{}:{}/onvif/device_service", self.host, self.port)
    }

    /// Cameras sometimes report an address from another network: keep the path, use the host that works.
    fn fix(&self, u: &str) -> String {
        match u.split_once("://").and_then(|(_, r)| r.split_once('/')) {
            Some((_, path)) => format!("http://{}:{}/{path}", self.host, self.port),
            None => u.into(),
        }
    }

    fn device_time(&self) -> Option<DateTime<Utc>> {
        let x = self.post(&self.device(), r#"<GetSystemDateAndTime xmlns="http://www.onvif.org/ver10/device/wsdl"/>"#, false).ok()?;
        let d = Document::parse(&x).ok()?;
        let u = d.descendants().find(|n| n.tag_name().name() == "UTCDateTime")?;
        let g = |k: &str| text(u, k)?.parse::<u32>().ok();
        Utc.with_ymd_and_hms(g("Year")? as i32, g("Month")?, g("Day")?, g("Hour")?, g("Minute")?, g("Second")?).single()
    }

    fn post(&self, url: &str, body: &str, login: bool) -> Result<String, Fail> {
        let head = if login && !self.user.is_empty() {
            let nonce = unique().to_le_bytes().into_iter().chain(unique().to_le_bytes()).collect::<Vec<u8>>();
            let created = (Utc::now() + self.skew).format("%Y-%m-%dT%H:%M:%SZ").to_string();
            let digest = password_digest(&nonce, &created, &self.pass);
            format!(
                r#"<s:Header><Security s:mustUnderstand="1" xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd"><UsernameToken><Username>{}</Username><Password Type="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordDigest">{digest}</Password><Nonce EncodingType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary">{}</Nonce><Created xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd">{created}</Created></UsernameToken></Security></s:Header>"#,
                escape(&self.user),
                B64.encode(&nonce)
            )
        } else {
            String::new()
        };
        let env = format!(r#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope">{head}<s:Body>{body}</s:Body></s:Envelope>"#);
        let send = || self.agent.post(url).header("Content-Type", "application/soap+xml; charset=utf-8").send(&env);
        // A lost answer on weak Wi-Fi deserves a second try. A refusal does not come through here.
        let mut r = send().or_else(|_| send()).map_err(|e| Fail::Other(e.to_string()))?;
        let code = r.status().as_u16();
        let t = r.body_mut().read_to_string().map_err(|e| Fail::Other(e.to_string()))?;
        if code == 401 || t.contains("NotAuthorized") || t.contains("FailedAuthentication") {
            return Err(Fail::Denied);
        }
        if code >= 400 {
            return Err(Fail::Other(format!("the camera answered with error {code}")));
        }
        Ok(t)
    }
}

fn password_digest(nonce: &[u8], created: &str, pass: &str) -> String {
    let mut h = Sha1::new();
    h.update(nonce);
    h.update(created.as_bytes());
    h.update(pass.as_bytes());
    B64.encode(h.finalize())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Asks a device for its video addresses and abilities. A camera gives one entry;
/// a recorder, or a camera with two lenses, gives one per picture source.
/// Also says how many picture sources the device claims to have, when it does.
pub fn describe(cam: &Camera) -> Result<(Vec<Camera>, Option<u32>), Fail> {
    let c = Client::new(&cam.host, cam.http_port, &cam.user, &cam.password);
    let caps = c.post(&c.device(), r#"<GetCapabilities xmlns="http://www.onvif.org/ver10/device/wsdl"><Category>All</Category></GetCapabilities>"#, true)?;
    let bad = |_| Fail::Other("the camera sent an answer WatchTower does not understand".into());
    let d = Document::parse(&caps).map_err(bad)?;
    let service = |k: &str| d.descendants().find(|n| n.tag_name().name() == k).and_then(|n| text(n, "XAddr")).map(|u| c.fix(&u));
    let media = service("Media").unwrap_or_else(|| c.device().replace("device_service", "media_service"));
    let ptz = service("PTZ");
    let sources = text(d.root(), "VideoSources").and_then(|t| t.parse().ok());
    note(format!("Device answers. Picture sources: {}", sources.map_or("not said".into(), |n: u32| n.to_string())));
    let profiles = c.post(&media, r#"<GetProfiles xmlns="http://www.onvif.org/ver10/media/wsdl"/>"#, true)?;
    let list = parse_profiles(&profiles).ok_or(Fail::Other("the camera did not list its video streams".into()))?;
    for p in &list {
        note(format!("Stream {} of source '{}', {}x{}", p.token, p.source, p.width, p.height));
    }
    let uri = |p: &Profile| -> Result<String, Fail> {
        let b = format!(
            r#"<GetStreamUri xmlns="http://www.onvif.org/ver10/media/wsdl"><StreamSetup><Stream xmlns="http://www.onvif.org/ver10/schema">RTP-Unicast</Stream><Transport xmlns="http://www.onvif.org/ver10/schema"><Protocol>RTSP</Protocol></Transport></StreamSetup><ProfileToken>{}</ProfileToken></GetStreamUri>"#,
            escape(&p.token)
        );
        let x = c.post(&media, &b, true)?;
        let d = Document::parse(&x).map_err(bad)?;
        let u = text(d.root(), "Uri").ok_or(Fail::Other("the camera gave no video address".into()))?;
        Ok(rehost(&u, &cam.host))
    };
    let mut model = String::new();
    if let Ok(info) = c.post(&c.device(), r#"<GetDeviceInformation xmlns="http://www.onvif.org/ver10/device/wsdl"/>"#, true)
        && let Ok(d) = Document::parse(&info)
    {
        model = [text(d.root(), "Manufacturer"), text(d.root(), "Model")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    }
    let mut out = vec![];
    for group in by_source(&list).into_iter().take(16) {
        let Some((main, sub)) = pick(&group) else { continue };
        // One empty channel must not hide the others.
        let main_url = match uri(main) {
            Ok(u) => u,
            Err(Fail::Denied) => return Err(Fail::Denied),
            Err(Fail::Other(e)) => {
                note(format!("Stream {}: no address ({e})", main.token));
                continue;
            }
        };
        out.push(Camera {
            main_url,
            sub_url: sub.and_then(|p| uri(p).ok()).unwrap_or_default(),
            profile: main.token.clone(),
            ptz: ptz.is_some() && main.ptz,
            ptz_url: ptz.clone().unwrap_or_default(),
            model: model.clone(),
            ..cam.clone()
        });
    }
    if out.is_empty() { Err(Fail::Other("the camera did not list its video streams".into())) } else { Ok((out, sources)) }
}

/// Streams that show the same picture belong together.
fn by_source(list: &[Profile]) -> Vec<Vec<Profile>> {
    let mut groups: Vec<Vec<Profile>> = vec![];
    for p in list {
        match groups.iter_mut().find(|g| g[0].source == p.source) {
            Some(g) => g.push(p.clone()),
            None => groups.push(vec![p.clone()]),
        }
    }
    groups
}

fn rehost(url: &str, host: &str) -> String {
    let (clean, _) = strip_login(url);
    let Some((_, port)) = split_host(&clean) else { return clean };
    let path = clean.split_once("://").and_then(|(_, r)| r.find('/').map(|i| r[i..].to_string())).unwrap_or_default();
    format!("rtsp://{host}:{port}{path}")
}

#[derive(Debug, Clone, PartialEq)]
struct Profile {
    token: String,
    source: String,
    width: u32,
    height: u32,
    ptz: bool,
}

fn parse_profiles(xml: &str) -> Option<Vec<Profile>> {
    let d = Document::parse(xml).ok()?;
    Some(
        d.descendants()
            .filter(|n| n.tag_name().name() == "Profiles")
            .filter_map(|p| {
                let enc = p.descendants().find(|n| n.tag_name().name() == "VideoEncoderConfiguration")?;
                let n = |k| text(enc, k).and_then(|t| t.parse().ok()).unwrap_or(0);
                Some(Profile {
                    token: p.attribute("token")?.into(),
                    source: text(p, "SourceToken").unwrap_or_default(),
                    width: n("Width"),
                    height: n("Height"),
                    ptz: p.descendants().any(|n| n.tag_name().name() == "PTZConfiguration"),
                })
            })
            .collect(),
    )
}

/// Largest picture for full screen, and a small one (near 704x576) for the grid.
fn pick(list: &[Profile]) -> Option<(&Profile, Option<&Profile>)> {
    let area = |p: &Profile| (p.width * p.height).max(1) as f32;
    let main = list.iter().rev().max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let far = |p: &Profile| (area(p) / (704.0 * 576.0)).ln().abs();
    let sub = list.iter().filter(|p| p.token != main.token && area(p) < area(main)).min_by(|a, b| far(a).total_cmp(&far(b)));
    Some((main, sub))
}

/// Usual (full, small) video addresses by brand, for devices with ONVIF switched off. N is the channel.
const USUAL: [(&str, &str); 3] = [
    ("/unicast/cN/s0/live", "/unicast/cN/s1/live"),                                                 // Uniview, Uniarch
    ("/Streaming/Channels/N01", "/Streaming/Channels/N02"),                                         // Hikvision, EZVIZ
    ("/cam/realmonitor?channel=N&subtype=0", "/cam/realmonitor?channel=N&subtype=1"), // Dahua, Imou
];

pub type Tried = (Camera, Result<Vec<u8>, String>);

/// Works out how to talk to a camera or recorder, then proves it by fetching a picture from each source.
pub fn setup(cam: &Camera) -> Result<Vec<Tried>, String> {
    use crate::stream::{DENIED, WRONG_ADDRESS};
    *STEPS.lock().unwrap() = vec![];
    let mut why = None;
    let reach = |port| (0..2).any(|_| crate::net::connect(&cam.host, port, Duration::from_secs(6)).is_some());
    let listed = if reach(cam.http_port) { describe(cam) } else { Err(Fail::Other(format!("port {} does not answer", cam.http_port))) };
    match listed {
        Ok((list, sources)) => {
            let mut tried = pictures(list);
            if let [(only, Ok(_))] = &tried[..]
                && sources != Some(1)
                && let Some(other) = second_lens(only, sources)
            {
                let r = test_picture(&other);
                // Say so when a lens the camera promised gives no picture.
                if r.is_ok() || sources.is_some() {
                    tried.push((other, r));
                }
            }
            if tried.iter().any(|t| t.1.is_ok()) {
                return Ok(tried);
            }
            why = tried.into_iter().find_map(|t| t.1.err());
            if why.as_deref() == Some(DENIED) {
                return Err(DENIED.into());
            }
        }
        // Recorders often have a separate login for this, so the video itself may still open.
        Err(Fail::Denied) => note("The device refused this login for its list of streams (ONVIF)"),
        Err(Fail::Other(e)) => note(format!("No list of streams (ONVIF): {e}")),
    }
    let at = |(main, sub): (&str, &str), n: u32| {
        let u = |p: &str| format!("rtsp://{}:554{}", cam.host, p.replace('N', &n.to_string()));
        Camera { main_url: u(main), sub_url: u(sub), ..cam.clone() }
    };
    let mut order = [0, 1, 2];
    if let Some(b) = brand(&cam.host) {
        order[..=b].rotate_right(1);
        note(format!("Its answers look like {}", ["Uniview", "Hikvision or EZVIZ", "Dahua"][b]));
    }
    for i in order {
        let brand = USUAL[i];
        let first = at(brand, 1);
        let r = test_picture(&first);
        match &r {
            // A refused login or a silent camera will not improve with another address,
            // and more wrong logins would lock the account.
            Err(e) if e == DENIED || e.contains("not answering") || e.contains("refused") => return Err(e.clone()),
            Err(e) if e == WRONG_ADDRESS => {
                why = why.or(Some(e.clone()));
                continue;
            }
            _ => {}
        }
        let mut tried = vec![(first, r)];
        if i == 1 {
            // This brand's recorders use the same addresses with other channel numbers. The first may be empty.
            for pair in [[2, 3], [4, 5], [6, 7], [8, 9]] {
                let more = pictures(pair.map(|n| at(brand, n)).to_vec());
                let end = more.iter().all(|t| t.1.is_err());
                tried.extend(more);
                if end {
                    break;
                }
            }
            while tried.len() > 1 && tried.last().is_some_and(|t| t.1.is_err()) {
                tried.pop();
            }
        }
        if tried.iter().any(|t| t.1.is_ok()) {
            return Ok(tried);
        }
        why = tried.into_iter().find_map(|t| t.1.err()).or(why);
    }
    Err(why.unwrap_or_default())
}

/// Recognises the maker from how it refuses a visitor, without using the login.
fn brand(host: &str) -> Option<usize> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;
    let mut s = std::net::TcpStream::connect_timeout(&(host, 554).to_socket_addrs().ok()?.next()?, Duration::from_secs(6)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(8))).ok()?;
    s.write_all(format!("DESCRIBE rtsp://{host}:554/Streaming/Channels/101 RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\n\r\n").as_bytes()).ok()?;
    let mut b = [0u8; 2048];
    let n = s.read(&mut b).ok()?;
    maker(&String::from_utf8_lossy(&b[..n]))
}

fn maker(answer: &str) -> Option<usize> {
    let has = |t: &str| answer.contains(t);
    if has("ClientUnAuthorized") {
        Some(0)
    } else if has("Login to ") {
        Some(2)
    } else if has("Embedded Net D") || has("401 ") && has("WWW-Authenticate: Digest") && has("WWW-Authenticate: Basic") {
        Some(1)
    } else {
        None
    }
}

/// Cameras with two lenses may list only the first one. The second then answers on the next
/// channel of the same address. Uniview must have promised it: its single-lens cameras
/// may answer there too, with the same picture.
fn second_lens(c: &Camera, sources: Option<u32>) -> Option<Camera> {
    let promised = sources.is_some_and(|n| n > 1);
    let next = |u: &str| {
        let u = u.split('?').next()?;
        [("/Streaming/Channels/10", "/Streaming/Channels/20", true), ("/ch1/", "/ch2/", true), ("/unicast/c1/", "/unicast/c2/", promised)]
            .iter()
            .find(|(a, _, ok)| *ok && u.contains(a))
            .map(|(a, b, _)| u.replacen(a, b, 1))
    };
    Some(Camera { main_url: next(&c.main_url)?, sub_url: next(&c.sub_url).unwrap_or_default(), ptz: false, ..c.clone() })
}

/// Tries each source, two at a time so a small recorder is not overwhelmed.
fn pictures(list: Vec<Camera>) -> Vec<Tried> {
    let mut out = vec![];
    for pair in list.chunks(2) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = pair.iter().map(|c| s.spawn(move || (c.clone(), test_picture(c)))).collect();
            out.extend(jobs.into_iter().filter_map(|j| j.join().ok()));
        });
    }
    out
}

/// One small PNG from the camera. Tries twice when the network, not the login or address, was the problem.
pub fn test_picture(cam: &Camera) -> Result<Vec<u8>, String> {
    use crate::stream::{DENIED, WRONG_ADDRESS};
    match picture_once(cam) {
        Err(e) if e != DENIED && e != WRONG_ADDRESS && !e.contains("refused") => picture_once(cam),
        r => r,
    }
}

fn picture_once(cam: &Camera) -> Result<Vec<u8>, String> {
    let dir = crate::config::data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("test-{:x}.png", unique()));
    let url = cam.main_auth();
    let mut cmd = crate::proc::ffmpeg();
    cmd.args(crate::stream::picture_args(&url));
    cmd.args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=640:-2", "-update", "1", "-y"]).arg(&out);
    let t = Instant::now();
    let r = crate::recorder::engine(cmd, Duration::from_secs(40), &cam.password);
    let png = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    let took = t.elapsed().as_secs_f32();
    let plain = strip_login(&cam.main_url).0;
    if let Err((e, lines)) = r {
        note(format!("{plain}: {e} ({took:.1} s)"));
        for l in lines.iter().rev().take(6).rev() {
            note(format!("    {}", hide(l, cam)));
        }
        return Err(e);
    }
    note(format!("{plain}: {} ({took:.1} s)", if png.is_ok() { "picture received" } else { "connected, no picture" }));
    png.map_err(|_| "The camera connected but sent no picture".into())
}

/// Removes the login from a line of the video engine.
fn hide(line: &str, cam: &Camera) -> String {
    let mut l = line.to_string();
    for p in [crate::config::encode(&cam.password), cam.password.clone()] {
        if !p.is_empty() {
            l = l.replace(&p, "***");
        }
    }
    l
}

const PTZ_NS: &str = "http://www.onvif.org/ver20/ptz/wsdl";

#[derive(Clone, Debug)]
pub enum Move {
    Go { x: f32, y: f32, zoom: f32 },
    Stop,
    Preset(String),
}

pub fn control(cam: &Camera, m: &Move) -> Result<(), Fail> {
    let c = Client::new(&cam.host, cam.http_port, &cam.user, &cam.password);
    let p = escape(&cam.profile);
    let body = match m {
        Move::Go { x, y, zoom } => format!(
            r#"<ContinuousMove xmlns="{PTZ_NS}"><ProfileToken>{p}</ProfileToken><Velocity><PanTilt xmlns="http://www.onvif.org/ver10/schema" x="{x:.2}" y="{y:.2}"/><Zoom xmlns="http://www.onvif.org/ver10/schema" x="{zoom:.2}"/></Velocity></ContinuousMove>"#
        ),
        Move::Stop => format!(r#"<Stop xmlns="{PTZ_NS}"><ProfileToken>{p}</ProfileToken><PanTilt>true</PanTilt><Zoom>true</Zoom></Stop>"#),
        Move::Preset(t) => format!(r#"<GotoPreset xmlns="{PTZ_NS}"><ProfileToken>{p}</ProfileToken><PresetToken>{}</PresetToken></GotoPreset>"#, escape(t)),
    };
    c.post(&cam.ptz_url, &body, true).map(|_| ())
}

pub fn presets(cam: &Camera) -> Vec<(String, String)> {
    let c = Client::new(&cam.host, cam.http_port, &cam.user, &cam.password);
    let b = format!(r#"<GetPresets xmlns="{PTZ_NS}"><ProfileToken>{}</ProfileToken></GetPresets>"#, escape(&cam.profile));
    let Ok(x) = c.post(&cam.ptz_url, &b, true) else { return vec![] };
    let Ok(d) = Document::parse(&x) else { return vec![] };
    d.descendants()
        .filter(|n| n.tag_name().name() == "Preset")
        .filter_map(|n| {
            let t = n.attribute("token")?.to_string();
            Some((t.clone(), text(n, "Name").unwrap_or(format!("Position {t}"))))
        })
        .take(24)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_matches_the_onvif_guide() {
        // Example values from the ONVIF Application Programmer's Guide.
        let nonce = B64.decode("LKqI6G/AikKCQrN0zqZFlg==").unwrap();
        assert_eq!(password_digest(&nonce, "2010-09-16T07:50:45Z", "userpassword"), "tuOSpGlFlIXsozq4HFNeeGeFLEI=");
    }

    #[test]
    fn picks_full_and_grid_streams() {
        let x = r#"<a xmlns:t="u"><t:Profiles token="m"><t:VideoEncoderConfiguration><t:Width>2560</t:Width><t:Height>1440</t:Height></t:VideoEncoderConfiguration><t:PTZConfiguration/></t:Profiles>
        <t:Profiles token="s"><t:VideoEncoderConfiguration><t:Width>720</t:Width><t:Height>576</t:Height></t:VideoEncoderConfiguration></t:Profiles>
        <t:Profiles token="x"><t:VideoEncoderConfiguration><t:Width>352</t:Width><t:Height>288</t:Height></t:VideoEncoderConfiguration></t:Profiles></a>"#;
        let l = parse_profiles(x).unwrap();
        let (m, s) = pick(&l).unwrap();
        assert_eq!((m.token.as_str(), m.ptz, s.unwrap().token.as_str()), ("m", true, "s"));
        assert_eq!(rehost("rtsp://a:b@192.168.1.13/unicast/c1/s0/live?x", "10.0.0.9"), "rtsp://10.0.0.9:554/unicast/c1/s0/live?x");
    }

    #[test]
    fn names_say_what_a_device_is() {
        let x = |scopes: &str| format!("<a><Scopes>{scopes}</Scopes><XAddrs>http://10.0.0.5:80/onvif/device_service</XAddrs></a>").replace("~", "onvif://www.onvif.org/");
        let name = |s: &str| parse_match(&x(s), "10.0.0.5".parse().unwrap()).unwrap().name;
        assert_eq!(name("~VideoSourceNumber/2 ~hardware/AB-2 ~name/AB-2"), "AB-2 (2 lenses)");
        assert_eq!(name("~VideoSourceNumber/1 ~hardware/AB-1 ~name/AB-1"), "AB-1");
        assert_eq!(name("~hardware/DS-1%2FN ~name/Embedded%20Net%20DVR ~type/Network%20Video%20Storage"), "DS-1/N (recorder)");
    }

    #[test]
    fn makers() {
        assert_eq!(maker("RTSP/1.0 401 ClientUnAuthorized\r\nWWW-Authenticate: Digest realm=\"x\""), Some(0));
        assert_eq!(maker("RTSP/1.0 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"Embedded Net DVR\""), Some(1));
        assert_eq!(maker("RTSP/1.0 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"a\"\r\nWWW-Authenticate: Basic realm=\"a\""), Some(1));
        assert_eq!(maker("RTSP/1.0 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"Login to 7A\""), Some(2));
        assert_eq!(maker("RTSP/1.0 404 Not Found"), None);
    }

    #[test]
    fn details_hide_the_login() {
        let c = Camera { password: "p@ss#1".into(), ..Default::default() };
        let l = hide("Error opening input file rtsp://admin:p%40ss%231@h/x p@ss#1", &c);
        assert!(!l.contains("p%40ss") && !l.contains("p@ss"), "{l}");
    }

    #[test]
    fn second_lens_addresses() {
        let c = |m: &str, s: &str| Camera { main_url: m.into(), sub_url: s.into(), ..Default::default() };
        let o = second_lens(&c("rtsp://h:554/Streaming/Channels/101?transportmode=unicast&profile=Profile_1", "rtsp://h:554/Streaming/Channels/102"), None).unwrap();
        assert_eq!((o.main_url.as_str(), o.sub_url.as_str()), ("rtsp://h:554/Streaming/Channels/201", "rtsp://h:554/Streaming/Channels/202"));
        assert_eq!(second_lens(&c("rtsp://h:554/h264/ch1/main/av_stream", ""), None).unwrap().main_url, "rtsp://h:554/h264/ch2/main/av_stream");
        let u = c("rtsp://h:554/unicast/c1/s0/live", "rtsp://h:554/unicast/c1/s1/live");
        assert!(second_lens(&u, None).is_none() && second_lens(&u, Some(1)).is_none());
        assert_eq!(second_lens(&u, Some(2)).unwrap().sub_url, "rtsp://h:554/unicast/c2/s1/live");
    }

    #[test]
    fn keeps_a_recorders_cameras_apart() {
        let p = |t: &str, src: &str, w: u32| format!("<Profiles token='{t}'><VideoSourceConfiguration><SourceToken>{src}</SourceToken></VideoSourceConfiguration><VideoEncoderConfiguration><Width>{w}</Width><Height>{}</Height></VideoEncoderConfiguration></Profiles>", w * 9 / 16);
        let x = format!("<a>{}{}{}{}</a>", p("1m", "v1", 1920), p("1s", "v1", 640), p("2m", "v2", 2560), p("2s", "v2", 704));
        let g = by_source(&parse_profiles(&x).unwrap());
        let picks: Vec<_> = g.iter().map(|g| pick(g).unwrap()).map(|(m, s)| (m.token.as_str(), s.unwrap().token.as_str())).collect();
        assert_eq!(picks, [("1m", "1s"), ("2m", "2s")]);
    }

    #[test]
    fn reads_discovery_answers() {
        let x = r#"<E><XAddrs>http://192.168.1.20:8000/onvif/device_service</XAddrs><Scopes>onvif://www.onvif.org/name/UNV onvif://www.onvif.org/hardware/IPC-B1</Scopes></E>"#;
        let f = parse_match(x, "192.168.1.20".parse().unwrap()).unwrap();
        assert_eq!(f, Found { ip: "192.168.1.20".into(), http_port: 8000, name: "UNV IPC-B1".into() });
        assert!(parse_match("<E><XAddrs>http://192.168.1.9:80/wsd</XAddrs></E>", "192.168.1.9".parse().unwrap()).is_none());
    }
}
