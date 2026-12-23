"""Simulated cameras for the tests: python3 rig.py <ffmpeg> <mediamtx> [port]
Runs until stopped. Video on the port (8654), control on the next one: /down and /up unplug and plug the cameras back in.
The same port answers ONVIF questions like a camera with a motor, and lists the moves it was told at /moves."""
import calendar, http.server, os, re, socket, subprocess, sys, tempfile, threading, time, hashlib, base64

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
    for n in range(1, 5):
        for k, s in (("main", 0), ("sub", 1)):
            procs.append(subprocess.Popen([ff, "-v", "error", "-re", "-stream_loop", "-1", "-i", os.path.join(here, f"cam{n}-{k}.mkv"),
                "-c", "copy", "-f", "rtsp", "-rtsp_transport", "tcp", f"rtsp://127.0.0.1:{port}/cam{n}/unicast/c1/s{s}/live"], stdin=subprocess.DEVNULL))
    time.sleep(1.5)
    if any(p.poll() is not None for p in procs): sys.exit("a simulated camera did not start")

def down():
    for p in procs: p.kill()
    for p in procs: p.wait()
    procs.clear()

NS = 'xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:t="http://www.onvif.org/ver10/schema"'
def answer(q):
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
    if "GetProfiles" in q:
        p = lambda n, w, h: f'<t:Profiles token="{n}"><t:VideoEncoderConfiguration><t:Resolution><t:Width>{w}</t:Width><t:Height>{h}</t:Height></t:Resolution></t:VideoEncoderConfiguration><t:PTZConfiguration token="z"/></t:Profiles>'
        return p("s", 640, 360) + p("m", 1920, 1080)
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
        with lock:
            if self.path == "/down": down()
            if self.path == "/up": up()
        self.out(200, ",".join(moves))
    def do_POST(self):
        a = answer(self.rfile.read(int(self.headers["Content-Length"])).decode())
        if a is None: return self.out(400, f"<s:Envelope {NS}><s:Body><s:Fault>ter:NotAuthorized</s:Fault></s:Body></s:Envelope>")
        self.out(200, f"<s:Envelope {NS}><s:Body>{a}</s:Body></s:Envelope>")

up()
print("ready", flush=True)
try: http.server.ThreadingHTTPServer(("127.0.0.1", port + 1), H).serve_forever()
finally: down()
