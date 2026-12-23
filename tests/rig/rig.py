"""Simulated cameras for the tests: python3 rig.py <ffmpeg> <mediamtx> [port]
Runs until stopped. Video on the port (8654), control on the next one: /down and /up unplug and plug the cameras back in.
The same port answers ONVIF questions like a camera with a motor, and lists the moves it was told at /moves.
The port after that answers like a recorder with four channels, the first one empty,
the next like a two-lens camera that lists only its first lens,
and the one after like a camera on very slow Wi-Fi, whose video comes through a slow relay on the port after it.
/updates answers like the GitHub releases page. UPDATE_FILE is the setup file it offers."""
import calendar, http.server, json, os, queue, re, socket, subprocess, sys, tempfile, threading, time, hashlib, base64

ff, mtx = map(os.path.abspath, sys.argv[1:3])
port = int(sys.argv[3]) if len(sys.argv) > 3 else 8654
here = os.path.dirname(os.path.abspath(__file__))
procs, moves, lock = [], [], threading.Lock()

def up():
    if procs: return
    procs.append(subprocess.Popen([mtx, os.path.join(here, "mediamtx.yml")], cwd=tempfile.mkdtemp(),
        env={**os.environ, "MTX_RTSPADDRESS": f"127.0.0.1:{port}"}))
    for _ in range(100):
        try: socket.create_connection(("127.0.0.1", port), 1).close(); break
        except OSError: time.sleep(0.1)
    else: sys.exit("the camera server did not start")
    paths = [(f"cam{n}-{k}", f"cam{n}/unicast/c1/s{s}/live") for n in range(1, 5) for k, s in (("main", 0), ("sub", 1))]
    # One camera with two lenses, addressed like EZVIZ and Hikvision.
    paths += [(f"cam{n}-{k}", f"Streaming/Channels/{lens}0{s}") for lens, n in ((1, 3), (2, 4)) for k, s in (("main", 1), ("sub", 2))]
    for clip, path in paths:
        procs.append(subprocess.Popen([ff, "-v", "error", "-re", "-stream_loop", "-1", "-i", os.path.join(here, f"{clip}.mkv"),
                "-c", "copy", "-f", "rtsp", "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{port}/{path}"], stdin=subprocess.DEVNULL))
    time.sleep(1.5)
    if any(p.poll() is not None for p in procs): sys.exit("a simulated camera did not start")

def down():
    for p in procs: p.kill()
    for p in procs: p.wait()
    procs.clear()

LAG = 1.0  # seconds, each way
def relay():
    """Passes video traffic on, late, like weak Wi-Fi."""
    def pump(a, b):
        q = queue.Queue()
        def late():
            while True:
                t, d = q.get()
                time.sleep(max(0, t + LAG - time.time()))
                try: b.sendall(d) if d else b.shutdown(socket.SHUT_WR)
                except OSError: return
                if not d: return
        threading.Thread(target=late, daemon=True).start()
        while True:
            try: d = a.recv(65536)
            except OSError: d = b""
            q.put((time.time(), d))
            if not d: return
    s = socket.create_server(("127.0.0.1", port + 5))
    while True:
        a, _ = s.accept()
        try: b = socket.create_connection(("127.0.0.1", port), 5)
        except OSError: a.close(); continue
        for x, y in ((a, b), (b, a)): threading.Thread(target=pump, args=(x, y), daemon=True).start()

def setup_file():
    p = os.environ.get("UPDATE_FILE")
    return open(p, "rb").read() if p else b"MZ pretend setup file" * 9000

