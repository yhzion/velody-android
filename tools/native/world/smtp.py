"""The made-up mail server: greets, STARTTLS with the run's authority, AUTH, envelope, the message, QUIT. A case answers with

    {"method": "SMTP", "host": "smtp.gmail.com", "port": 587, "times": 1,
     "auth": 535, "refuse": {"a@b.example": 550}, "data": 554, "how": "silent"|"cut"|"late", "after": 1.0}

What was said is recorded as one request: ``path`` is the port, ``body`` the commands in order, AUTH as user and password (made up,
all of them), the message as its headers and parts, without what differs from run to run (date, id, boundaries, transfer encoding).
A port no entry takes, or another name than the entry's ``host`` asked for in TLS, is unexpected."""

import base64
import email
import email.policy
import re
import socket

PORTS = (25, 465, 587)


class Line:
    def __init__(self, connection):
        self.connection, self.held = connection, b""

    def read(self):
        while b"\r\n" not in self.held:
            more = self.connection.recv(65536)
            if not more or len(self.held) > 1 << 22:
                raise OSError("the client left")
            self.held += more
        line, _, self.held = self.held.partition(b"\r\n")
        return line

    def say(self, code, *texts):
        texts = texts or ("made up",)
        said = "".join(f"{code}{'-' if number + 1 < len(texts) else ' '}{text}\r\n" for number, text in enumerate(texts))
        self.connection.sendall(said.encode())


def unbase(text):
    return base64.b64decode(text).decode("utf-8", "replace")


def message(data):
    """A message as what he would read of it."""
    mail = email.message_from_bytes(data, policy=email.policy.default)
    said: dict = {name: [str(one.addr_spec) for one in mail[name].addresses] for name in ("from", "to", "cc", "bcc") if mail[name]}
    said["subject"] = str(mail["subject"] or "")
    said["parts"] = []
    for part in mail.walk():
        if part.is_multipart():
            continue
        content = part.get_payload(decode=True)
        content = content if isinstance(content, bytes) else b""
        try:
            text = content.decode("utf-8").replace("\r\n", "\n")
        except UnicodeDecodeError:
            text = {"b64": base64.b64encode(content).decode()}
        said["parts"].append({"type": part.get_content_type(), "filename": part.get_filename(), "content": text})
    return said


def serve(outside, connection, port):
    """One line of a mail client, from the greeting to its end."""
    with outside.lock:
        number = outside.case
        entry = next((one for one in outside.table if one.get("method") == "SMTP" and one.get("port", 587) == port and one["left"] != 0), None)
        if entry is not None and entry["left"] is not None:
            entry["left"] -= 1
        record = {"host": entry.get("host", "?") if entry else "?", "tls": False, "method": "SMTP", "path": str(port), "headers": [], "body": []}
        if entry is None:
            record["unexpected"] = True
        outside.records.append(record)
    if entry is None:
        connection.sendall(b"554 not in the table\r\n")
        return
    said, began = record["body"], outside.clock()
    try:
        how = entry.get("how")
        if how in ("silent", "late"):
            outside.wait(connection, 30.0 if how == "silent" else entry.get("after", 1.0))
        if how == "silent":
            return
        if port == 465:
            connection = secured(outside, connection, entry, record)
        line = Line(connection)
        line.say(220, "made-up mail ready")
        if how == "cut":
            return
        while True:
            words = line.read().decode("utf-8", "replace")
            verb = words.split(" ", 1)[0].upper()
            if verb in ("EHLO", "HELO"):
                said.append(verb)  # the name a client gives itself is the machine's
                line.say(250, "made-up", *(() if record["tls"] else ("STARTTLS",)), "AUTH PLAIN LOGIN", "8BITMIME", "SMTPUTF8")
            elif verb == "STARTTLS" and not record["tls"]:
                said.append(verb)
                line.say(220)
                connection = secured(outside, connection, entry, record)
                line = Line(connection)
            elif verb == "AUTH":
                _, kind, *given = words.split(" ")
                if kind.upper() == "PLAIN":
                    if not given:
                        line.say(334, "")
                        given = [line.read().decode()]
                    user, password = unbase(given[0]).split("\0")[1:3]
                else:
                    if not given:
                        line.say(334, "VXNlcm5hbWU6")
                        given = [line.read().decode()]
                    line.say(334, "UGFzc3dvcmQ6")
                    user, password = unbase(given[0]), unbase(line.read())
                said.append(f"AUTH {user} {password}")
                line.say(entry.get("auth", 235))
            elif verb in ("MAIL", "RCPT"):
                address = re.search(r"<(.*)>", words)
                address = address[1] if address else ""
                said.append(f"{verb} {address}")
                line.say(entry.get("refuse", {}).get(address, 250) if verb == "RCPT" else 250)
            elif verb == "DATA":
                said.append(verb)
                line.say(354)
                data = []
                while (row := line.read()) != b".":
                    data.append(row[1:] if row.startswith(b".") else row)
                said.append(message(b"\r\n".join(data) + b"\r\n"))
                line.say(entry.get("data", 250))
            elif verb == "QUIT":
                said.append(verb)
                line.say(221)
                return
            else:
                said.append(verb)
                line.say(250 if verb in ("RSET", "NOOP") else 502)
    except OSError, ValueError:
        if number == outside.case:
            record["gave_up"] = round(outside.clock() - began, 2)
    finally:
        try:
            connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def secured(outside, connection, entry, record):
    connection = outside.context().wrap_socket(connection, server_side=True)
    record["tls"] = True
    record["host"] = getattr(connection, "asked_name", "?")
    if record["host"] != entry.get("host"):
        record["unexpected"] = True
    return connection
