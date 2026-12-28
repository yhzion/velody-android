"""Run under the preload with a moved clock: what Python reads and how long its waits take in real time."""

import asyncio
import datetime
import json
import os
import queue
import select
import socket
import subprocess
import threading
import time


def real(wait):
    start = (
        os.times().elapsed
    )  # the kernel's own count, which the preload does not move
    wait()
    return round(os.times().elapsed - start, 2)


def socket_timeout():
    one, two = socket.socketpair()
    with one, two:
        one.settimeout(0.2)
        try:
            one.recv(1)
        except TimeoutError:
            pass


def empty_queue():
    try:
        queue.Queue().get(timeout=0.2)
    except queue.Empty:
        pass


def child():
    try:
        subprocess.run(["sleep", "3"], stdin=subprocess.DEVNULL, timeout=0.2)
    except subprocess.TimeoutExpired:
        pass


read = {
    "time": time.time(),
    "monotonic": time.monotonic(),
    "now": datetime.datetime.now(datetime.timezone.utc).timestamp(),
}
waits = {
    "sleep": real(lambda: time.sleep(0.2)),
    "event": real(lambda: threading.Event().wait(0.2)),
    "queue": real(empty_queue),
    "asyncio": real(lambda: asyncio.run(asyncio.sleep(0.2))),
    "socket": real(socket_timeout),
    "select": real(lambda: select.select([], [], [], 0.2)),  # guard: buffered-select: a bare wait, on nothing
    "subprocess": real(child),
}
print(json.dumps({"read": read, "waits": waits}))
