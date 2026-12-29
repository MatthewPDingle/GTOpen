import base64, json, subprocess, time, urllib.request
from pathlib import Path
OUT = Path(__file__).resolve().parent / "out"

def show(name):
    to = OUT / f"{name}.png"
    subprocess.run(["screencapture", "-x", to])
    subprocess.run(["sips", "-Z", "1200", to], stdout=subprocess.DEVNULL)
    print(f"PICTURE {name} {base64.b64encode(to.read_bytes()).decode()}", flush=True)

def sh(*a):
    try:
        r = subprocess.run(a, capture_output=True, text=True, timeout=20)
    except subprocess.TimeoutExpired:
        return print("$", *a[:3], "-> too slow", flush=True)
    print("$", *a[:3], "->", r.returncode, r.stdout.strip()[:600], r.stderr.strip()[:600], flush=True)

def wd(method, path, body=None):
    q = urllib.request.Request("http://127.0.0.1:4444" + path, None if body is None else json.dumps(body).encode(), {"Content-Type": "application/json"}, method=method)
    try:
        return json.loads(urllib.request.urlopen(q, timeout=90).read())["value"]
    except urllib.error.HTTPError as e:
        print("wd", path, e.read().decode()[:600]); return None

sh("hdiutil", "attach", OUT / "GTOpen.dmg", "-nobrowse")
sh("ditto", "/Volumes/GTOpen/GTOpen.app", "/Applications/GTOpen.app")
sh("open", "/Applications/GTOpen.app"); time.sleep(20)
show("first")
sh("pkill", "Safari"); time.sleep(3)
sh("pgrep", "-l", "Safari$")
sh("open", "/Applications/GTOpen.app"); time.sleep(12)
sh("pgrep", "-l", "Safari$"); show("second")
sh("open", "-a", "Google Chrome", "--args", "--no-first-run", "--no-default-browser-check", "http://127.0.0.1:3737/"); time.sleep(12); show("chrome")
sh("pkill", "Safari")
sh("sudo", "safaridriver", "--enable")
d = subprocess.Popen(["safaridriver", "-p", "4444"]); time.sleep(3)
s = wd("POST", "/session", {"capabilities": {"alwaysMatch": {"browserName": "safari"}}})
if s:
    p = "/session/" + s["sessionId"]
    wd("POST", p + "/window/rect", {"width": 1300, "height": 850})
    wd("POST", p + "/url", {"url": "http://127.0.0.1:3737/"}); time.sleep(6)
    print("TEXT", wd("POST", p + "/execute/sync", {"script": "return JSON.stringify({t:document.title,b:document.body.innerText.slice(0,500),v:navigator.userAgent,ver:document.getElementById('app-version').innerText})", "args": []}))
    pic = wd("GET", p + "/screenshot")
    if pic: print("PICTURE driver", pic)
    show("driverscreen")
    wd("DELETE", p)
d.terminate()
sh("osascript", "-e", 'tell application "GTOpen" to quit'); time.sleep(3); show("quit")
sh("pgrep", "-fl", "GTOpen")
