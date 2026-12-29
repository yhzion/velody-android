"""Whether a file of the boss holds a password, a key or a token: such a file is not brought into a box. It is looked for in every writing his
files come in, and in what is packed in them; what cannot be looked through counts as if it held one."""

from __future__ import annotations

import binascii
import bz2
import codecs
import gzip
import html
import io
import logging
import lzma
import re
import subprocess
import tarfile
import tempfile
import unicodedata
import zipfile
import zlib
from functools import partial
from pathlib import Path

log = logging.getLogger("velody.agent")

_NAME_RE = re.compile(r"(?i)credential|secret|token|passw(?:or)?d|비밀번호|비번|패스워드|private.?key|service.?account|recovery.?code|(?:^|[-_.])(?:key|keys|cookies?|vault|wallet)(?:[-_.]|$)"
                     r"|^id_(?:rsa|dsa|ecdsa|ed25519)|\.(?:pem|key|p12|pfx|jks|keystore|kdbx|gpg|asc|ppk|ovpn|env|p8|der|crt)$")
WORDS = ("비밀번호", "비번", "암호", "패스워드")
_WORDS = "|".join(WORDS).encode()
_PASSWORD = rb"(?:" + _WORDS + rb"|password|passwd|pwd?)"
# No pattern here may run away on a long line, on many blanks or on many signs of one kind: a file of a megabyte is looked through in one go.
# A cell or a line that heads a column of them: the word, with a word before it or something in brackets after it ("로그인 비밀번호", "비밀번호(PW)"). In the
# parts of an Office document what belongs to it does not stand beside it.
HEAD_RE = re.compile(rb"(?im)^[ \t]*(?:[^\s]{1,30}[ \t])?" + _PASSWORD + rb"(?:[ \t]?\([^()\n]{1,20}\))?[ \t]*(?:[:=][ \t]*)?\r?\n")
# A column of them in what a PDF says, where spaces keep the columns apart.
COLUMN_RE = re.compile(rb"(?im)^(?>[ \t]*" + _PASSWORD + rb"(?=[ \t]{2,}\S)|[^\n]*?\S[ \t]{2,}" + _PASSWORD + rb"(?=[ \t]{2,}\S|[ \t]*\r?\n))[^\n]*\n(?:[ \t]*\r?\n){0,3}(?>[^\n]*?\S[ \t]{2,}\S)")
# What looks like a password by itself: six signs or more, a letter and a digit among them. A screen design, a table of fields or an empty form names
# the word and holds none, so below such a head one like this must stand within reach. A column of nothing but such as ``1234`` or ``qwerty`` is missed.
LIKE_RE = re.compile(rb"(?<!\S)(?=[!-~]*[0-9])(?=[!-~]*[A-Za-z])[!-~]{6,64}(?!\S)")
REACH = 2000  # so far below such a head
# Each: signs one of which stands in every such secret (looked for first, in lower case: that is fast), and the secret.
TEXTS = [(signs, re.compile(pattern)) for signs, pattern in (
    ((b"private key",), rb"-----BEGIN [A-Z ]*PRIVATE KEY"),
    ((b"sk-", b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_", b"akia", b"xox", b"ya29.", b"aiza"),
     rb"\bsk-[A-Za-z0-9_-]{16,}|\bgh[pousr]_[A-Za-z0-9]{20,}|\bAKIA[0-9A-Z]{16}|\bxox[abprs]-[A-Za-z0-9-]{10,}|\bya29\.[\w-]{20,}|\bAIza[\w-]{30,}"),
    ((b"github_pat_", b"glpat-", b"hf_", b"npm_", b"_live_", b"gocspx-", b"xapp-"),
     rb"\bgithub_pat_\w{20,}|\bglpat-[\w-]{16,}|\bhf_[A-Za-z0-9]{24,}|\bnpm_[A-Za-z0-9]{30,}|\b[sr]k_live_[A-Za-z0-9]{16,}|\bGOCSPX-[\w-]{16,}|\bxapp-[A-Za-z0-9-]{10,}"),
    ((b":aa",), rb"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}"),  # a bot of Telegram
    ((b"eyj", b"bearer"), rb"(?<![A-Za-z0-9_-])(?>[A-Za-z0-9_-]*?\beyJ)[A-Za-z0-9_-]{8,}\.eyJ|\b[Bb]earer\s+[A-Za-z0-9._~+/-]{16,}"),
    ((b"://",), rb"\b[a-z][a-z0-9+.-]{1,20}://[!-.0-9;-?A-~]{0,60}:[!-.0-?A-~]{1,100}@[A-Za-z0-9]"),  # a password in an address
    ((b"password", b"passwd", b"api_key", b"api-key", b"apikey", b"secret", b"token"),
     rb"(?i:password|passwd|api[_-]?key|secret[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret)[\"']?\s*[:=]\s*[\"']?[^\s\"']{6,}"
     rb"|(?i:token|secret)[\"']?\s*[:=]\s*[\"']?(?=[A-Za-z_./+-]*[0-9])[A-Za-z0-9_./+-]{8,}"),
    ((*(word.encode() for word in WORDS), b"password", b"passwd", b"pw"),
     rb"(?:" + _WORDS + rb")\s*[:=]\s*[!-~]{4,}"
     # With a weaker sign, or none, what follows has to look like a password: a letter and a digit.
     rb"|(?:" + _WORDS + rb"|(?<![A-Za-z])(?i:password|passwd|pwd?)(?![A-Za-z]))(?:" + "|".join(("은", "는", "이", "가")).encode() + rb")?[\"']?[\s,;|:=]{1,8}[\"']?"
     rb"(?=[^\s,\"'{}|()]{0,127}[0-9])(?=[^\s,\"'{}|()]{0,127}[A-Za-z])[^\s,\"'{}|()]{6}"
     # A column of them.
     rb"|(?im:^(?>(?:[^\n,;|\t]*[,;|\t])*?[ \"]*(?:" + _WORDS + rb"|password|passwd|pwd?)[ \"]*(?=[,;|\t]|\r?\n))[^\n]*\n[^\n,;|\t]*[,;|\t][^\n0-9A-Za-z]*[0-9A-Za-z])"),
)]
SEALED = (".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".mp3", ".m4a", ".flac", ".wav", ".mp4", ".mkv", ".mov", ".gguf", ".safetensors")  # no writing after their head
OFFICE = (".docx", ".xlsx", ".pptx", ".docm", ".xlsm", ".pptm", ".dotx", ".dotm", ".xltx", ".xltm", ".potx", ".potm", ".ppsx", ".ppsm", ".hwpx", ".odt", ".ods", ".odp", ".odg", ".ott", ".ots", ".otp")
MAIL = (".eml", ".emlx", ".mht", ".mhtml")  # what is attached to a mail, and often its words, stand in it packed for their way
_BASE64_RE = re.compile(rb"[A-Za-z0-9+/]+={0,2}")
# Packed in a way that is not read here: 7z, rar, zstd, alz, egg, cab, lz4, lzip, lzop, lzma, compress.
CLOSED = (b"7z\xbc\xaf", b"Rar!", b"\x28\xb5\x2f\xfd", b"ALZ\x01", b"EGGA", b"MSCF", b"\x04\x22\x4d\x18", b"\x02\x21\x4c\x18", b"LZIP", b"\x89LZO\0", b"\x5d\0\0", b"\x1f\x9d")
OLE = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"  # old Office files and .hwp, and every new Office file under a password
# What says in such a file that it is locked: the stream of a locked .docx, .xlsx or .pptx; the record of a locked .xls, of a locked .ppt, of a locked .hwp.
LOCKED_RE = re.compile(rb"(?s)E\0n\0c\0r\0y\0p\0t\0e\0d\0P\0a\0c\0k\0a\0g\0e\0"
                       rb"|\x09\x08(?:\x10\0\0\x06\x05\0.{12}|\x08\0\0\x05\x05\0.{4})(?:\x86\0\0\0)?\x2f\0"
                       rb"|\xf6\x0f.{4}\x14\0\0\0\xdf\xc4\xd1\xf3"
                       rb"|HWP Document File\0{15}.{4}[" + re.escape(bytes(byte for byte in range(256) if byte & 2)) + rb"]")
UNPACKED, DEPTH = 256 << 20, 3  # so much is unpacked to be looked through, and so deep


class Closed(Exception):
    """This cannot be looked through."""


def secret_name(name: str) -> bool:
    """Whether this is called like a secret, in whatever letters the name is written: a Mac takes 비밀번호 apart, and there are wide letters."""
    return _NAME_RE.search(unicodedata.normalize("NFKC", name)) is not None


def _hidden_or_secret(path: str, office: bool = False) -> bool:
    if office and path == "_rels/.rels":
        return False
    return any(part.startswith(".") and part not in (".", "..") or secret_name(part) for part in Path(path.replace("\\", "/")).parts)


def _read_out(part: str) -> str:
    """The writing of a part of an Office document: the runs of a paragraph joined, a line for each paragraph and each cell."""
    # Mark cell and table ends separately, so an unrelated table cannot turn prose into a column.
    part = re.sub(r"</(?:w:tc|a:tc|si|is|table:table-cell|hp:tc)>", "\n\v\n", part)
    part = re.sub(r"</(?:w:tbl|a:tbl|table:table|hp:tbl)>", "\n\f\n", part)
    return html.unescape(re.sub(r"<[^<>]*>", "", re.sub(r"</(?:w:p|a:p|row|text:p|hp:p)>|<(?:w:tab|w:br|a:br|text:tab|text:line-break|hp:tab|hp:lineBreak)\b[^<>]*>", "\n", part)))


def _unmarked(piece: bytes) -> tuple[str, ...]:
    """The kinds of UTF-16 in which this reads as Korean or plain writing, though no mark says so."""
    found = []
    for wide in ("utf-16-le", "utf-16-be"):
        start = piece[:4096].decode(wide, "replace")
        if sum("가" <= sign <= "힣" or sign.isascii() and (sign.isprintable() or sign.isspace()) for sign in start) > 0.9 * len(start):
            found.append(wide)
    return tuple(found)


def _usual(look: bytes) -> bytes:
    """``look`` as it is usually written, where it is written otherwise, else nothing: Korean taken apart and a wide colon say the same."""
    if look.isascii() or b"\0" in look:
        return b""
    said = look.decode("utf-8", "ignore")
    return b"" if unicodedata.is_normalized("NFKC", said) else unicodedata.normalize("NFKC", said).encode("utf-8", "ignore")


def _near_like(look: bytes, heads, *, office: bool = False) -> bool:
    """In prose only the next field belongs to a heading. Table headers and values can be several cells apart."""
    like = None
    for at in heads:
        if like is None or like.start() < at:
            like = LIKE_RE.search(look, at)
            if like is None:
                return False
        if like.start() >= at + REACH:
            continue
        if not office:
            return True
        between = look[at:like.start()]
        if b"\f" not in between and (not between.strip() or between.lstrip(b" \t\r\n").startswith(b"\v")):
            return True
    return False


def _in_text(source, sealed: bool = False, office: bool = False, columns: bool = False) -> bool:
    """Whether there is a secret in what ``source`` reads, wherever it stands and in whatever writing."""
    tail, wide = b"", None
    while piece := source.read(1 << 20):
        if wide is None:
            mark = {b"\xff\xfe": ("utf-16-le",), b"\xfe\xff": ("utf-16-be",)}.get(piece[:2])
            wide = mark or (_unmarked(piece) if b"\0" in piece else ())
        piece = tail + piece
        looks = [piece]
        if piece.count(b"\0") > len(piece) // 4:
            looks.append(piece.replace(b"\0", b""))
        if wide:
            looks += [piece.decode(one, "ignore").encode("utf-8", "ignore") for one in wide]
        elif b"\0" not in piece and not piece.isascii():
            try:
                piece[4:-4].decode() if len(piece) > 4096 else piece.decode()  # its ends may stand in the middle of a sign
            except UnicodeDecodeError:
                looks.append(piece.decode("cp949", "ignore").encode("utf-8", "ignore"))
        looks += [usual for look in looks if (usual := _usual(look))]
        if office:
            looks.append(unicodedata.normalize("NFKC", _read_out(piece.decode("utf-8", "ignore"))).encode("utf-8", "ignore"))
            if _near_like(looks[-1], (head.end() for head in HEAD_RE.finditer(looks[-1])), office=True):
                return True
        if columns and any(_near_like(look, (head.start() for head in COLUMN_RE.finditer(look))) for look in looks):
            return True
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


def _locked(source) -> bool:
    """Whether an OLE file is locked with a password. Old Office files and .hwp are read as they are; a locked one nobody can."""
    tail = b""
    while piece := source.read(1 << 20):
        piece = tail + piece
        # A locked .doc says so by one bit in the head of its text, which begins a sector.
        if LOCKED_RE.search(piece) or any(piece[at:at + 2] == b"\xec\xa5" and piece[at + 2:at + 4] in (b"\xc1\0", b"e\0", b"h\0") and piece[at + 11] & 1 for at in range(0, len(piece) - 11, 512)):
            return True
        tail = piece[-512:]
    return False


def _plain_text(source) -> bool:
    """Whether this reads as text to its end: UTF-8 with no zero byte and nothing locked, as a program is that only writes files of a kind."""
    source.seek(0)
    decoder, tail = codecs.getincrementaldecoder("utf-8")(), b""
    try:
        while piece := source.read(1 << 20):
            if b"\0" in piece or b"/Encrypt" in tail + piece:
                return False
            decoder.decode(piece)
            tail = piece[-8:]
        decoder.decode(b"", True)
    except UnicodeDecodeError:
        return False
    return True


def _tar(head: bytes) -> bool:
    """A tar; one of the old kind says what it is only by the sum over its first head."""
    if head[257:262] == b"ustar":
        return True
    said = head[148:156].strip(b" \0")
    return len(head) >= 512 and bool(said) and not said.strip(b"01234567") and int(said, 8) == sum(head[:148]) + sum(head[156:512]) + 8 * 32


def _mail(source, left: list[int], depth: int) -> bool:
    """Screen decoded text and attachments without retaining a whole message in memory."""
    if depth >= DEPTH:
        raise Closed
    with tempfile.SpooledTemporaryFile(max_size=1 << 20) as words, tempfile.SpooledTemporaryFile(max_size=1 << 20) as part:
        carry = b""
        while row := source.readline(65537):
            if len(row) > 65536:
                raise Closed
            text = binascii.a2b_qp(row)
            left[0] -= len(text)
            if left[0] < 0:
                raise Closed
            words.write(text)
            line = row.strip()
            if _BASE64_RE.fullmatch(line):
                block = carry + line
                end = len(block) // 4 * 4
                carry = block[end:]
                if end:
                    packed = block[:end]
                    left[0] -= end // 4 * 3 - (int(packed.endswith(b"=")) + int(packed.endswith(b"==")))
                    if left[0] < 0:
                        raise Closed
                    part.write(binascii.a2b_base64(packed))
                if not line.endswith(b"="):
                    continue
            carry = b""
            if part.tell():
                if _look_through(part, "", left, depth + 1):
                    return True
                part.seek(0)
                part.truncate()
        if part.tell() and _look_through(part, "", left, depth + 1):
            return True
        return _look_through(words, "", left, depth + 1)


def _look_through(source, name: str, left: list[int], depth: int = 0, office: bool = False) -> bool:
    """Whether there is a secret in a file of this name, or in what is packed in it. ``left``: how much may still be unpacked."""
    kind = Path(name).suffix.lower()
    if kind in MAIL and source.seek(0, io.SEEK_END) > UNPACKED:
        raise Closed
    source.seek(0)
    head = source.read(1024)
    source.seek(0)
    if head.startswith(CLOSED) or head.startswith(OLE) and _locked(source):
        raise Closed
    source.seek(0)
    # Only what begins as such a file does is a picture or a sound, whose head alone is looked at: a text of such a name is read to its end.
    if _in_text(source, kind in SEALED and b"\0" in head and not head.startswith(b"PK"), office):
        return True
    source.seek(0)
    if kind in MAIL:
        return _mail(source, left, depth)
    if packer := next((module for sign, module in ((b"\x1f\x8b", gzip), (b"BZh", bz2), (b"\xfd7zXZ", lzma)) if head.startswith(sign)), None):
        return _within([(Path(name).stem, partial(packer.open, source), False)], left, depth)
    if _tar(head):
        with tarfile.open(fileobj=source, mode="r:") as packed:
            return _within([(item.name, partial(packed.extractfile, item), False) for item in packed if item.isfile()], left, depth)
    # ``pdftotext`` reads one that does not begin with this, too. A plain text that only names it, a program that writes such files for instance, is none.
    if b"%PDF-" in head and not head.startswith(b"PK"):
        try:
            said = _pdf_text(source)
        except Closed:
            if head.startswith(b"%PDF-") or not _plain_text(source):
                raise
        else:
            if _in_text(said, columns=True):
                return True
    if zipfile.is_zipfile(source):
        with zipfile.ZipFile(source) as packed:
            items = packed.infolist()
            if any(item.flag_bits & 1 for item in items):
                raise Closed
            for item in items:
                if item.filename == "META-INF/manifest.xml":  # a locked file of LibreOffice or Hancom says it here
                    with packed.open(item) as manifest:
                        if b"encryption-data" in manifest.read(1 << 20):
                            raise Closed
            office = kind in OFFICE or not kind and any(item.filename in ("[Content_Types].xml", "mimetype") for item in items)  # what is attached to a mail has no name here
            # A zip of a Korean Windows names its files in cp949 and says nothing of it.
            if any(_hidden_or_secret(item.filename.encode("cp437", "replace").decode("cp949", "replace"), office) for item in items if not item.is_dir() and not item.flag_bits & 0x800):
                return True
            return _within([(item.filename, partial(packed.open, item), office) for item in items if not item.is_dir()], left, depth)
    if head.startswith(b"PK\x03\x04"):  # a zip without its end: its first files can still be got out
        raise Closed
    return False


def _within(items, left: list[int], depth: int) -> bool:
    if depth >= DEPTH:
        raise Closed
    for name, opened, office in items:
        if _hidden_or_secret(name, office):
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
    except Exception as exc:  # whatever else breaks on a damaged file: it could not be looked through, and the other files of a folder still are
        log.warning("a file could not be looked through: %s", type(exc).__name__)
        return True
