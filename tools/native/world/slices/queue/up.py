"""The other end of the line in a sealed world, started by both sides alike. It says ``ready`` once it listens, and ends when its
standard input does.

    python3 -B up.py TREE real DIR PORT                 the tree's own velody-queue, with made-up systemd programs
    python3 -B up.py TREE made DIR PORT             a made-up queue that does what DIR/scenario.json says, and writes DIR/seen.json
"""

import hashlib
import hmac
import json
import os
import socket
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any


def key_of(token_file):
    return hmac.digest(token_file.read_bytes().strip(), b"velody-queue-key-v1", "sha256")


def real(tree, room, port):
    for name, text in (("systemctl", "#!/bin/sh\ncase \" $* \" in *' list-units '*) echo '[]';; esac\n"),
                       ("systemd-run", "#!/bin/sh\nexec sleep 600\n")):
        (room / name).write_text(text)
        (room / name).chmod(0o755)
    (room / "data").mkdir()
    (room / "xdg").mkdir()
    env = {"HOME": os.environ["HOME"], "PATH": f"{room}:/usr/bin:/bin", "LANG": "C.UTF-8", "XDG_RUNTIME_DIR": str(room / "xdg"),
           "VELODY_QUEUE_HOME": str(room / "data"), "VELODY_QUEUE_PORT": str(port), "VELODY_QUEUE_UNIT_PREFIX": "world-q",
           "VELODY_GATEWAY_TOKEN_FILE": str(Path.home() / ".config/velody/gateway.token"),
           **{name: os.environ[name] for name in ("LD_PRELOAD", "VELODY_WORLD_CLOCK") if name in os.environ}}  # a request is signed for a time
    log = open(room / "log", "wb")
    child = subprocess.Popen([str(tree / "backend/queue/target/release/velody-queue")], env=env, stdin=subprocess.DEVNULL,
                             stdout=log, stderr=log)
    for _ in range(500):
        if child.poll() is not None:
            sys.exit(f"velody-queue ended: {(room / 'log').read_text()[-800:]}")
        try:
            socket.create_connection(("127.0.0.1", port), 0.2).close()
            break
        except OSError:
            time.sleep(0.02)
    print("ready", flush=True)
    sys.stdin.read()
    child.kill()
    child.wait()


def made(room, port, scenario):
    token = Path.home() / ".config/velody/gateway.token"
    key = key_of(token) if token.exists() and token.read_bytes().strip() else b"no-key"
    plain = token.read_bytes().strip() if token.exists() else b""
    seen = {"connections": [], "token_on_the_wire": False}
    lock = threading.Lock()

    def note():
        with lock:
            (room / "seen.part").write_text(json.dumps(seen, ensure_ascii=False))
            os.replace(room / "seen.part", room / "seen.json")

    def head_of(connection, buffer):
        while b"\r\n\r\n" not in buffer:
            more = connection.recv(65536)
            if not more:
                return None, buffer
            buffer += more
        head, _, rest = buffer.partition(b"\r\n\r\n")
        return head, rest

    def serve(connection, number, answers):
        record: dict[str, Any] = {"requests": []}
        seen["connections"].append(record)
        buffer = b""
        try:
            connection.settimeout(20)
            for answer in answers + [{"proof": "wrong"}] * 4:
                head, buffer = head_of(connection, buffer)
                if head is None:
                    break
                lines = head.decode("latin-1").split("\r\n")
                fields = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines[1:])}
                length = int(fields.get("content-length", 0))
                while len(buffer) < length:
                    more = connection.recv(65536)
                    if not more:
                        break
                    buffer += more
                body, buffer = buffer[:length], buffer[length:]
                for secret in (plain, key, key.hex().encode()):
                    if secret and (secret in head or secret in body):
                        seen["token_on_the_wire"] = True
                method, target, _ = lines[0].split(" ", 2)
                nonce, stamp = fields.get("x-velody-nonce", ""), fields.get("x-velody-time", "")
                text = "\n".join(("velody-queue-request-v1", method, target, stamp, nonce, hashlib.sha256(body).hexdigest()))
                signed = fields.get("authorization") == "Velody-Queue " + hmac.digest(key, text.encode(), "sha256").hex()
                stamped = stamp.isdigit() and abs(int(stamp) - time.time()) < 30
                record["requests"].append({
                    "line": lines[0], "signed": signed and stamped and len(nonce) == 32 and nonce[12] == "4" and nonce[16] in "89ab",
                    # in the order they came; what differs by nature is left out
                    "headers": [[n, "*" if n in ("x-velody-nonce", "x-velody-time", "authorization") else v.replace(str(port), "PORT")]
                                for n, v in fields.items()],
                    "body": body.decode("utf-8", "replace")})
                note()
                how = answer.get("how", "ok")
                if how == "eof":
                    break
                if how == "reset":
                    connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                    break
                if how == "silent":
                    time.sleep(answer.get("after", 6))
                    break
                if how == "late":
                    time.sleep(answer.get("after", 3))
                proof = hmac.digest(key, f"velody-queue-answer-v1\n{nonce}".encode(), "sha256").hex()
                proof = {"right": proof, "wrong": "0" * 64, "upper": proof.upper(), "none": None,
                         "stale": hmac.digest(key, b"velody-queue-answer-v1\nx", "sha256").hex()}[answer.get("proof", "right")]
                said = answer.get("body", "{}")
                said = ("x" * answer["size"] if "size" in answer else said).encode("utf-8", "surrogateescape")
                if "raw" in answer:
                    out = answer["raw"].encode("latin-1")
                else:
                    headers = [] if proof is None else [f"{answer.get('proof_name', 'x-velody-proof')}: {answer.get('pad', '')}{proof}"]
                    headers += answer.get("headers", [])
                    declared = answer.get("length", "right")
                    if "chunks" in answer:
                        headers.append(f"transfer-encoding: {answer.get('encoding', 'chunked')}")
                        said = b"".join(b"%x\r\n%s\r\n" % (len(c.encode()), c.encode()) for c in answer["chunks"]) + answer.get("tail", "0\r\n\r\n").encode()
                    elif declared != "none":
                        headers.append(f"content-length: {len(said) if declared == 'right' else declared}")
                    out = (answer.get("status", "HTTP/1.1 200 OK") + "\r\n" + "".join(h + "\r\n" for h in headers) + "\r\n").encode("latin-1") + said
                if how == "pieces":
                    for at in range(0, len(out), 7):
                        connection.sendall(out[at:at + 7])
                        time.sleep(0.005)
                else:
                    connection.sendall(out)
                if how == "close_after":
                    break
            else:
                record["more"] = True
        except OSError:
            pass  # how a client lets a connection go is not compared
        finally:
            connection.close()
            note()

    listener = socket.create_server(("127.0.0.1", port), backlog=16)

    def accept():
        for number in range(64):
            connection, _ = listener.accept()
            answers = scenario[number] if number < len(scenario) else [{"proof": "wrong"}]
            threading.Thread(target=serve, args=(connection, number, answers), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    note()
    print("ready", flush=True)
    sys.stdin.read()


if __name__ == "__main__":
    tree, kind, room, port = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]), int(sys.argv[4])
    if kind == "real":
        real(tree, room, port)
    else:
        made(room, port, json.loads((room / "scenario.json").read_text()))
