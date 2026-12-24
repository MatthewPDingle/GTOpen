#!/usr/bin/env python3
"""Sign in to Colab once, on your own computer, for cloud_gpu.py.

    python tools/cloud-gpu/sign_in.py

Opens Google's sign-in page in your browser. The key it gets can use Colab and
see which account it is, nothing else in your Google account. It goes to your
clipboard, not to the screen; README.md says where to paste it.
Needs only Python. To take the key back: myaccount.google.com/connections.
"""

import base64
import hashlib
import http.server
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import webbrowser

# The program identity Google's own Colab command line tool signs in with.
CLIENT = ("https://raw.githubusercontent.com/googlecolab/google-colab-cli/"
          "main/src/colab_cli/oauth_config.json")
COLAB = "https://www.googleapis.com/auth/colaboratory"
SCOPES = ["openid", "https://www.googleapis.com/auth/userinfo.email", COLAB]


def fetch(url, form=None, headers=None):
    data = urllib.parse.urlencode(form).encode() if form else None
    req = urllib.request.Request(url, data=data, headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.read().decode()
    except urllib.error.HTTPError as e:
        sys.exit(f"{url.split('?')[0]} answered {e.code}: {e.read().decode(errors='replace')[:400]}")


def ask_google(client):
    """The one-time code Google sends to this computer after you press Allow."""
    got = {}

    class Page(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(self.path).query))
            if "code" in q or "error" in q:
                got.update(q)
            body = b"<h2>Done. Go back to the window you started this from.</h2>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = http.server.HTTPServer(("localhost", 0), Page)
    back = f"http://localhost:{server.server_port}/"
    state, proof = secrets.token_urlsafe(24), secrets.token_urlsafe(48)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(proof.encode()).digest()).rstrip(b"=")
    url = client["auth_uri"] + "?" + urllib.parse.urlencode({
        "client_id": client["client_id"], "redirect_uri": back, "response_type": "code",
        "scope": " ".join(SCOPES), "access_type": "offline", "prompt": "consent",
        "state": state, "code_challenge": challenge.decode(), "code_challenge_method": "S256"})
    print("Opening Google's sign-in page. Pick the account with your Gemini plan,")
    print("tick the box for Colab if there is one, and press Allow.")
    print("\nIf no page opens, open this address yourself:\n" + url + "\n", flush=True)
    webbrowser.open(url)
    while not got:
        server.handle_request()
    server.server_close()
    if got.get("state") != state or "code" not in got:
        sys.exit(f"Google did not sign you in: {got.get('error', 'the answer was not for this sign-in')}")
    return got["code"], back, proof


# Windows' own clipboard, asked directly. In a process of its own, because a
# mistake in here would end Python and lose the key.
WINDOWS_COPY = """
import ctypes, sys, time
from ctypes import wintypes as w
text = sys.stdin.read()
u, k = ctypes.WinDLL('user32', use_last_error=True), ctypes.WinDLL('kernel32', use_last_error=True)
u.OpenClipboard.argtypes = [w.HWND]
u.SetClipboardData.argtypes, u.SetClipboardData.restype = [w.UINT, w.HANDLE], w.HANDLE
k.GlobalAlloc.argtypes, k.GlobalAlloc.restype = [w.UINT, ctypes.c_size_t], w.HGLOBAL
k.GlobalLock.argtypes, k.GlobalLock.restype = [w.HGLOBAL], w.LPVOID
k.GlobalUnlock.argtypes = [w.HGLOBAL]
data = ctypes.create_unicode_buffer(text)
for _ in range(30):
    if u.OpenClipboard(None):
        break
    time.sleep(0.1)
else:
    sys.exit(1)
u.EmptyClipboard()
h = k.GlobalAlloc(2, ctypes.sizeof(data))
p = k.GlobalLock(h)
ctypes.memmove(p, data, ctypes.sizeof(data))
k.GlobalUnlock(h)
ok = u.SetClipboardData(13, h)
u.CloseClipboard()
sys.exit(0 if ok else 1)
"""


def copy(text):
    if os.name == "nt":
        system = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32")
        tools = [[sys.executable, "-c", WINDOWS_COPY], [os.path.join(system, "clip.exe")]]
    else:
        tools = [["pbcopy"], ["wl-copy"], ["xclip", "-selection", "clipboard"]]
    for tool in tools:
        try:
            subprocess.run(tool, input=text.encode(), check=True, timeout=20,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return True
        except (OSError, subprocess.SubprocessError):
            continue
    return False


def hand_over(key):
    """The key to the person, who has just signed in and should not have to again."""
    if copy(key):
        print("The key is on your clipboard. Paste it into the settings, never into a chat.")
        input("When you have saved it there, press Enter here to clear the clipboard. ")
        copy(" ")
        return
    folder = tempfile.mkdtemp()  # readable by this user only
    path = os.path.join(folder, "colab-key.txt")
    try:
        with open(path, "w") as f:
            f.write(key)
        print("The clipboard did not take the key, so it opens as a text file instead:\n" + path)
        print("Select all of it, copy it, and paste it into the settings, never into a chat.")
        if os.name == "nt":
            os.startfile(path)
        input("When you have saved it there, press Enter here to delete the file. ")
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main():
    client = json.loads(fetch(CLIENT))["installed"]
    code, back, proof = ask_google(client)
    token = json.loads(fetch(client["token_uri"], {
        "client_id": client["client_id"], "client_secret": client["client_secret"],
        "code": code, "redirect_uri": back, "grant_type": "authorization_code",
        "code_verifier": proof}))
    if COLAB not in token.get("scope", "").split():
        sys.exit("The box for Colab was not ticked. Run this again and tick it.")
    units = fetch("https://colab.research.google.com/tun/m/ccu-info?authuser=0", headers={
        "Authorization": "Bearer " + token["access_token"], "Accept": "application/json",
        "X-Colab-Client-Agent": "colab-cli"})
    units = json.loads(units.removeprefix(")]}'\n"))["currentBalance"]
    print(f"\nSigned in. This account has {units:,.0f} Colab units.")
    hand_over(token["refresh_token"])


if __name__ == "__main__":
    main()
