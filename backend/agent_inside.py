#!/usr/bin/env python3
"""The first thing that runs in a box, and what starts the agent there. It starts nothing when it is not in a box.

    agent_inside.py <model> [<model> ...]      the prompt comes on stdin, the answer goes to stdout

The agent speaks HTTP to 127.0.0.1:9000; that is carried to the one socket that leads out, the broker of the box (``agent_box.py``)."""

import os
import shutil
import socket
import subprocess
import sys
import threading

BROKER, PORT = "/run/broker.sock", 9000
OMP = "/opt/velody/omp"
TOOLS = ["bash", "read", "write", "edit", "grep", "glob", "eval", "task", "wait"]  # of omp's own; its web search would only say that there is no way out
ACTS = ["place", "move", "delete", "mail", "cal_add", "telegram", "command", "mac_place", "tab_say", "tab_close", "tab_new"]  # of agent_tools.mjs
PRIVATE_ACTS = ["cal_add", "cal_change", "cal_delete", "mail", "mail_move"]  # of a job that reads his mail or calendar


def outside() -> str:
    """Why this is no box; "" when it is one."""
    with open("/proc/self/status") as status:
        about = dict(line.rstrip("\n").split(":\t", 1) for line in status if ":\t" in line)
    if about.get("NoNewPrivs") != "1" or int(about["CapEff"], 16) or about.get("Seccomp") != "2":
        return "privileges can be had"
    if [name for _, name in socket.if_nameindex()] != ["lo"]:
        return "there is a network"
    if os.listdir("/home") != ["agent"] or os.path.exists("/root") or os.path.exists("/etc/shadow"):
        return "somebody's home is here"
    if os.listdir("/run") != ["broker.sock"]:
        return "other services can be reached"
    if any(os.access(place, os.W_OK) for place in ("/usr", "/opt/velody", "/in", "/opt/velody/agent_tools.mjs")):
        return "programs can be changed"
    if os.path.exists("/sys/kernel") or len([pid for pid in os.listdir("/proc") if pid.isdecimal()]) > 4:
        return "other programs can be seen"
    return ""


def carry(source: socket.socket, target: socket.socket) -> None:
    try:
        while piece := source.recv(1 << 16):
            target.sendall(piece)
    except OSError:
        pass
    for end in (source, target):
        try:
            end.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def bridge(listening: socket.socket) -> None:
    while True:
        inner, _ = listening.accept()
        outer = socket.socket(socket.AF_UNIX)
        try:
            outer.connect(BROKER)
        except OSError:
            inner.close()
            continue
        threading.Thread(target=carry, args=(inner, outer), daemon=True).start()
        threading.Thread(target=carry, args=(outer, inner), daemon=True).start()


def main(models: list[str]) -> int:
    if why := outside():
        print(f"no box: {why}", file=sys.stderr)
        return 97
    listening = socket.create_server(("127.0.0.1", PORT))
    threading.Thread(target=bridge, args=(listening,), daemon=True).start()
    os.makedirs("/home/agent/.omp/agent", exist_ok=True)
    for name in ("models.yml", "config.yml"):
        shutil.copy(f"/opt/velody/{name}", "/home/agent/.omp/agent/")
    prompt, goes_on = sys.stdin.buffer.read(), any(name.endswith(".jsonl") for name in os.listdir("/session"))
    reach, code = os.environ["VELODY_REACH"].split(","), 1
    acts = PRIVATE_ACTS if {"mail_search", "calendar_events"} & set(reach) else ACTS
    tools = ",".join([*TOOLS, *(name for name in reach if name != "propose"), *(acts if "propose" in reach else [])])
    for model in models:  # the next one goes on where one has given up without an answer
        # guard: child-timeout: the box itself is ended from outside after LONGEST_S (agent_jobs.py)
        done = subprocess.run([OMP, "-p", "--model", f"velody/{model}", "--thinking", os.environ["VELODY_THINKING"], "--auto-approve", "--tools", tools, "--no-title", "--no-lsp", "--offline", "--wait-async", "--no-extensions", "--no-skills",
                               "--no-rules", "--no-context-files", "--trusted-extension", "/opt/velody/agent_tools.mjs", "--append-system-prompt", "/opt/velody/system.md", "--session-dir", "/session",
                               *(["--continue"] if goes_on else [])], input=prompt, stdout=subprocess.PIPE)
        if done.returncode == 0 and done.stdout.strip():
            sys.stdout.buffer.write(done.stdout)
            return 0
        code, goes_on = done.returncode or 1, any(name.endswith(".jsonl") for name in os.listdir("/session"))
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
