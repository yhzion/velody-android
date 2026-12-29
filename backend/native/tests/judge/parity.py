"""Compare the built door with Python over every Unicode scalar and numeric and sequence boundaries."""

import difflib
import itertools
import json
import math
import os
import random
import resource
import subprocess
import sys
import tempfile
import unicodedata
from pathlib import Path


# Keep batches small even when escaping every scalar or comparing the case of final sigma.
SCALARS = 0x110000 - 0x800
MAX_BYTES = 2 << 20


def unique(pairs):
    value = dict(pairs)
    if len(value) != len(pairs):
        raise ValueError("duplicate reply field")
    return value


def compare(door, cases):
    requests = bytearray()
    for name, args, _ in cases:
        requests.extend(json.dumps({"call": "py." + name, "args": args}, allow_nan=False, ensure_ascii=False).encode() + b"\n")
    if not requests or len(requests) > MAX_BYTES:
        raise ValueError(f"invalid batch size {len(requests)}")
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        subprocess.run([door], input=requests, stdout=output, stderr=errors, timeout=10, check=True)
        if errors.tell() or output.tell() > MAX_BYTES:
            raise ValueError("unexpected diagnostics or oversized output")
        output.seek(0)
        for (name, args, want), line in zip(cases, output, strict=True):
            if not line.endswith(b"\n"):
                raise ValueError(f"{name}: truncated reply")
            got = json.loads(line.decode(), object_pairs_hook=unique)
            # JSON's booleans must never compare equal to integers, even in a block list.
            if json.dumps(want, allow_nan=False) != json.dumps(got, allow_nan=False):
                index = next((i for i, (a, b) in enumerate(zip(want.get("got", []), got["got"])) if a != b), 0) if name == "character" and isinstance(got.get("got"), list) else 0
                sample = args[0][index : index + 8] if name == "character" else str(args)[:100]
                raise ValueError(f"{name} {ascii(sample)}: expected {str(want)[:120]}, got {str(got)[:120]}")


def classify(c):
    return (unicodedata.decimal(c, -1) + 1) << 7 | c.isalpha() << 6 | c.isalnum() << 5 | c.isdecimal() << 4 | c.isdigit() << 3 | c.isspace() << 2 | c.isprintable() << 1 | c.isascii()


def characters(door):
    count = 0
    for codepoints in (range(0xD800), range(0xE000, 0x110000)):
        for group in itertools.batched(codepoints, 4096):
            text = "".join(map(chr, group))
            isolated = "|".join(text)
            context = "|".join(f"a{c}Σ|{c}Σ|aΣ{c}a" for c in text)
            compare(
                door,
                [
                    ("character", [text], {"got": list(map(classify, text))}),
                    ("lower", [isolated], {"got": isolated.lower()}),
                    ("upper", [isolated], {"got": isolated.upper()}),
                    ("casefold", [isolated], {"got": isolated.casefold()}),
                    ("lower", [context], {"got": context.lower()}),
                    ("repr", [text], {"got": repr(text)}),
                    ("split", [text], {"got": text.split()}),
                    ("splitlines", [text], {"got": text.splitlines()}),
                ],
            )
            count += len(text)
    if count != SCALARS:
        raise ValueError(f"incomplete scalar walk: {count}")
    return count


def number(x):
    if isinstance(x, float):
        return {"$float": repr(x)}
    # The door carries integers wider than a JSON i64/u64 as decimal text.
    return str(x) if isinstance(x, int) and not -(1 << 63) <= x < (1 << 64) else x


def numeric_cases():
    def ask(name, fn, *args):
        try:
            answer = {"got": number(fn(*args))}
        except (OverflowError, ValueError) as error:
            answer = {"raises": type(error).__name__}
        return name, [number(x) for x in args], answer

    for s in ["", "1__2", "١_٢", "\u3000+０７\n", "²", "Ⅷ", "1.0e-1", "1e309", "1e-400", "-0", "+NaN", "-Infinity", "1_0.2_0e+0_3", "1e_3", "1_", "\x1c7", "7\x1f", "\x007"]:
        yield ask("int_of", int, s)
        yield ask("float_of", float, s)
    for n in [-(1 << 127), -(1 << 63) - 1, 1 << 64, (1 << 127) - 1]:
        yield ask("int_of", int, str(n))
    for n in [-(1 << 63), -150, -25, 15, (1 << 53) + 1, (1 << 63) - 1, (1 << 64) - 1]:
        for digits in [-21, -19, -2, -1, 0, 6]:
            yield ask("round_to", round, n, digits)
    edges = [0.0, 5e-324, sys.float_info.min, 1e-300, 1e-31, 0.15, 0.5, 1.1, 1.5, 2.5, 2.675, 5.0, 9.99, 50.0, 99.95, 1e15, 1e16, 1e23, sys.float_info.max]
    values = [math.nan, math.inf, -math.inf]
    for edge in edges:
        for x in (edge, -edge):
            values.extend([math.nextafter(x, -math.inf), x, math.nextafter(x, math.inf)])
    for x in values:
        yield ask("float_str", str, x)
        if not math.isfinite(x) or abs(x) < 2**127:
            yield ask("round", round, x)
        for digits in [-(1 << 63), -309, -308, -22, -2, -1, 0, 1, 2, 15, 30, 31, 36, 60, 310, 322, 323, 324, (1 << 63) - 1]:
            yield ask("round_to", round, x, digits)
        for precision in [0, 1, 6, 17]:
            for name, fmt in [("fixed", "f"), ("general", "g"), ("comma_general", ",g"), ("percent", "%")]:
                pattern = f"{fmt[:-1]}.{precision}{fmt[-1]}"
                yield name, [number(x), precision], {"got": format(x, pattern)}


def texts():
    yield from [("", ""), ("", "a"), ("한", "한"), ("tide", "diet"), ("aba", "bab"), ("a\x00b", "\x00a"), ("가나", "가나")]
    rng = random.Random(319)
    for size in (199, 200, 201, 299, 300, 301):
        limit = size // 100 + 1
        for repeats in (limit, limit + 1):
            prefix = "X" * repeats
            padding = "".join(chr(0xAC00 + i) for i in range(size - repeats - 1))
            yield "y" + prefix, "x" + prefix + padding
            yield prefix + "!", prefix + "!" + padding
        yield "a" * size, "a" * size
        yield "y" + "a" * size, "x" + "a" * size
        for _ in range(4):
            yield tuple("".join(rng.choices("가나가.İi\u0301\u200d", k=size)) for _ in range(2))


def sequences():
    for pair in texts():
        for a, b in (pair, pair[::-1]):
            for auto in (True, False):
                match = difflib.SequenceMatcher(None, a, b, autojunk=auto)
                args = [a, b, auto]
                yield "blocks", args, {"got": [list(block) for block in match.get_matching_blocks()[:-1]]}
                yield "ratio", args, {"got": number(match.ratio())}


def run(door, cases):
    count = 0
    for batch in itertools.batched(cases, 256):
        compare(door, batch)
        count += len(batch)
    return count


if __name__ == "__main__":
    door = Path(sys.argv[1])
    if not door.is_absolute() or door.is_symlink() or not door.is_file() or not os.access(door, os.X_OK):
        sys.exit("expected a built velody-door")
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_BYTES, MAX_BYTES))
    numbers = run(door, numeric_cases())
    pairs = run(door, sequences()) // 2
    scalars = characters(door)
    print(f"{scalars} scalars, {numbers} numeric cases, {pairs} sequence pairs")
