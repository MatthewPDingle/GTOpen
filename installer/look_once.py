import base64, subprocess, sys, time
from pathlib import Path
OUT = Path(__file__).resolve().parent / "out"

def show(name):
    to = OUT / f"{name}.png"
    if sys.platform == "win32":
        ps(f"""Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            $a = [System.Windows.Forms.SystemInformation]::VirtualScreen
            $p = New-Object System.Drawing.Bitmap $a.Width, $a.Height
            [System.Drawing.Graphics]::FromImage($p).CopyFromScreen($a.Location, [System.Drawing.Point]::Empty, $a.Size)
            $p.Save('{to}')""")
    else:
        subprocess.run(["screencapture", "-x", to])
        subprocess.run(["sips", "-Z", "1400", to], stdout=subprocess.DEVNULL)
    print(f"PICTURE {name} {base64.b64encode(to.read_bytes()).decode()}", flush=True)

def ps(text):
    subprocess.run(["powershell", "-NoProfile", "-Command", text])

def keys(what):
    ps(f"""$s = New-Object -ComObject WScript.Shell; $s.AppActivate('Setup - GTOpen'); Start-Sleep 1; $s.SendKeys('{what}')""")

if sys.platform == "win32":
    subprocess.run(["reg", "add", r"HKLM\SOFTWARE\Policies\Microsoft\Edge", "/v", "HideFirstRunExperience", "/t", "REG_DWORD", "/d", "1", "/f"])
    subprocess.run(["taskkill", "/im", "msedge.exe", "/f"])
    ps("(New-Object -ComObject Shell.Application).MinimizeAll()")
    subprocess.Popen([OUT / "GTOpen-Setup.exe"])
    time.sleep(8); show("setup1")
    keys("%i"); time.sleep(3); show("setup2")
    time.sleep(15); show("setup3")
    keys("%f"); time.sleep(20); show("app")
    ps("(New-Object -ComObject Shell.Application).MinimizeAll()"); time.sleep(2); show("desktop")
else:
    disk = OUT / "disk"
    subprocess.run(["open", OUT / "GTOpen.dmg"]); time.sleep(8); show("dmg")
    subprocess.run(["ditto", "/Volumes/GTOpen/GTOpen.app", "/Applications/GTOpen.app"])
    subprocess.run(["open", "/Applications/GTOpen.app"]); time.sleep(25); show("app")
    subprocess.run(["open", "/Applications/GTOpen.app"]); time.sleep(5); show("again")