NS = 'xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:t="http://www.onvif.org/ver10/schema"'
def answer(q, recorder=False, lenses=False, slow=False):
    if "GetSystemDateAndTime" in q:
        g = time.gmtime(time.time() - 7200)  # a camera whose clock is two hours off
        return f"<UTCDateTime><t:Time><t:Hour>{g.tm_hour}</t:Hour><t:Minute>{g.tm_min}</t:Minute><t:Second>{g.tm_sec}</t:Second></t:Time><t:Date><t:Year>{g.tm_year}</t:Year><t:Month>{g.tm_mon}</t:Month><t:Day>{g.tm_mday}</t:Day></t:Date></UTCDateTime>"
    f = lambda k: re.search(rf"<{k}[^>]*>([^<]*)</{k}>", q)
    if not f("Username"): return None
    want = hashlib.sha1(base64.b64decode(f("Nonce")[1]) + f("Created")[1].encode() + b"t3st@p#ss").digest()
    made = calendar.timegm(time.strptime(f("Created")[1], "%Y-%m-%dT%H:%M:%SZ"))
    if f("Username")[1] != "testcam" or base64.b64decode(f("Password")[1]) != want or abs(made - (time.time() - 7200)) > 60: return None
    if "GetCapabilities" in q:
        return "<t:Media><t:XAddr>http://192.168.99.9:80/onvif/media_service</t:XAddr></t:Media><t:PTZ><t:XAddr>http://192.168.99.9:80/onvif/ptz_service</t:XAddr></t:PTZ>"
    if recorder and "GetProfiles" in q:
        # Four sources; nothing is plugged into the first.
        p = lambda n, k, w, h: f'<t:Profiles token="{n}{k}"><t:VideoSourceConfiguration><t:SourceToken>v{n}</t:SourceToken></t:VideoSourceConfiguration><t:VideoEncoderConfiguration><t:Resolution><t:Width>{w}</t:Width><t:Height>{h}</t:Height></t:Resolution></t:VideoEncoderConfiguration></t:Profiles>'
        return "".join(p(n, "m", 1920, 1080) + p(n, "s", 640, 360) for n in range(1, 5))
    if recorder and "GetStreamUri" in q:
        n, k = re.search(r">(\d)([ms])<", q).groups()
        return f"<t:Uri>rtsp://127.0.0.1:{port}/{'empty' if n == '1' else 'cam' + n}/unicast/c1/s{0 if k == 'm' else 1}/live</t:Uri>"
    if "GetProfiles" in q:
        p = lambda n, w, h: f'<t:Profiles token="{n}"><t:VideoEncoderConfiguration><t:Resolution><t:Width>{w}</t:Width><t:Height>{h}</t:Height></t:Resolution></t:VideoEncoderConfiguration><t:PTZConfiguration token="z"/></t:Profiles>'
        return p("s", 640, 360) + p("m", 1920, 1080)
    if slow and "GetStreamUri" in q:
        return f"<t:Uri>rtsp://127.0.0.1:{port + 5}/cam1/unicast/c1/s{0 if '>m<' in q else 1}/live</t:Uri>"
    if lenses and "GetStreamUri" in q:
        return f"<t:Uri>rtsp://127.0.0.1:{port}/Streaming/Channels/10{1 if '>m<' in q else 2}?transportmode=unicast</t:Uri>"
    if "GetStreamUri" in q:
        s = 0 if ">m<" in q else 1
        return f"<t:Uri>rtsp://127.0.0.1:{port}/cam1/unicast/c1/s{s}/live</t:Uri>"
    if "GetDeviceInformation" in q: return "<Manufacturer>TEST</Manufacturer><Model>IPC-1</Model>"
    if "GetPresets" in q: return '<t:Preset token="1"><t:Name>Door</t:Name></t:Preset>'
    for m in ("ContinuousMove", "GotoPreset", "Stop"):
        if "<" + m in q: moves.append(m); return "<ok/>"
    return ""

class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def out(self, code, t):
        b = t.encode(); self.send_response(code); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self):
        if self.path == "/updates/latest":
            f = setup_file()
            return self.out(200, json.dumps({"tag_name": "v99.0.0", "assets": [{"name": "WatchTower-Setup.exe", "size": len(f),
                "digest": "sha256:" + hashlib.sha256(f).hexdigest(), "browser_download_url": f"http://127.0.0.1:{port + 1}/updates/v99.0.0/WatchTower-Setup.exe"}]}))
        if self.path.startswith("/updates/"):
            f = setup_file()
            self.send_response(200); self.send_header("Content-Length", str(len(f))); self.end_headers(); self.wfile.write(f)
            return
        with lock:
            if self.path == "/down": down()
            if self.path == "/up": up()
        self.out(200, ",".join(moves))
    def do_POST(self):
        q, kind = self.rfile.read(int(self.headers["Content-Length"])).decode(), self.server.server_port - port
        if kind == 4: time.sleep(8 if "GetProfiles" in q else 1)
        a = answer(q, kind == 2, kind == 3, kind == 4)
        if a is None: return self.out(400, f"<s:Envelope {NS}><s:Body><s:Fault>ter:NotAuthorized</s:Fault></s:Body></s:Envelope>")
        self.out(200, f"<s:Envelope {NS}><s:Body>{a}</s:Body></s:Envelope>")

up()
print("ready", flush=True)
threading.Thread(target=relay, daemon=True).start()
for extra in (2, 3, 4):
    threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", port + extra), H).serve_forever, daemon=True).start()
try: http.server.ThreadingHTTPServer(("127.0.0.1", port + 1), H).serve_forever()
finally: down()
