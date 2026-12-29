import base64, http.server, json, subprocess, threading, time, urllib.request
from pathlib import Path
OUT = Path(__file__).resolve().parent / "out"

def sh(*a):
    try:
        r = subprocess.run(a, capture_output=True, text=True, timeout=25)
    except subprocess.TimeoutExpired:
        return print("$", *a[:3], "-> too slow", flush=True)
    print("$", *a[:3], "->", r.returncode, r.stdout.strip()[-300:], r.stderr.strip()[:300], flush=True)

def wd(method, path, body=None):
    q = urllib.request.Request("http://127.0.0.1:4444" + path, None if body is None else json.dumps(body).encode(), {"Content-Type": "application/json"}, method=method)
    try:
        return json.loads(urllib.request.urlopen(q, timeout=60).read())["value"]
    except Exception as e:
        print("wd", path, e, getattr(e, "read", lambda: b"")()[:400]); return None

def picture(name, raw):
    to = OUT / f"{name}.png"; to.write_bytes(raw)
    subprocess.run(["sips", "-Z", "700", to], stdout=subprocess.DEVNULL)
    print(f"PICTURE {name} {base64.b64encode(to.read_bytes()).decode()}", flush=True)

PAGES = {
    "/plain": "<body style='font:30px sans-serif'><h1>Plain page</h1><button>Button</button><div style='background:red;width:300px;height:100px'></div>",
    "/dark": "<body style='font:30px sans-serif;background:#141414;color:#eee'><h1>Dark page</h1><div style='background:green;width:300px;height:100px'></div>",
}
class Pages(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        text = ("<!doctype html><html>" + PAGES.get(self.path, "")).encode()
        self.send_response(200); self.send_header("Content-Type", "text/html"); self.send_header("Content-Length", str(len(text))); self.end_headers(); self.wfile.write(text)
    def log_message(self, *a): pass
threading.Thread(target=http.server.HTTPServer(("127.0.0.1", 8000), Pages).serve_forever, daemon=True).start()

sh("sw_vers"); sh("sysctl", "-n", "machdep.cpu.brand_string", "hw.memsize")
sh("system_profiler", "SPDisplaysDataType")
sh("hdiutil", "attach", OUT / "GTOpen.dmg", "-nobrowse")
sh("ditto", "/Volumes/GTOpen/GTOpen.app", "/Applications/GTOpen.app")
sh("open", "-g", "/Applications/GTOpen.app"); time.sleep(12)
sh("pkill", "Safari"); sh("sudo", "safaridriver", "--enable")
d = subprocess.Popen(["safaridriver", "-p", "4444"]); time.sleep(3)
s = wd("POST", "/session", {"capabilities": {"alwaysMatch": {"browserName": "safari"}}})
p = "/session/" + s["sessionId"]
wd("POST", p + "/window/rect", {"width": 1300, "height": 850})
def js(text): return wd("POST", p + "/execute/sync", {"script": text, "args": []})
def go(name, url, wait=4):
    wd("POST", p + "/url", {"url": url}); time.sleep(wait); snap(name)
def snap(name):
    pic = wd("GET", p + "/screenshot")
    if pic: picture(name, base64.b64decode(pic))
go("plain", "http://127.0.0.1:8000/plain")
go("dark", "http://127.0.0.1:8000/dark")
go("gtopen", "http://127.0.0.1:3737/", 6)
print("STATE", js("const c=getComputedStyle(document.body),h=document.querySelector('header'),r=h.getBoundingClientRect();return JSON.stringify({ua:navigator.userAgent,hid:document.hidden,vis:document.visibilityState,op:c.opacity,cv:c.visibility,hdr:[r.x,r.y,r.width,r.height],hop:getComputedStyle(h).opacity,at:document.elementFromPoint(60,20)?.outerHTML.slice(0,120),fonts:document.fonts.status,iw:innerWidth,ih:innerHeight,dpr:devicePixelRatio})"))
js("const s=document.createElement('style');s.id='t';s.textContent='*,*::before,*::after{animation:none!important;transition:none!important}';document.head.append(s)"); time.sleep(1); snap("noanim")
js("document.getElementById('t').textContent+='*{position:static!important}'"); time.sleep(1); snap("nosticky")
js("document.querySelectorAll('link[rel=stylesheet],style').forEach(e=>e.disabled=true)"); time.sleep(1); snap("nocss")
js("document.body.innerHTML='<h1 style=\"color:red\">Only this</h1>'"); time.sleep(1); snap("onlythis")
wd("DELETE", p); d.terminate()
