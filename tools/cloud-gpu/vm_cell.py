"""Runs the job as a cell of the machine's notebook, the way a browser does.

Colab takes a machine with a card back after about 20 minutes when nothing is
connected to its notebook. Connecting from outside takes a websocket, which the
proxy of a Claude session does not carry; starting a kernel is plain HTTPS. So
cloud_gpu.py starts a kernel whose startup file calls `connect()`, and the
connection is made here, on the machine itself.

Nothing but what Jupyter brings along.
"""

from __future__ import annotations

import glob
import hashlib
import json
import os
import subprocess
import sys
import tarfile
import time
import uuid

NOTEBOOK = "localhost:8080"


def connect(job: str, sha: str) -> None:
    """In the kernel's startup: leave a client behind that sends the cell."""
    from ipykernel.connect import get_connection_file

    if os.path.exists(job):
        return
    kernel = os.path.basename(get_connection_file()).removeprefix("kernel-").removesuffix(".json")
    subprocess.Popen(
        [sys.executable, __file__, kernel, job, sha], start_new_session=True, stdin=subprocess.DEVNULL,
        stdout=open(job + "-cell.log", "w"), stderr=subprocess.STDOUT)


async def send_cell(kernel: str, job: str, sha: str) -> None:
    from tornado.websocket import websocket_connect

    session, cell = uuid.uuid4().hex, uuid.uuid4().hex
    ws = await websocket_connect(f"ws://{NOTEBOOK}/api/kernels/{kernel}/channels?session_id={session}")
    await ws.write_message(json.dumps({
        "channel": "shell", "parent_header": {}, "metadata": {},
        "header": {"msg_id": cell, "msg_type": "execute_request", "session": session,
                   "username": "", "version": "5.3"},
        "content": {"code": f"import gtopen_cell\ngtopen_cell.work({job!r}, {sha!r})", "silent": False,
                    "store_history": True, "user_expressions": {}, "allow_stdin": False}}))
    while (text := await ws.read_message()) is not None:
        msg = json.loads(text)
        if msg["header"]["msg_type"] == "execute_reply" and msg["parent_header"].get("msg_id") == cell:
            return


def work(job: str, sha: str) -> None:
    """The cell: unpack the job, start its runner and wait for it."""
    os.makedirs(job)
    try:
        data = b"".join(open(p, "rb").read() for p in sorted(glob.glob("/content/gtopen-part.*")))
        assert hashlib.sha256(data).hexdigest() == sha, "the job arrived damaged"
        with open(job + ".tar.xz", "wb") as f:
            f.write(data)
        with tarfile.open(job + ".tar.xz") as t:
            t.extractall(job, filter="data")
        # A process of its own, so it outlives whatever happens to the notebook.
        runner = subprocess.Popen([sys.executable, job + "/vm_runner.py"], start_new_session=True,
                                  stdout=open(job + "/runner.log", "w"), stderr=subprocess.STDOUT)
    except Exception as e:
        with open(job + "/status.json", "w") as f:
            json.dump({"state": "failed", "steps": [], "error": repr(e)}, f)
        raise
    while runner.poll() is None:
        time.sleep(20)
        print(".", end="", flush=True)


if __name__ == "__main__":
    import asyncio

    asyncio.run(send_cell(*sys.argv[1:]))
