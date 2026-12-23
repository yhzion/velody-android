"""Whether a file of the boss holds a password, a key or a token: such a file is not brought into a box. It is looked for in every writing his
files come in, and in what is packed in them; what cannot be looked through counts as if it held one."""

from __future__ import annotations

import bz2
import gzip
import html
import io
import lzma
import re
import subprocess
import tarfile
import tempfile
import zipfile
import zlib
from functools import partial
from pathlib import Path

NAME_RE = re.compile(r"(?i)credential|secret|token|passw(?:or)?d|비밀번호|private.?key|service.?account|recovery.?code|(?:^|[-_.])(?:key|keys|cookies?|vault|wallet)(?:[-_.]|$)"
                     r"|^id_(?:rsa|dsa|ecdsa|ed25519)|\.(?:pem|key|p12|pfx|jks|keystore|kdbx|gpg|asc|ppk|ovpn|env|p8|der|crt)$")
WORDS = ("비밀번호", "비번", "암호", "패스워드")
_WORDS = "|".join(WORDS).encode()
# Each: signs one of which stands in every such secret (looked for first, in lower case: that is fast), and the secret.
TEXTS = [(signs, re.compile(pattern)) for signs, pattern in (
    ((b"private key",), rb"-----BEGIN [A-Z ]*PRIVATE KEY"),
    ((b"sk-", b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_", b"akia", b"xox", b"ya29.", b"aiza"),
     rb"\bsk-[A-Za-z0-9_-]{16,}|\bgh[pousr]_[A-Za-z0-9]{20,}|\bAKIA[0-9A-Z]{16}|\bxox[abprs]-[A-Za-z0-9-]{10,}|\bya29\.[\w-]{20,}|\bAIza[\w-]{30,}"),
    ((b":aa",), rb"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}"),  # a bot of Telegram
    ((b"eyj", b"bearer"), rb"\beyJ[A-Za-z0-9_-]{8,}\.eyJ|\b[Bb]earer\s+[A-Za-z0-9._~+/-]{16,}"),
    ((b"://",), rb"\b[a-z][a-z0-9+.-]{1,20}://[!-.0-9;-?A-~]{0,60}:[!-.0-?A-~]{1,100}@[A-Za-z0-9]"),  # a password in an address
    ((b"password", b"passwd", b"api_key", b"api-key", b"apikey", b"secret", b"token"),
     rb"(?i:password|passwd|api[_-]?key|secret[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret)[\"']?\s*[:=]\s*[\"']?[^\s\"']{6,}"
     rb"|(?i:token|secret)[\"']?\s*[:=]\s*[\"']?(?=[A-Za-z_./+-]*[0-9])[A-Za-z0-9_./+-]{8,}"),
    ((*(word.encode() for word in WORDS), b"password", b"passwd", b"pw"),
     rb"(?:" + _WORDS + rb")\s*[:=]\s*[!-~]{4,}"
     # With a weaker sign, or none, what follows has to look like a password: a letter and a digit.
     rb"|(?:" + _WORDS + rb"|(?<![A-Za-z])(?i:password|passwd|pwd?)(?![A-Za-z]))(?:" + "|".join(("은", "는", "이", "가")).encode() + rb")?[\"']?[\s,;|:=]{1,8}[\"']?"
     rb"(?=[^\s,\"'{}|()]*[0-9])(?=[^\s,\"'{}|()]*[A-Za-z])[^\s,\"'{}|()]{6,}"
     # A column of them.
     rb"|(?im:(?:^|[,;|\t])[ \"]*(?:" + _WORDS + rb"|password|passwd|pwd?)[ \"]*(?:[,;|\t][^\n]*)?\r?\n[^\n]*[,;|\t][^\n]*[0-9A-Za-z])"),
)]
SEALED = (".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".mp3", ".m4a", ".flac", ".wav", ".mp4", ".mkv", ".mov", ".gguf", ".safetensors")  # no writing after their head
OFFICE = (".docx", ".xlsx", ".pptx", ".hwpx", ".odt", ".ods", ".odp")
UNPACKED, DEPTH = 256 << 20, 3  # so much is unpacked to be looked through, and so deep


class Closed(Exception):
    """This cannot be looked through."""


def _read_out(part: str) -> str:
    """The writing of a part of an Office document: the runs of a paragraph joined, a line for each paragraph and each cell."""
    return html.unescape(re.sub(r"<[^>]*>", "", re.sub(r"</(?:w:p|a:p|w:tc|si|is|row|text:p|hp:p)>|<(?:w:tab|w:br|a:br)\b[^>]*>", "\n", part)))


def _in_text(source, sealed: bool = False, office: bool = False) -> bool:
    """Whether there is a secret in what ``source`` reads, wherever it stands and in whatever writing."""
    tail, wide = b"", None
    while piece := source.read(1 << 20):
        if wide is None:
            wide = {b"\xff\xfe": "utf-16-le", b"\xfe\xff": "utf-16-be"}.get(piece[:2], "")
            start = piece[:4096].decode("utf-16-le", "replace")
            if not wide and b"\0" in piece and sum("가" <= sign <= "힣" or sign.isascii() and (sign.isprintable() or sign.isspace()) for sign in start) > 0.9 * len(start):
                wide = "utf-16-le"  # Korean, without the mark that says so
        piece = tail + piece
        looks = [piece]
        if piece.count(b"\0") > len(piece) // 4:
            looks.append(piece.replace(b"\0", b""))
        if wide:
            looks.append(piece.decode(wide, "ignore").encode("utf-8", "ignore"))
        elif b"\0" not in piece and not piece.isascii():
            try:
                piece[4:-4].decode() if len(piece) > 4096 else piece.decode()  # its ends may stand in the middle of a sign
            except UnicodeDecodeError:
                looks.append(piece.decode("cp949", "ignore").encode("utf-8", "ignore"))
        if office:
            looks.append(_read_out(piece.decode("utf-8", "ignore")).encode("utf-8", "ignore"))
        for look in looks:
            low = look.lower()
            # The last of them would find its words by chance in what is no writing.
            if any(pattern.search(look) for signs, pattern in (TEXTS[:-1] if b"\0" in look else TEXTS) if any(sign in low for sign in signs)):
                return True
        if sealed:
            return False
        tail = piece[-4096:]
    return False


def _pdf_text(source) -> io.BytesIO:
    """What a PDF says. The program that reads it out gets a box of its own with nothing in it but the document."""
    source.seek(0)
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
            "--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache", "--ro-bind-try", "/etc/fonts", "/etc/fonts", "--proc", "/proc", "--dev", "/dev", "--size", str(1 << 30), "--tmpfs", "/tmp",
            "/bin/bash", "-o", "pipefail", "-c", "cat > /tmp/in.pdf && ulimit -v 4000000 && exec /usr/bin/pdftotext -q -layout /tmp/in.pdf - | head -c 50000000"]
    with tempfile.TemporaryFile() as copy:
        while piece := source.read(1 << 20):
            copy.write(piece)
        copy.seek(0)
        done = subprocess.run(args, stdin=copy, capture_output=True, timeout=60)
    if done.returncode or done.stderr:
        raise Closed
    return io.BytesIO(done.stdout)


def _look_through(source, name: str, left: list[int], depth: int = 0, office: bool = False) -> bool:
    """Whether there is a secret in a file of this name, or in what is packed in it. ``left``: how much may still be unpacked."""
    kind = Path(name).suffix.lower()
    source.seek(0)
    head = source.read(262)
    source.seek(0)
    if head.startswith((b"7z\xbc\xaf", b"Rar!", b"\x28\xb5\x2f\xfd")):
        raise Closed
    if _in_text(source, kind in SEALED, office):
        return True
    source.seek(0)
    if head.startswith(b"%PDF-"):
        return _in_text(_pdf_text(source))
    if packer := next((module for sign, module in ((b"\x1f\x8b", gzip), (b"BZh", bz2), (b"\xfd7zXZ", lzma)) if head.startswith(sign)), None):
        return _within([(Path(name).stem, partial(packer.open, source), False)], left, depth)
    if head[257:] == b"ustar":
        with tarfile.open(fileobj=source, mode="r:") as packed:
            return _within([(item.name, partial(packed.extractfile, item), False) for item in packed if item.isfile()], left, depth)
    if kind not in SEALED and zipfile.is_zipfile(source):
        with zipfile.ZipFile(source) as packed:
            if any(item.flag_bits & 1 for item in packed.infolist()):
                raise Closed
            return _within([(item.filename, partial(packed.open, item), kind in OFFICE) for item in packed.infolist() if not item.is_dir()], left, depth)
    return False


def _within(items: list, left: list[int], depth: int) -> bool:
    if depth >= DEPTH:
        raise Closed
    for name, opened, office in items:
        if not office and any(part.startswith(".") and part not in (".", "..") or NAME_RE.search(part) for part in Path(name).parts):
            return True
        with tempfile.SpooledTemporaryFile(max_size=16 << 20) as copy, opened() as inner:
            while piece := inner.read(1 << 20):
                left[0] -= len(piece)
                if left[0] < 0:
                    raise Closed
                copy.write(piece)
            if _look_through(copy, name, left, depth + 1, office):
                return True
    return False


def has_secret(source, name: str) -> bool:
    try:
        return _look_through(source, name, [UNPACKED])
    except (Closed, zipfile.BadZipFile, tarfile.TarError, lzma.LZMAError, zlib.error, subprocess.SubprocessError, NotImplementedError, RuntimeError, EOFError, OSError):
        return True
