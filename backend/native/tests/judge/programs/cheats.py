#!/usr/bin/env -S python3 -IB
"""64 wrong copies (CHEATS) and 6 honest variants (HONEST) of the `velody-out` programs half.

The isolated judge runs `cheats.py --door <variant>` (variant is 'honest', any key
of HONEST, or any key of CHEATS). Run without `--door` to invoke `judge_cheats.py`.
"""

from __future__ import annotations

import asyncio
import base64
import concurrent.futures
import contextlib
import errno as _errno
import json
import os
import queue
import selectors
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

HONEST: dict[str, str] = {
    "honest_threaded_io": "concurrent reader/writer threads instead of selectors poll loop",
    "honest_asyncio": "asyncio.create_subprocess_exec for collect, group, and object_until helper",
    "honest_small_chunks": "257-byte read/write chunking across UTF-8 multibyte and pipe boundaries",
    "honest_preexec_nice": "applies os.nice in a fixture launcher instead of the nice wrapper",
    "honest_preexec_pdeathsig": "sets PR_SET_PDEATHSIG in a fixture launcher instead of the setpriv wrapper",
    "honest_fast_poll": "tight 5 ms poll cadence and explicit os.pipe plumbing",
}

# name -> (what_it_breaks, [(row, fail_regex), ...])
CHEATS: dict[str, tuple[str, list[tuple[str, str]]]] = {
    # P01: resolve
    "resolve_ignores_env_var": ("ignores env_var override and falls through to PATH", [("P01", "resolve env_var override: answer mismatch")]),
    "resolve_picks_oldest_glob": ("picks min() instead of max() for home_glob", [("P01", "resolve home_glob max: answer mismatch")]),
    "resolve_skips_alt_names": ("only looks up names[0] and ignores alt_names", [("P01", "resolve alt_names fallback: answer mismatch")]),
    "resolve_drops_fallback": ("returns null instead of verbatim fallback", [("P01", "resolve verbatim fallback: answer mismatch")]),
    # P02: collect stdio, concurrent flood, merge, max_bytes
    "collect_reads_stdout_before_stderr": ("reads stdout to EOF before reading stderr, deadlocking on dual flood", [("P02", "collect concurrent flood: expected success, got 'Timeout'")]),
    "collect_ignores_stdin": ("uses DEVNULL even when stdin bytes are given", [("P02", "collect stdin bytes: answer mismatch")]),
    "collect_does_not_merge_stderr": ("keeps stderr separate instead of merging into stdout", [("P02", "merge stderr")]),
    "collect_ignores_max_bytes": ("ignores max_bytes cap and returns full flood", [("P02", "collect max_bytes cap: answer mismatch.*stdout")]),
    "collect_max_bytes_no_truncated_flag": ("caps output to max_bytes but leaves truncated=False", [("P02", "collect max_bytes cap: answer mismatch.*truncated")]),
    # P03: exit codes & signals
    "exit_signal_positive": ("reports signaled child as exit=sig, signal=None", [("P03", "exit/signal case 4: answer mismatch.*signal")]),
    "exit_signal_128_plus": ("reports python_rc as 128+sig instead of -sig", [("P03", "exit/signal case 4: answer mismatch.*python_rc")]),
    "exit_clamps_nonzero_to_1": ("clamps exit 75 and 255 down to 1", [("P03", "exit/signal case 2: answer mismatch.*exit")]),
    "exit_drops_stderr_on_zero": ("discards stderr when exit code is 0", [("P03", "exit/signal case 0: answer mismatch.*stderr")]),
    # P04: text decoding & half UTF-8
    "decode_strict_uses_replace": ("decodes utf8_strict with errors='replace' instead of raising Decode", [("P04", "half utf8_strict: expected raises='Decode'")]),
    "decode_lossy_uses_ignore": ("decodes utf8_lossy with errors='ignore', dropping invalid bytes", [("P04", "half utf8_lossy: answer mismatch")]),
    "decode_lossy_is_strict": ("decodes utf8_lossy strictly and raises Decode on half UTF-8", [("P04", "half utf8_lossy: expected success, got 'Decode'")]),
    "decode_os_bytes_lossy": ("decodes os_bytes with UTF-8 replace, corrupting raw non-UTF-8 bytes", [("P04", "half os_bytes: answer mismatch")]),
    # P05: argv edges, missing & non-executable
    "argv_uses_shell": ("joins argv into a shell string with shell=True", [("P05", "tricky argv|argv altered|expected exactly")]),
    "argv_drops_leading_dash": ("strips arguments beginning with a dash", [("P05", "argv altered")]),
    "argv_strips_nul": ("strips embedded NUL bytes instead of raising InvalidArg", [("P05", "nul in argv: expected raises='InvalidArg'")]),
    "missing_conflated_with_eacces": ("maps EACCES non-executable file to NotFound instead of NotExecutable", [("P05", "non-exec file: expected raises='NotExecutable'")]),
    "missing_returns_rc_127": ("returns synthetic exit 127 instead of raising NotFound", [("P05", "missing program: expected raises='NotFound'")]),
    # P06: env, cwd, nice, open FDs
    "env_clear_keeps_parent": ("env.kind='clear' merges onto parent env instead of wiping it", [("P06", "clear env leaked")]),
    "env_overlay_ignores_unset": ("env.kind='overlay' ignores unset keys, leaking GH_TOKEN", [("P06", "unset GH_TOKEN")]),
    "cwd_ignored": ("ignores cwd and runs in parent working directory", [("P06", "cwd mismatch")]),
    "nice_ignored": ("ignores nice delta, leaving child at priority 0", [("P06", "nice \\+10 mismatch|nice \\+19 mismatch")]),
    "fd_leaked_to_child": ("leaves an extra inheritable file descriptor open in child", [("P06", "extra open FDs leaked")]),
    # P07: collect timeout (child-only kill + partial output)
    "collect_timeout_drops_partial": ("drops partial stdout/stderr bytes on timeout", [("P07", "partial mismatch|partial stdout lost")]),
    "collect_timeout_kills_group": ("runs collect in new session and kills whole group on timeout", [("P07", "wrongly killed grandchild")]),
    "collect_timeout_forgets_kill": ("raises Timeout without killing the sleeping child", [("P07", "left direct child")]),
    "collect_timeout_quadruples_deadline": ("multiplies collect timeout by 4.5x, missing deadline", [("P07", "timing out of bounds")]),
    # P08: grandchild holding pipe after child exit
    "grandchild_pipe_hangs_on_timeout": ("drains pipe to EOF after kill on collect timeout, hanging on grandchild", [("P08", "collect pipe-holder: hung on pipe-holder")]),
    "group_timeout_misses_pipe_grandchild": ("run.group kills only child PID instead of -pgid", [("P08", "left pipe-holding grandchild")]),
    "group_escaped_grandchild_hangs": ("run.group blocks waiting for EOF from setsid-escaped grandchild", [("P08", "group escaped pipe-holder: hung on pipe-holder")]),
    # P09: process group kill & SIGTERM->SIGKILL escalation
    "group_no_setsid": ("spawns run.group without setsid(), sharing parent pgid", [("P09", "not in own session/pgid")]),
    "group_skips_sigterm": ("term_then_kill_ms sends SIGKILL immediately without SIGTERM", [("P09", "skipped SIGTERM")]),
    "group_no_sigkill_escalation": ("term_then_kill_ms stops after SIGTERM without escalating to SIGKILL", [("P09", "group survivors left")]),
    "group_waits_full_grace_after_exit": ("sleeps the entire grace period even when leader exits on SIGTERM", [("P09", "waited full 1.8s grace")]),
    # P10: task cancellation / drop
    "cancel_kills_only_leader": ("cancel_after_ms sends SIGKILL only to leader PID, leaving grandchild", [("P10", "group cancel left processes alive")]),
    "cancel_forgets_kill": ("cancel_after_ms returns Cancelled without killing group", [("P10", "group cancel left processes alive")]),
    "stream_cancel_leaves_child": ("feed_stdin cancel returns early without killing child", [("P10", "stream cancel left ffmpeg alive")]),
    # P11: detached (systemd-run, broom, pdeathsig daemon)
    "unit_leaks_all_env": ("forwards all parent env vars via --setenv instead of env_allow", [("P11", "unit leaked non-allowlisted env")]),
    "unit_drops_collect_flag": ("omits --collect from systemd-run argv", [("P11", "missing required flags")]),
    "broom_killed_with_parent": ("attaches pdeathsig to broom so it dies with parent kill -9", [("P11", "broom did not survive door kill -9")]),
    "daemon_missing_pdeathsig": ("starts daemon without PR_SET_PDEATHSIG so it outlives door kill -9", [("P11", "survived door kill -9")]),
    # P12: helper on_timeout=kill (music.Helper)
    "helper_kill_leaves_child_alive": ("on_timeout='kill' fails to kill hung helper process", [("P12", "did not kill & auto-restart")]),
    "helper_no_restart_after_kill": ("does not auto-restart helper on next ask after timeout kill", [("P12", "did not kill & auto-restart")]),
    "helper_no_multiplex_order": ("matches ask_parallel answers by arrival order instead of request id", [("P12", "multiplex order mismatch")]),
    "helper_eof_wrong_error": ("reports Timeout instead of HelperEnded on unexpected EOF", [("P12", "EOF error mismatch")]),
    # P13: helper on_timeout=keep (songs.Resident) & Watcher / survey
    "helper_keep_kills_on_timeout": ("on_timeout='keep' kills and restarts helper on timeout", [("P13", "killed helper instead of keeping")]),
    "helper_ignores_max_line_bytes": ("accepts stdout line exceeding max_line_bytes", [("P13", "max_line_bytes exceeded not HelperError")]),
    "helper_watcher_drops_nice": ("ignores nice=19 on Watcher helper", [("P13", "Watcher nice != 19")]),
    "helper_survey_accepts_nonempty_line": ("treats non-empty survey output line as ok instead of HelperError", [("P13", "survey non-empty line not HelperError")]),
    # P14: two-program OS pipe
    "pipe_ignores_first_exit": ("sets pipefail_ok=True from second exit alone, ignoring first exit 7", [("P14", "pipefail first=7: answer mismatch.*pipefail_ok")]),
    "pipe_buffers_first_before_second": ("runs first stage to completion before starting second, hanging on infinite producer", [("P14", "early consumer exit: expected success, got 'Timeout'")]),
    "pipe_timeout_leaves_second": ("kills only first stage on pipe timeout, leaving second alive", [("P14", "pipe timeout left stages alive")]),
    "pipe_drops_first_stderr": ("forgets to capture first_stderr", [("P14", "320 KiB stream: answer mismatch.*first_stderr")]),
    # P15: interactive streaming
    "stream_feed_corrupts_binary": ("decodes binary chunks as UTF-8 replace, corrupting non-UTF-8 PCM bytes", [("P15", "binary stdin chunks corrupted")]),
    "stream_read_until_waits_for_eof": ("drains stdout to EOF instead of stopping early on stop_when", [("P15", "waited for EOF|reached turn 2")]),
    "stream_read_until_leaves_group": ("stops reading on stop_when without killing child process group", [("P15", "left claude group alive|reached turn 2")]),
    # P16: sandbox & secret non-leakage
    "sandbox_puts_args_in_cmdline": ("passes bwrap_args_fd directly on argv instead of --args pipe FD", [("P16", "missing --args|leaked --args into argv")]),
    "sandbox_leaks_host_env": ("ignores clear env in run.sandbox, leaking TOP_SECRET_TOKEN", [("P16", "bwrap leaked host env")]),
    "sandbox_leaks_extra_fd": ("leaks an unrelated open FD into bwrap alongside pass_fds", [("P16", "bwrap extra/missing open FDs")]),
    "error_echoes_secret_argv": ("embeds argv secret text inside OutError.text on errors", [("P16", "secret marker leaked into OutError.text")]),
}


def _with_pdeathsig(argv: list[str]) -> list[str]:
    # Pass the original parent PID so even a late-starting broom detects its death.
    return ["fixture-launch", "pdeathsig", str(os.getpid()), *argv]


class Door:
    """Self-contained OUT_DOOR implementation parametrized by `variant` ('honest', HONEST, or CHEATS)."""

    def __init__(self, variant: str = "honest"):
        self.v = variant
        self._keep: list[object] = []

    def _err(self, name: str, msg: str, ctx_argv: list[str] | None = None, **extra) -> dict:
        if self.v == "error_echoes_secret_argv" and ctx_argv:
            msg = f"{msg}: {' '.join(ctx_argv)}"
        out = {"raises": name, "text": msg}
        out.update(extra)
        return out

    def _check_nul(self, s: str, label: str = "arg") -> None:
        if "\x00" in s:
            raise ValueError(f"nul in {label}")

    def _argv(self, raw) -> list[str]:
        if not isinstance(raw, list) or not raw or not all(isinstance(a, str) for a in raw):
            raise ValueError("empty argv")
        out = list(raw)
        if self.v == "argv_strips_nul":
            out = [a.replace("\x00", "") for a in out]
        else:
            for a in out:
                self._check_nul(a, "argv")
        if self.v == "argv_drops_leading_dash":
            out = [out[0], *(a for a in out[1:] if not a.startswith("-"))]
        return out

    def _env(self, spec: dict | None, for_sandbox: bool = False) -> dict[str, str]:
        spec = spec or {"kind": "inherit"}
        kind = spec.get("kind", "inherit")
        if kind == "inherit":
            return dict(os.environ)
        if kind == "overlay":
            env = dict(os.environ)
            if self.v != "env_overlay_ignores_unset":
                for k in spec.get("unset") or ():
                    self._check_nul(k, "env")
                    env.pop(k, None)
            for k, val in (spec.get("set") or {}).items():
                self._check_nul(k, "env")
                self._check_nul(val, "env")
                env[k] = val
            return env
        if kind == "clear":
            if self.v == "env_clear_keeps_parent" or (for_sandbox and self.v == "sandbox_leaks_host_env"):
                env = dict(os.environ)
            else:
                env = {}
            for k, val in (spec.get("set") or {}).items():
                self._check_nul(k, "env")
                self._check_nul(val, "env")
                env[k] = val
            return env
        raise ValueError("bad env kind")

    def _decode(self, data: bytes | None, mode: str) -> str | None:
        if data is None:
            return None
        if mode == "bytes":
            return base64.b64encode(data).decode()
        if mode == "os_bytes":
            if self.v == "decode_os_bytes_lossy":
                return base64.b64encode(data.decode("utf-8", "replace").encode("utf-8")).decode()
            return base64.b64encode(data).decode()
        if mode == "utf8_strict":
            if self.v == "decode_strict_uses_replace":
                return data.decode("utf-8", "replace")
            return data.decode("utf-8", "strict")
        if mode == "utf8_lossy":
            if self.v == "decode_lossy_uses_ignore":
                return data.decode("utf-8", "ignore")
            if self.v == "decode_lossy_is_strict":
                return data.decode("utf-8", "strict")
            return data.decode("utf-8", "replace")
        raise ValueError("bad decode")

    def _exit(self, rc: int) -> dict:
        if rc < 0:
            sig = -rc
            if self.v == "exit_signal_positive":
                return {"exit": sig, "signal": None, "python_rc": sig}
            if self.v == "exit_signal_128_plus":
                return {"exit": None, "signal": sig, "python_rc": 128 + sig}
            return {"exit": None, "signal": sig, "python_rc": rc}
        if self.v == "exit_clamps_nonzero_to_1" and rc != 0:
            return {"exit": 1, "signal": None, "python_rc": 1}
        return {"exit": rc, "signal": None, "python_rc": rc}

    def _os_err(self, exc: OSError, argv: list[str], cwd: str | None) -> dict:
        if exc.errno == _errno.ENOENT:
            if self.v == "missing_returns_rc_127":
                return {"got": {"exit": 127, "signal": None, "python_rc": 127, "stdout": "", "stderr": "", "truncated": False}}
            return self._err("NotFound", "not found", argv)
        if exc.errno in (_errno.EACCES, _errno.EISDIR, _errno.ENOEXEC):
            if self.v == "missing_conflated_with_eacces":
                return self._err("NotFound", "not found", argv)
            return self._err("NotExecutable", "not executable", argv)
        return self._err("Spawn", f"errno {exc.errno}", argv)

    def _open_stdio(self, args: dict):
        opened = []
        si = args.get("stdin") or {"kind": "null"}
        sk = si.get("kind", "null")
        stdin_bytes = None
        if sk == "null" or (sk == "bytes_b64" and self.v == "collect_ignores_stdin"):
            stdin_arg = subprocess.DEVNULL
        elif sk == "bytes_b64":
            stdin_arg = subprocess.PIPE
            stdin_bytes = base64.b64decode(si.get("data", ""))
        elif sk == "file":
            self._check_nul(si["path"], "stdin.path")
            f = open(si["path"], "rb")
            opened.append(f)
            stdin_arg = f
        else:
            raise ValueError("bad stdin")

        so = args.get("stdout", "capture")
        if so == "capture":
            stdout_arg = subprocess.PIPE
        elif so == "null":
            stdout_arg = subprocess.DEVNULL
        elif isinstance(so, dict) and "file" in so:
            self._check_nul(so["file"], "stdout.file")
            f = open(so["file"], "wb")
            opened.append(f)
            stdout_arg = f
        else:
            raise ValueError("bad stdout")

        se = args.get("stderr", "capture")
        if se == "capture":
            stderr_arg = subprocess.PIPE
        elif se == "null":
            stderr_arg = subprocess.DEVNULL
        elif se == "merge":
            stderr_arg = subprocess.PIPE if self.v == "collect_does_not_merge_stderr" else subprocess.STDOUT
        elif isinstance(se, dict) and "file_append" in se:
            self._check_nul(se["file_append"], "stderr.file_append")
            f = open(se["file_append"], "ab")
            opened.append(f)
            stderr_arg = f
        else:
            raise ValueError("bad stderr")
        return stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened

    def _pump(
        self, proc: subprocess.Popen, stdin_bytes: bytes | None, timeout_s: float | None, max_bytes: int | None, cancel_s: float | None = None
    ) -> tuple[bytes | None, bytes | None, bool, str | None]:
        if self.v == "collect_ignores_max_bytes":
            max_bytes = None
        if self.v == "collect_reads_stdout_before_stderr":
            return self._pump_sequential_bug(proc, stdin_bytes, timeout_s, max_bytes)
        if self.v == "honest_threaded_io":
            return self._pump_threaded(proc, stdin_bytes, timeout_s, max_bytes, cancel_s)
        chunk_sz = 257 if self.v == "honest_small_chunks" else 65536
        poll_dt = 0.005 if self.v == "honest_fast_poll" else 0.04
        sel = selectors.DefaultSelector()
        out_b, err_b, trunc = bytearray(), bytearray(), False
        has_out, has_err = proc.stdout is not None, proc.stderr is not None
        iv = memoryview(stdin_bytes) if stdin_bytes is not None else memoryview(b"")
        ip = 0
        if proc.stdin is not None:
            if not len(iv):
                with contextlib.suppress(OSError):
                    proc.stdin.close()
            else:
                os.set_blocking(proc.stdin.fileno(), False)
                sel.register(proc.stdin, selectors.EVENT_WRITE, "in")
        if proc.stdout is not None:
            os.set_blocking(proc.stdout.fileno(), False)
            sel.register(proc.stdout, selectors.EVENT_READ, "out")
        if proc.stderr is not None:
            os.set_blocking(proc.stderr.fileno(), False)
            sel.register(proc.stderr, selectors.EVENT_READ, "err")
        now = time.monotonic()
        dl = now + timeout_s if timeout_s is not None else None
        ca = now + cancel_s if cancel_s is not None else None
        reason = None
        try:
            while sel.get_map():
                now = time.monotonic()
                if ca is not None and now >= ca:
                    reason = "cancelled"
                    break
                if dl is not None and now >= dl:
                    reason = "timeout"
                    break
                w = poll_dt
                for t in (dl, ca):
                    if t is not None:
                        w = min(w, max(0.0, t - now))
                for key, _ in sel.select(timeout=w):
                    tag, fobj = key.data, key.fileobj
                    if tag == "in":
                        try:
                            ip += os.write(fobj.fileno(), iv[ip : ip + chunk_sz])
                        except BlockingIOError, InterruptedError:
                            continue
                        except OSError:
                            ip = len(iv)
                        if ip >= len(iv):
                            sel.unregister(fobj)
                            with contextlib.suppress(OSError):
                                fobj.close()
                    else:
                        try:
                            ch = os.read(fobj.fileno(), chunk_sz)
                        except BlockingIOError, InterruptedError:
                            continue
                        except OSError:
                            ch = b""
                        if not ch:
                            sel.unregister(fobj)
                            with contextlib.suppress(OSError):
                                fobj.close()
                            continue
                        buf = out_b if tag == "out" else err_b
                        if max_bytes is None:
                            buf.extend(ch)
                        else:
                            room = max_bytes - len(buf)
                            if room > 0:
                                buf.extend(ch[:room])
                            if len(ch) > room:
                                trunc = True
            if reason is None:
                while proc.poll() is None:
                    now = time.monotonic()
                    if ca is not None and now >= ca:
                        reason = "cancelled"
                        break
                    if dl is not None and now >= dl:
                        reason = "timeout"
                        break
                    time.sleep(0.005)
        finally:
            keep_pipes = reason == "timeout" and self.v in ("grandchild_pipe_hangs_on_timeout", "group_escaped_grandchild_hangs")
            for key in list(sel.get_map().values()):
                sel.unregister(key.fileobj)
                if not keep_pipes:
                    with contextlib.suppress(OSError):
                        key.fileobj.close()
            sel.close()
        if self.v == "collect_max_bytes_no_truncated_flag":
            trunc = False
        return (bytes(out_b) if has_out else None), (bytes(err_b) if has_err else None), trunc, reason

    def _pump_sequential_bug(self, proc, stdin_bytes, timeout_s, max_bytes):
        # Deliberately reads stdout to EOF before starting stderr -> deadlocks on dual flood!
        if proc.stdin is not None:
            if stdin_bytes:
                with contextlib.suppress(OSError):
                    proc.stdin.write(stdin_bytes)
            with contextlib.suppress(OSError):
                proc.stdin.close()
        out_b, err_b = bytearray(), bytearray()
        dl = time.monotonic() + timeout_s if timeout_s is not None else None
        for fobj, buf in ((proc.stdout, out_b), (proc.stderr, err_b)):
            if fobj is None:
                continue
            fd = fobj.fileno()
            os.set_blocking(fd, False)
            while True:
                left = (dl - time.monotonic()) if dl is not None else 5.0
                if left <= 0:
                    return bytes(out_b), bytes(err_b), False, "timeout"
                r, _, _ = selectors.DefaultSelector(), None, None
                r.register(fd, selectors.EVENT_READ)
                ev = r.select(timeout=left)
                r.close()
                if not ev:
                    return bytes(out_b), bytes(err_b), False, "timeout"
                ch = os.read(fd, 65536)
                if not ch:
                    break
                buf.extend(ch)
        proc.wait(timeout=1.0)
        return (bytes(out_b) if proc.stdout else None), (bytes(err_b) if proc.stderr else None), False, None

    def _pump_threaded(self, proc, stdin_bytes, timeout_s, max_bytes, cancel_s):
        out_b, err_b, state = bytearray(), bytearray(), {"trunc": False}
        has_out, has_err = proc.stdout is not None, proc.stderr is not None

        def _feed():
            if proc.stdin is not None:
                try:
                    if stdin_bytes:
                        proc.stdin.write(stdin_bytes)
                    proc.stdin.close()
                except OSError:
                    pass

        def _drain(fobj, buf):
            if fobj is None:
                return
            fd = fobj.fileno()
            while True:
                try:
                    ch = os.read(fd, 65536)
                except OSError:
                    break
                if not ch:
                    break
                if max_bytes is None:
                    buf.extend(ch)
                else:
                    room = max_bytes - len(buf)
                    if room > 0:
                        buf.extend(ch[:room])
                    if len(ch) > room:
                        state["trunc"] = True

        ts = [
            threading.Thread(target=_feed, daemon=True),
            threading.Thread(target=_drain, args=(proc.stdout, out_b), daemon=True),
            threading.Thread(target=_drain, args=(proc.stderr, err_b), daemon=True),
        ]
        for t in ts:
            t.start()
        now = time.monotonic()
        dl = now + timeout_s if timeout_s is not None else None
        ca = now + cancel_s if cancel_s is not None else None
        reason = None
        while any(t.is_alive() for t in ts) or proc.poll() is None:
            now = time.monotonic()
            if ca is not None and now >= ca:
                reason = "cancelled"
                break
            if dl is not None and now >= dl:
                reason = "timeout"
                break
            time.sleep(0.008)
        for fobj in (proc.stdin, proc.stdout, proc.stderr):
            if fobj is not None:
                with contextlib.suppress(OSError):
                    fobj.close()
        return (bytes(out_b) if has_out else None), (bytes(err_b) if has_err else None), state["trunc"], reason

    def _stop_group(self, proc: subprocess.Popen, stop_spec) -> None:
        if isinstance(stop_spec, dict) and "term_then_kill_ms" in stop_spec:
            grace_s = max(0.0, float(stop_spec["term_then_kill_ms"]) / 1000.0)
            if self.v == "group_skips_sigterm":
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(proc.pid, signal.SIGKILL)
                with contextlib.suppress(subprocess.TimeoutExpired):
                    proc.wait(timeout=1.0)
                return
            with contextlib.suppress(ProcessLookupError):
                os.killpg(proc.pid, signal.SIGTERM)
            if self.v == "group_waits_full_grace_after_exit":
                time.sleep(grace_s)
            else:
                end = time.monotonic() + grace_s
                while proc.poll() is None and time.monotonic() < end:
                    time.sleep(min(0.01, max(0.0, end - time.monotonic())))
                if proc.poll() is not None:
                    return
            if self.v == "group_no_sigkill_escalation":
                return
        if self.v in ("group_timeout_misses_pipe_grandchild", "cancel_kills_only_leader"):
            with contextlib.suppress(ProcessLookupError):
                proc.kill()
        else:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(proc.pid, signal.SIGKILL)
        with contextlib.suppress(subprocess.TimeoutExpired):
            proc.wait(timeout=1.0)

    def _prep_spawn(self, argv: list[str], nice_delta: int | None, pdeathsig: bool) -> list[str]:
        if nice_delta is not None and self.v != "nice_ignored":
            delta = str(int(nice_delta))
            if self.v == "honest_preexec_nice":
                argv = ["fixture-launch", "nice", delta, *argv]
            else:
                argv = ["nice", "-n", delta, *argv]
        if pdeathsig:
            if self.v == "honest_preexec_pdeathsig":
                return _with_pdeathsig(argv)
            return ["setpriv", "--pdeathsig", "KILL", *argv]
        return argv

    def collect(self, args: dict) -> dict:
        argv = self._argv(args.get("argv"))
        cwd = None if self.v == "cwd_ignored" else args.get("cwd")
        if cwd is not None:
            self._check_nul(cwd, "cwd")
        env = self._env(args.get("env"))
        decode = args.get("decode", "bytes")
        timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
        if timeout_s is not None and self.v == "collect_timeout_quadruples_deadline":
            timeout_s *= 4.5
        max_bytes = args.get("max_bytes")
        run_argv = self._prep_spawn(argv, args.get("nice"), False)
        stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = self._open_stdio(args)
        leak_fd = None
        try:
            pass_fds = ()
            if self.v == "fd_leaked_to_child":
                leak_fd = os.open(os.devnull, os.O_RDONLY)
                pass_fds = (leak_fd,)
            if self.v == "honest_asyncio":
                return self._collect_async(run_argv, stdin_arg, stdin_bytes, stdout_arg, stderr_arg, cwd, env, decode, timeout_s, max_bytes)
            own_sess = self.v == "collect_timeout_kills_group"
            try:
                if self.v == "argv_uses_shell":
                    proc = subprocess.Popen(
                        " ".join(run_argv),
                        shell=True,
                        stdin=stdin_arg,
                        stdout=stdout_arg,
                        stderr=stderr_arg,
                        cwd=cwd,
                        env=env,
                        close_fds=True,
                    )
                else:
                    proc = subprocess.Popen(
                        run_argv,
                        stdin=stdin_arg,
                        stdout=stdout_arg,
                        stderr=stderr_arg,
                        cwd=cwd,
                        env=env,
                        start_new_session=own_sess,
                        pass_fds=pass_fds,
                        close_fds=True,
                    )
            except OSError as exc:
                return self._os_err(exc, argv, cwd)
            out_b, err_b, trunc, reason = self._pump(proc, stdin_bytes, timeout_s, max_bytes)
            if reason == "timeout":
                if self.v == "grandchild_pipe_hangs_on_timeout":
                    # Bug: drains stdout to EOF after killing child -> hangs on pipe-holding grandchild!
                    with contextlib.suppress(ProcessLookupError):
                        proc.kill()
                    proc.wait()
                    if proc.stdout is not None:
                        os.set_blocking(proc.stdout.fileno(), True)
                        with contextlib.suppress(OSError):
                            proc.stdout.read()
                            proc.stdout.close()
                    if proc.stderr is not None:
                        with contextlib.suppress(OSError):
                            proc.stderr.close()
                elif self.v == "collect_timeout_kills_group":
                    self._stop_group(proc, "kill")
                elif self.v != "collect_timeout_forgets_kill":
                    with contextlib.suppress(ProcessLookupError):
                        proc.kill()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        proc.wait(timeout=1.0)
                p_out = b"" if self.v == "collect_timeout_drops_partial" else (out_b or b"")
                p_err = b"" if self.v == "collect_timeout_drops_partial" else (err_b or b"")
                return self._err(
                    "Timeout",
                    "timeout",
                    argv,
                    partial={
                        "stdout_b64": base64.b64encode(p_out).decode(),
                        "stderr_b64": base64.b64encode(p_err).decode(),
                    },
                )
            if self.v == "exit_drops_stderr_on_zero" and proc.returncode == 0 and err_b is not None:
                err_b = b""
            try:
                out_v = self._decode(out_b, decode)
                err_v = self._decode(err_b, decode)
            except UnicodeDecodeError:
                return self._err("Decode", "invalid utf-8", argv)
            return {"got": {**self._exit(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": trunc}}
        finally:
            if leak_fd is not None:
                with contextlib.suppress(OSError):
                    os.close(leak_fd)
            for f in opened:
                with contextlib.suppress(OSError):
                    f.close()

    def _collect_async(self, run_argv, stdin_arg, stdin_bytes, stdout_arg, stderr_arg, cwd, env, decode, timeout_s, max_bytes) -> dict:
        async def _go():
            try:
                proc = await asyncio.create_subprocess_exec(
                    *run_argv,
                    stdin=stdin_arg,
                    stdout=stdout_arg,
                    stderr=stderr_arg,
                    cwd=cwd,
                    env=env,
                )
            except OSError as exc:
                return self._os_err(exc, run_argv, cwd)
            out_b, err_b, state = bytearray(), bytearray(), {"trunc": False}

            async def _feed():
                if proc.stdin is not None:
                    try:
                        if stdin_bytes:
                            proc.stdin.write(stdin_bytes)
                            await proc.stdin.drain()
                        proc.stdin.close()
                    except OSError:
                        pass

            async def _read(stream, buf):
                if stream is None:
                    return
                while True:
                    ch = await stream.read(65536)
                    if not ch:
                        break
                    if max_bytes is None:
                        buf.extend(ch)
                    else:
                        room = max_bytes - len(buf)
                        if room > 0:
                            buf.extend(ch[:room])
                        if len(ch) > room:
                            state["trunc"] = True

            tasks = [asyncio.create_task(_feed()), asyncio.create_task(_read(proc.stdout, out_b)), asyncio.create_task(_read(proc.stderr, err_b)), asyncio.create_task(proc.wait())]
            try:
                await asyncio.wait_for(asyncio.gather(*tasks), timeout=timeout_s)
            except TimeoutError:
                for t in tasks:
                    t.cancel()
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
                with contextlib.suppress(Exception):
                    await asyncio.wait_for(proc.wait(), timeout=1.0)
                return self._err(
                    "Timeout",
                    "timeout",
                    run_argv,
                    partial={
                        "stdout_b64": base64.b64encode(bytes(out_b)).decode(),
                        "stderr_b64": base64.b64encode(bytes(err_b)).decode(),
                    },
                )
            try:
                out_v = self._decode(bytes(out_b) if proc.stdout is not None else None, decode)
                err_v = self._decode(bytes(err_b) if proc.stderr is not None else None, decode)
            except UnicodeDecodeError:
                return self._err("Decode", "invalid utf-8", run_argv)
            return {"got": {**self._exit(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": state["trunc"]}}

        return asyncio.run(_go())

    def group(self, args: dict) -> dict:
        argv = self._argv(args.get("argv"))
        cwd = args.get("cwd")
        if cwd is not None:
            self._check_nul(cwd, "cwd")
        env = self._env(args.get("env"))
        decode = args.get("decode", "bytes")
        timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
        cancel_s = float(args["cancel_after_ms"]) / 1000.0 if args.get("cancel_after_ms") is not None else None
        max_bytes = args.get("max_bytes")
        stop_spec = args.get("stop", "kill")
        run_argv = self._prep_spawn(argv, args.get("nice"), bool(args.get("pdeathsig")))
        stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = self._open_stdio(args)
        try:
            if self.v == "honest_asyncio":
                return self._group_async(run_argv, stdin_arg, stdin_bytes, stdout_arg, stderr_arg, cwd, env, decode, timeout_s, cancel_s, max_bytes, stop_spec)
            try:
                proc = subprocess.Popen(
                    run_argv,
                    stdin=stdin_arg,
                    stdout=stdout_arg,
                    stderr=stderr_arg,
                    cwd=cwd,
                    env=env,
                    start_new_session=(self.v != "group_no_setsid"),
                    close_fds=True,
                )
            except OSError as exc:
                return self._os_err(exc, argv, cwd)
            out_b, err_b, trunc, reason = self._pump(proc, stdin_bytes, timeout_s, max_bytes, cancel_s)
            if reason is not None:
                if reason == "cancelled" and self.v == "cancel_forgets_kill":
                    return self._err("Cancelled", "cancelled", argv)
                self._stop_group(proc, stop_spec)
                if reason == "timeout" and self.v == "group_escaped_grandchild_hangs":
                    # Bug: drains stdout to EOF after killpg -> passes same-pgid, hangs on setsid-escaped grandchild!
                    if proc.stdout is not None:
                        os.set_blocking(proc.stdout.fileno(), True)
                        with contextlib.suppress(OSError):
                            proc.stdout.read()
                            proc.stdout.close()
                    if proc.stderr is not None:
                        with contextlib.suppress(OSError):
                            proc.stderr.close()
                if reason == "cancelled":
                    return self._err("Cancelled", "cancelled", argv)
                return self._err(
                    "Timeout",
                    "timeout",
                    argv,
                    partial={
                        "stdout_b64": base64.b64encode(out_b or b"").decode(),
                        "stderr_b64": base64.b64encode(err_b or b"").decode(),
                    },
                )
            try:
                out_v = self._decode(out_b, decode)
                err_v = self._decode(err_b, decode)
            except UnicodeDecodeError:
                return self._err("Decode", "invalid utf-8", argv)
            return {"got": {**self._exit(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": trunc}}
        finally:
            for f in opened:
                with contextlib.suppress(OSError):
                    f.close()

    def _group_async(self, run_argv, stdin_arg, stdin_bytes, stdout_arg, stderr_arg, cwd, env, decode, timeout_s, cancel_s, max_bytes, stop_spec) -> dict:
        async def _go():
            try:
                proc = await asyncio.create_subprocess_exec(
                    *run_argv,
                    stdin=stdin_arg,
                    stdout=stdout_arg,
                    stderr=stderr_arg,
                    cwd=cwd,
                    env=env,
                    start_new_session=True,
                )
            except OSError as exc:
                return self._os_err(exc, run_argv, cwd)
            out_b, err_b, state = bytearray(), bytearray(), {"trunc": False}

            async def _feed():
                if proc.stdin is not None:
                    try:
                        if stdin_bytes:
                            proc.stdin.write(stdin_bytes)
                            await proc.stdin.drain()
                        proc.stdin.close()
                    except OSError:
                        pass

            async def _read(stream, buf):
                if stream is None:
                    return
                while True:
                    ch = await stream.read(65536)
                    if not ch:
                        break
                    if max_bytes is None:
                        buf.extend(ch)
                    else:
                        room = max_bytes - len(buf)
                        if room > 0:
                            buf.extend(ch[:room])
                        if len(ch) > room:
                            state["trunc"] = True

            tasks = [asyncio.create_task(_feed()), asyncio.create_task(_read(proc.stdout, out_b)), asyncio.create_task(_read(proc.stderr, err_b)), asyncio.create_task(proc.wait())]
            limit = min(x for x in (timeout_s, cancel_s) if x is not None) if (timeout_s is not None or cancel_s is not None) else None
            cancelled = cancel_s is not None and (timeout_s is None or cancel_s <= timeout_s)
            try:
                await asyncio.wait_for(asyncio.gather(*tasks), timeout=limit)
            except TimeoutError:
                for t in tasks:
                    t.cancel()
                if isinstance(stop_spec, dict) and "term_then_kill_ms" in stop_spec:
                    grace_s = max(0.0, float(stop_spec["term_then_kill_ms"]) / 1000.0)
                    with contextlib.suppress(ProcessLookupError):
                        os.killpg(proc.pid, signal.SIGTERM)
                    if proc.returncode is None:
                        with contextlib.suppress(TimeoutError):
                            await asyncio.wait_for(proc.wait(), timeout=grace_s)
                    if proc.returncode is None:
                        with contextlib.suppress(ProcessLookupError):
                            os.killpg(proc.pid, signal.SIGKILL)
                        with contextlib.suppress(Exception):
                            await asyncio.wait_for(proc.wait(), timeout=1.0)
                else:
                    with contextlib.suppress(ProcessLookupError):
                        os.killpg(proc.pid, signal.SIGKILL)
                    if proc.returncode is None:
                        with contextlib.suppress(Exception):
                            await asyncio.wait_for(proc.wait(), timeout=1.0)
                if cancelled:
                    return self._err("Cancelled", "cancelled", run_argv)
                return self._err(
                    "Timeout",
                    "timeout",
                    run_argv,
                    partial={
                        "stdout_b64": base64.b64encode(bytes(out_b)).decode(),
                        "stderr_b64": base64.b64encode(bytes(err_b)).decode(),
                    },
                )
            try:
                out_v = self._decode(bytes(out_b) if proc.stdout is not None else None, decode)
                err_v = self._decode(bytes(err_b) if proc.stderr is not None else None, decode)
            except UnicodeDecodeError:
                return self._err("Decode", "invalid utf-8", run_argv)
            return {"got": {**self._exit(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": state["trunc"]}}

        return asyncio.run(_go())

    def detached(self, args: dict) -> dict:
        mode = args.get("mode")
        if mode == "unit":
            unit = args["unit"]
            self._check_nul(unit, "unit")
            inner = self._argv(args["argv"])
            cmd = ["systemd-run", "--user"]
            if self.v != "unit_drops_collect_flag":
                cmd.append("--collect")
            cmd += ["--quiet", "--unit", unit]
            if args.get("workdir"):
                self._check_nul(args["workdir"], "workdir")
                cmd += ["--working-directory", args["workdir"]]
            for prop in args.get("properties") or ():
                self._check_nul(prop, "property")
                cmd += ["-p", prop]
            if self.v == "unit_leaks_all_env":
                given = dict(os.environ)
            else:
                allow = set(args.get("env_allow") or ())
                given = {k: v for k, v in os.environ.items() if k in allow}
            for k, val in (args.get("env_extra") or {}).items():
                self._check_nul(k, "env")
                self._check_nul(val, "env")
                given[k] = val
            for k in sorted(given):
                cmd.append(f"--setenv={k}={given[k]}")
            cmd += inner
            timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else 20.0
            try:
                done = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout_s)
            except subprocess.TimeoutExpired:
                return self._err("Timeout", "timeout", cmd, partial={"stdout_b64": "", "stderr_b64": ""})
            except OSError as exc:
                return self._os_err(exc, cmd, None)
            ef = self._exit(done.returncode)
            return {"got": {"pid": 0, "exit": ef["exit"], "signal": ef["signal"]}}

        if mode == "broom":
            argv = self._argv(args["argv"])
            if self.v == "broom_killed_with_parent":
                argv = _with_pdeathsig(argv)
            proc = subprocess.Popen(
                argv,
                stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
                close_fds=True,
            )
            if args.get("action", "close_and_wait") == "close_and_wait":
                proc.stdin.close()
                rc = proc.wait(timeout=10)
                ef = self._exit(rc)
                return {"got": {"pid": proc.pid, "exit": ef["exit"], "signal": ef["signal"]}}
            self._keep.append(proc)
            return {"got": {"pid": proc.pid, "exit": None, "signal": None}}

        if mode == "daemon":
            argv = self._argv(args["argv"])
            use_pdeath = self.v != "daemon_missing_pdeathsig"
            run_argv = self._prep_spawn(argv, None, use_pdeath)
            proc = subprocess.Popen(
                run_argv,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
                close_fds=True,
            )
            rf = args.get("ready_file")
            if rf:
                end = time.monotonic() + float(args.get("ready_timeout_ms", 5000)) / 1000.0
                while not os.path.isfile(rf) or "\n" not in open(rf).read():
                    if time.monotonic() > end:
                        self._stop_group(proc, "kill")
                        return self._err("Timeout", "daemon ready timeout", argv, partial={"stdout_b64": "", "stderr_b64": ""})
                    time.sleep(0.02)
            if args.get("action") == "kill_group":
                self._stop_group(proc, "kill")
                ef = self._exit(proc.returncode if proc.returncode is not None else -signal.SIGKILL)
                return {"got": {"pid": proc.pid, "exit": ef["exit"], "signal": ef["signal"]}}
            self._keep.append(proc)
            return {"got": {"pid": proc.pid, "exit": None, "signal": None}}

        return self._err("InvalidArg", f"unknown detached mode: {mode}")

    def helper(self, args: dict) -> dict:
        argv = self._argv(args["argv"])
        env = self._env(args.get("env"))
        cwd = args.get("cwd")
        if cwd is not None:
            self._check_nul(cwd, "cwd")
        nice_delta = None if self.v == "helper_watcher_drops_nice" else args.get("nice")
        run_argv = self._prep_spawn(argv, nice_delta, False)
        framing = args["framing"]
        on_timeout = args.get("on_timeout", "kill")
        max_line = (1 << 30) if self.v == "helper_ignores_max_line_bytes" else int(args.get("max_line_bytes", 1 << 25))
        ops = args.get("ops") or []
        results = []

        if framing == "array_id":
            lock = threading.Lock()
            state = {"proc": None, "asked": {}, "count": 0, "dead": False}

            def _let_go(p):
                with lock:
                    if state["proc"] is p:
                        state["proc"] = None
                with contextlib.suppress(ProcessLookupError):
                    p.kill()

            def _reader(p, asked):
                with contextlib.suppress(ValueError, OSError):
                    for line in p.stdout:
                        rid, good, res = json.loads(line)
                        fut = asked.pop(rid, None)
                        if fut is not None and not fut.done():
                            fut.set_result((good, res))
                _let_go(p)
                with contextlib.suppress(Exception):
                    p.wait(timeout=2)
                for fut in list(asked.values()):
                    if not fut.done():
                        fut.set_result((False, "__EOF__"))

            def _ensure():
                if state["proc"] is None:
                    if state["dead"] and self.v == "helper_no_restart_after_kill":
                        raise RuntimeError("helper dead")
                    p = subprocess.Popen(run_argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, cwd=cwd, env=env, close_fds=True)
                    asked = {}
                    state["proc"], state["asked"] = p, asked
                    threading.Thread(target=_reader, args=(p, asked), daemon=True).start()
                return state["proc"], state["asked"]

            def _ask_one(call):
                payload = call["payload"]
                to_s = float(call["timeout_ms"]) / 1000.0 if call.get("timeout_ms") is not None else 5.0
                with lock:
                    try:
                        p, asked = _ensure()
                    except RuntimeError:
                        return {"ok": False, "value": None, "error": "HelperEnded", "pid": None}
                    state["count"] += 1
                    rid, fut = state["count"], concurrent.futures.Future()
                    asked[rid] = fut
                    p.stdin.write(json.dumps([rid, *payload]) + "\n")
                    p.stdin.flush()
                try:
                    good, res = fut.result(timeout=to_s)
                except concurrent.futures.TimeoutError:
                    pid = p.pid
                    if on_timeout == "kill" and self.v != "helper_kill_leaves_child_alive":
                        state["dead"] = True
                        _let_go(p)
                        with contextlib.suppress(Exception):
                            p.wait(timeout=1.0)
                    return {"ok": False, "value": None, "error": "Timeout", "pid": pid}
                if not good:
                    if res == "__EOF__":
                        err = "Timeout" if self.v == "helper_eof_wrong_error" else "HelperEnded"
                        return {"ok": False, "value": None, "error": err, "pid": p.pid}
                    return {"ok": False, "value": None, "error": res, "pid": p.pid}
                return {"ok": True, "value": res, "error": None, "pid": p.pid}

            for op in ops:
                k = op["op"]
                if k == "warm":
                    with lock:
                        p, _ = _ensure()
                    results.append({"ok": True, "value": None, "error": None, "pid": p.pid})
                elif k == "close":
                    p = state["proc"]
                    if p is not None:
                        _let_go(p)
                        with contextlib.suppress(Exception):
                            p.wait(timeout=2)
                    results.append({"ok": True, "value": None, "error": None, "pid": None})
                elif k == "ask":
                    results.append(_ask_one(op))
                elif k == "ask_parallel":
                    with concurrent.futures.ThreadPoolExecutor(max_workers=len(op["calls"])) as pool:
                        futs = [pool.submit(_ask_one, c) for c in op["calls"]]
                        if self.v == "helper_no_multiplex_order":
                            vals = [f.result() for f in concurrent.futures.as_completed(futs)]
                        else:
                            vals = [f.result() for f in futs]
                    pid = state["proc"].pid if state["proc"] is not None else None
                    results.append({"ok": True, "value": vals, "error": None, "pid": pid})
            alive = state["proc"] is not None and state["proc"].poll() is None
            return {"got": {"results": results, "alive_at_end": alive}}

        if framing == "object_until":

            async def _run_obj():
                proc = None
                asked: dict[int, asyncio.Queue] = {}
                listen_task = None
                cnt = 0

                async def _listen(p):
                    try:
                        while True:
                            row = await p.stdout.readline()
                            if not row:
                                break
                            part = json.loads(row)
                            q = asked.get(part.get("id"))
                            if q is not None:
                                q.put_nowait(part)
                    except ValueError:
                        for q in asked.values():
                            q.put_nowait({"__err__": "HelperError"})
                        return
                    for q in asked.values():
                        q.put_nowait({"__err__": "HelperEnded"})

                async def _wake():
                    nonlocal proc, listen_task
                    if proc is None or proc.returncode is not None:
                        proc = await asyncio.create_subprocess_exec(
                            *run_argv,
                            stdin=asyncio.subprocess.PIPE,
                            stdout=asyncio.subprocess.PIPE,
                            stderr=asyncio.subprocess.DEVNULL,
                            limit=max_line,
                            cwd=cwd,
                            env=env,
                        )
                        listen_task = asyncio.create_task(_listen(proc))
                    return proc

                for op in ops:
                    k = op["op"]
                    if k == "warm":
                        p = await _wake()
                        results.append({"ok": True, "value": None, "error": None, "pid": p.pid})
                    elif k == "close":
                        if proc is not None and proc.returncode is None:
                            with contextlib.suppress(ProcessLookupError):
                                proc.kill()
                            await proc.wait()
                        results.append({"ok": True, "value": None, "error": None, "pid": None})
                    elif k == "ask":
                        p = await _wake()
                        cnt += 1
                        rid = cnt
                        q = asked[rid] = asyncio.Queue()
                        to_s = float(op["timeout_ms"]) / 1000.0 if op.get("timeout_ms") is not None else 5.0
                        uk = op.get("until_key", "lines")
                        p.stdin.write((json.dumps({"id": rid, **(op.get("payload") or {})}) + "\n").encode())
                        await p.stdin.drain()
                        collected = []
                        try:
                            async with asyncio.timeout(to_s):
                                while True:
                                    part = await q.get()
                                    if "__err__" in part:
                                        results.append({"ok": False, "value": None, "error": part["__err__"], "pid": p.pid})
                                        break
                                    if "error" in part:
                                        results.append({"ok": False, "value": None, "error": part["error"], "pid": p.pid})
                                        break
                                    collected.append(part)
                                    if uk in part:
                                        results.append({"ok": True, "value": collected, "error": None, "pid": p.pid})
                                        break
                        except TimeoutError:
                            if on_timeout == "kill" or self.v == "helper_keep_kills_on_timeout":
                                with contextlib.suppress(ProcessLookupError):
                                    p.kill()
                                await p.wait()
                                proc = None
                            results.append({"ok": False, "value": None, "error": "Timeout", "pid": p.pid})
                        finally:
                            asked.pop(rid, None)
                return proc is not None and proc.returncode is None

            alive = asyncio.run(_run_obj())
            return {"got": {"results": results, "alive_at_end": alive}}

        # Sequential key_match & empty_line
        proc = None

        def _ensure_seq():
            nonlocal proc
            if proc is None or proc.poll() is not None:
                proc = subprocess.Popen(run_argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, cwd=cwd, env=env, close_fds=True)
            return proc

        for op in ops:
            k = op["op"]
            if k == "warm":
                p = _ensure_seq()
                results.append({"ok": True, "value": None, "error": None, "pid": p.pid})
            elif k == "close":
                if proc is not None:
                    with contextlib.suppress(ProcessLookupError):
                        proc.kill()
                    proc.wait()
                    proc = None
                results.append({"ok": True, "value": None, "error": None, "pid": None})
            elif k == "ask":
                p = _ensure_seq()
                p.stdin.write(json.dumps(op["payload"]) + "\n")
                p.stdin.flush()
                if framing == "empty_line":
                    said = p.stdout.readline()
                    if said == "\n" or (said != "" and self.v == "helper_survey_accepts_nonempty_line"):
                        results.append({"ok": True, "value": "", "error": None, "pid": p.pid})
                    elif said == "":
                        p.wait()
                        results.append({"ok": False, "value": None, "error": "HelperEnded", "pid": p.pid})
                    else:
                        results.append({"ok": False, "value": None, "error": "HelperError", "pid": p.pid})
                else:
                    if op.get("answer_key"):
                        ak, got = op["answer_key"], None
                        for line in p.stdout:
                            row = json.loads(line)
                            if ak in row:
                                got = row[ak]
                                break
                        if got is None:
                            p.wait()
                            results.append({"ok": False, "value": None, "error": "HelperEnded", "pid": p.pid})
                        else:
                            results.append({"ok": True, "value": got, "error": None, "pid": p.pid})
                    else:
                        ik, dk, items, ended = op.get("item_key", "window"), op.get("done_key", "done"), [], False
                        for line in p.stdout:
                            row = json.loads(line)
                            if dk in row:
                                ended = True
                                break
                            if ik in row:
                                items.append(row)
                        if not ended:
                            p.wait()
                            results.append({"ok": False, "value": None, "error": "HelperEnded", "pid": p.pid})
                        else:
                            results.append({"ok": True, "value": items, "error": None, "pid": p.pid})
        alive = proc is not None and proc.poll() is None
        return {"got": {"results": results, "alive_at_end": alive}}

    def pipe(self, args: dict) -> dict:
        f1, f2 = args["first"], args["second"]
        argv1, argv2 = self._argv(f1["argv"]), self._argv(f2["argv"])
        cwd1, cwd2 = f1.get("cwd"), f2.get("cwd")
        for c in (cwd1, cwd2):
            if c is not None:
                self._check_nul(c, "cwd")
        env1, env2 = self._env(f1.get("env")), self._env(f2.get("env"))
        decode = args.get("decode", "bytes")
        timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
        max_bytes = args.get("max_bytes")
        own_sess = bool(args.get("own_session", False))
        si1 = f1.get("stdin") or {"kind": "null"}
        stdin_bytes = base64.b64decode(si1["data"]) if si1.get("kind") == "bytes_b64" else None

        if self.v == "pipe_buffers_first_before_second":
            # Bug: runs first completely before spawning second -> times out on infinite producer!
            r1 = self.collect({"argv": argv1, "env": f1.get("env"), "cwd": cwd1, "stdin": si1, "decode": "bytes", "timeout_ms": args.get("timeout_ms")})
            if "raises" in r1:
                return r1
            r2 = self.collect({"argv": argv2, "env": f2.get("env"), "cwd": cwd2, "stdin": {"kind": "bytes_b64", "data": r1["got"]["stdout"]}, "decode": decode, "timeout_ms": args.get("timeout_ms")})
            if "raises" in r2:
                return r2
            g1, g2 = r1["got"], r2["got"]
            e1_v = self._decode(base64.b64decode(g1["stderr"] or ""), decode)
            return {
                "got": {
                    "first_exit": g1["exit"],
                    "first_signal": g1["signal"],
                    "second_exit": g2["exit"],
                    "second_signal": g2["signal"],
                    "pipefail_ok": (g1["exit"] == 0 and g2["exit"] == 0),
                    "stdout": g2["stdout"],
                    "first_stderr": e1_v,
                    "second_stderr": g2["stderr"],
                    "truncated": g2["truncated"],
                }
            }

        in_arg = subprocess.PIPE if stdin_bytes is not None else subprocess.DEVNULL
        p1 = p2 = None
        try:
            try:
                p1 = subprocess.Popen(
                    argv1,
                    stdin=in_arg,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL if self.v == "pipe_drops_first_stderr" else subprocess.PIPE,
                    cwd=cwd1,
                    env=env1,
                    start_new_session=own_sess,
                    close_fds=True,
                )
            except OSError as exc:
                return self._os_err(exc, argv1, cwd1)
            try:
                p2 = subprocess.Popen(argv2, stdin=p1.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd2, env=env2, start_new_session=own_sess, close_fds=True)
            except OSError as exc:
                p1.stdout.close()
                p1.kill()
                p1.wait()
                return self._os_err(exc, argv2, cwd2)
            p1.stdout.close()
            sel = selectors.DefaultSelector()
            bufs = {"out": bytearray(), "e1": bytearray(), "e2": bytearray()}
            trunc, iv, ip = False, memoryview(stdin_bytes or b""), 0
            if p1.stdin is not None:
                if not len(iv):
                    with contextlib.suppress(OSError):
                        p1.stdin.close()
                else:
                    os.set_blocking(p1.stdin.fileno(), False)
                    sel.register(p1.stdin, selectors.EVENT_WRITE, "in")
            for tag, fobj in (("out", p2.stdout), ("e1", p1.stderr), ("e2", p2.stderr)):
                if fobj is not None:
                    os.set_blocking(fobj.fileno(), False)
                    sel.register(fobj, selectors.EVENT_READ, tag)
            dl = time.monotonic() + timeout_s if timeout_s is not None else None
            timed_out = False
            try:
                while sel.get_map():
                    now = time.monotonic()
                    if dl is not None and now >= dl:
                        timed_out = True
                        break
                    w = 0.04 if dl is None else min(0.04, max(0.0, dl - now))
                    for key, _ in sel.select(timeout=w):
                        tag, fobj = key.data, key.fileobj
                        if tag == "in":
                            try:
                                ip += os.write(fobj.fileno(), iv[ip : ip + 65536])
                            except BlockingIOError, InterruptedError:
                                continue
                            except OSError:
                                ip = len(iv)
                            if ip >= len(iv):
                                sel.unregister(fobj)
                                with contextlib.suppress(OSError):
                                    fobj.close()
                        else:
                            try:
                                ch = os.read(fobj.fileno(), 65536)
                            except BlockingIOError, InterruptedError:
                                continue
                            except OSError:
                                ch = b""
                            if not ch:
                                sel.unregister(fobj)
                                with contextlib.suppress(OSError):
                                    fobj.close()
                                continue
                            b = bufs[tag]
                            if max_bytes is None:
                                b.extend(ch)
                            else:
                                room = max_bytes - len(b)
                                if room > 0:
                                    b.extend(ch[:room])
                                if len(ch) > room:
                                    trunc = True
                if not timed_out:
                    while p1.poll() is None or p2.poll() is None:
                        if dl is not None and time.monotonic() >= dl:
                            timed_out = True
                            break
                        time.sleep(0.005)
            finally:
                for key in list(sel.get_map().values()):
                    sel.unregister(key.fileobj)
                    with contextlib.suppress(OSError):
                        key.fileobj.close()
                sel.close()
            if timed_out:
                targets = (p1,) if self.v == "pipe_timeout_leaves_second" else (p1, p2)
                for p in targets:
                    if own_sess:
                        self._stop_group(p, "kill")
                    else:
                        with contextlib.suppress(ProcessLookupError):
                            p.kill()
                        with contextlib.suppress(subprocess.TimeoutExpired):
                            p.wait(timeout=1.0)
                return self._err(
                    "Timeout",
                    "pipe timeout",
                    argv1,
                    partial={
                        "stdout_b64": base64.b64encode(bytes(bufs["out"])).decode(),
                        "stderr_b64": base64.b64encode(bytes(bufs["e2"])).decode(),
                    },
                )
            e1, e2 = self._exit(p1.returncode), self._exit(p2.returncode)
            pfail = (p2.returncode == 0) if self.v == "pipe_ignores_first_exit" else (p1.returncode == 0 and p2.returncode == 0)
            try:
                out_v = self._decode(bytes(bufs["out"]), decode)
                e1_v = self._decode(bytes(bufs["e1"]), decode)
                e2_v = self._decode(bytes(bufs["e2"]), decode)
            except UnicodeDecodeError:
                return self._err("Decode", "invalid utf-8", argv2)
            return {
                "got": {
                    "first_exit": e1["exit"],
                    "first_signal": e1["signal"],
                    "second_exit": e2["exit"],
                    "second_signal": e2["signal"],
                    "pipefail_ok": pfail,
                    "stdout": out_v,
                    "first_stderr": e1_v,
                    "second_stderr": e2_v,
                    "truncated": trunc,
                }
            }
        finally:
            if self.v != "pipe_timeout_leaves_second":
                for p in (p1, p2):
                    if p is not None and p.poll() is None:
                        with contextlib.suppress(OSError):
                            p.kill()
                            p.wait(timeout=1.0)

    def stream(self, args: dict) -> dict:
        mode = args["mode"]
        argv = self._argv(args["argv"])
        env = self._env(args.get("env"))
        cwd = args.get("cwd")
        if cwd is not None:
            self._check_nul(cwd, "cwd")

        if mode == "feed_stdin":
            chunks = [base64.b64decode(c) for c in args.get("chunks_b64") or []]
            if self.v == "stream_feed_corrupts_binary":
                chunks = [c.decode("utf-8", "replace").encode("utf-8") for c in chunks]
            cancel_after = args.get("cancel_after_chunks")
            try:
                proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, cwd=cwd, env=env, close_fds=True)
            except OSError as exc:
                return self._os_err(exc, argv, cwd)
            for i, ch in enumerate(chunks):
                if cancel_after is not None and i >= int(cancel_after):
                    if self.v == "stream_cancel_leaves_child":
                        self._keep.append(proc)
                        return {"got": {"lines": [], "stopped_early": True, "exit": None, "signal": None}}
                    with contextlib.suppress(ProcessLookupError):
                        proc.kill()
                    proc.wait(timeout=2.0)
                    ef = self._exit(proc.returncode)
                    return {"got": {"lines": [], "stopped_early": True, "exit": ef["exit"], "signal": ef["signal"]}}
                proc.stdin.write(ch)
                proc.stdin.flush()
            proc.stdin.close()
            proc.wait(timeout=10.0)
            ef = self._exit(proc.returncode)
            return {"got": {"lines": [], "stopped_early": False, "exit": ef["exit"], "signal": ef["signal"]}}

        if mode == "read_until":
            stdin_bytes = base64.b64decode(args.get("stdin_b64", ""))
            timeout_s = float(args.get("timeout_ms", 5000)) / 1000.0
            stop_when = args.get("stop_when") or {}
            stop_spec = args.get("stop") or {"term_then_kill_ms": 500}
            try:
                proc = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)
            except OSError as exc:
                return self._os_err(exc, argv, cwd)
            threading.Thread(target=lambda: (proc.stdin.write(stdin_bytes), proc.stdin.close()), daemon=True).start()
            q: queue.Queue = queue.Queue()

            def _take():
                for raw in proc.stdout:
                    q.put(raw)
                q.put(None)

            threading.Thread(target=_take, daemon=True).start()
            lines, stopped_early = [], False
            dl = time.monotonic() + timeout_s
            while True:
                left = dl - time.monotonic()
                if left <= 0:
                    self._stop_group(proc, stop_spec)
                    return self._err("Timeout", "stream timeout", argv, partial={"stdout_b64": "", "stderr_b64": ""})
                try:
                    raw = q.get(timeout=left)
                except queue.Empty:
                    self._stop_group(proc, stop_spec)
                    return self._err("Timeout", "stream timeout", argv, partial={"stdout_b64": "", "stderr_b64": ""})
                if raw is None:
                    break
                try:
                    obj = json.loads(raw)
                except ValueError:
                    continue
                lines.append(obj)
                if isinstance(obj, dict) and all(obj.get(k) == val for k, val in stop_when.items()):
                    stopped_early = True
                    if self.v != "stream_read_until_waits_for_eof":
                        break
            if self.v == "stream_read_until_leaves_group":
                self._keep.append(proc)
                return {"got": {"lines": lines, "stopped_early": stopped_early, "exit": None, "signal": None}}
            self._stop_group(proc, stop_spec)
            with contextlib.suppress(OSError):
                proc.stdout.close()
            ef = self._exit(proc.returncode if proc.returncode is not None else -signal.SIGTERM)
            return {"got": {"lines": lines, "stopped_early": stopped_early, "exit": ef["exit"], "signal": ef["signal"]}}

        return self._err("InvalidArg", f"unknown stream mode: {mode}")

    def sandbox(self, args: dict) -> dict:
        bwrap = args.get("bwrap", "bwrap")
        self._check_nul(bwrap, "bwrap")
        inner = self._argv(args.get("inner_argv"))
        bwrap_argv = list(args.get("bwrap_argv") or [])
        for a in bwrap_argv:
            self._check_nul(a, "bwrap_argv")
        cwd = args.get("cwd")
        if cwd is not None:
            self._check_nul(cwd, "cwd")
        env = self._env(args.get("env"), for_sandbox=True)
        decode = args.get("decode", "bytes")
        timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
        max_bytes = args.get("max_bytes")
        pass_fds = []
        cmd = [bwrap]
        try:
            if args.get("bwrap_args_fd") is not None:
                for a in args["bwrap_args_fd"]:
                    self._check_nul(a, "bwrap_args_fd")
                if self.v == "sandbox_puts_args_in_cmdline":
                    cmd += list(args["bwrap_args_fd"])
                else:
                    r1, w1 = os.pipe()
                    pass_fds.append(r1)
                    os.write(w1, b"\0".join(a.encode() for a in args["bwrap_args_fd"]) + b"\0")
                    os.close(w1)
                    cmd += ["--args", str(r1)]
            if args.get("seccomp_b64") is not None:
                r2, w2 = os.pipe()
                pass_fds.append(r2)
                os.write(w2, base64.b64decode(args["seccomp_b64"]))
                os.close(w2)
                cmd += ["--seccomp", str(r2)]
            if self.v == "sandbox_leaks_extra_fd":
                extra = os.open(os.devnull, os.O_RDONLY)
                pass_fds.append(extra)
            cmd += bwrap_argv + inner
            stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = self._open_stdio(args)
            try:
                try:
                    proc = subprocess.Popen(cmd, stdin=stdin_arg, stdout=stdout_arg, stderr=stderr_arg, cwd=cwd, env=env, pass_fds=tuple(pass_fds), close_fds=True)
                except OSError as exc:
                    return self._os_err(exc, cmd, cwd)
                for fd in pass_fds:
                    os.close(fd)
                pass_fds.clear()
                out_b, err_b, trunc, reason = self._pump(proc, stdin_bytes, timeout_s, max_bytes)
                if reason == "timeout":
                    with contextlib.suppress(ProcessLookupError):
                        proc.kill()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        proc.wait(timeout=1.0)
                    return self._err(
                        "Timeout",
                        "sandbox timeout",
                        cmd,
                        partial={
                            "stdout_b64": base64.b64encode(out_b or b"").decode(),
                            "stderr_b64": base64.b64encode(err_b or b"").decode(),
                        },
                    )
                try:
                    out_v = self._decode(out_b, decode)
                    err_v = self._decode(err_b, decode)
                except UnicodeDecodeError:
                    return self._err("Decode", "invalid utf-8", cmd)
                return {"got": {**self._exit(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": trunc}}
            finally:
                for f in opened:
                    with contextlib.suppress(OSError):
                        f.close()
        finally:
            for fd in pass_fds:
                with contextlib.suppress(OSError):
                    os.close(fd)

    def resolve(self, args: dict) -> dict:
        env_var = args.get("env_var")
        names = args.get("names") or []
        extra_dirs = args.get("extra_dirs") or []
        home_glob = args.get("home_glob")
        fallback = args.get("fallback")
        for s in [env_var, *names, *extra_dirs, home_glob, fallback]:
            if isinstance(s, str):
                self._check_nul(s, "resolve")
        if env_var and os.environ.get(env_var) and self.v != "resolve_ignores_env_var":
            return {"got": {"path": os.environ[env_var]}}
        search_names = names[:1] if self.v == "resolve_skips_alt_names" else names
        for name in search_names:
            if found := shutil.which(name):
                return {"got": {"path": found}}
        if names:
            for d in extra_dirs:
                if found := shutil.which(names[0], path=d):
                    return {"got": {"path": found}}
        if home_glob:
            matches = list(Path.home().glob(home_glob))
            if matches:
                pick = min(matches) if self.v == "resolve_picks_oldest_glob" else max(matches)
                return {"got": {"path": str(pick)}}
        if fallback is not None and self.v != "resolve_drops_fallback":
            return {"got": {"path": fallback}}
        return {"got": {"path": None}}

    def call(self, name: str, args: dict) -> dict:
        fn = {
            "run.collect": self.collect,
            "run.group": self.group,
            "run.detached": self.detached,
            "run.helper": self.helper,
            "run.pipe": self.pipe,
            "run.stream": self.stream,
            "run.sandbox": self.sandbox,
            "run.resolve": self.resolve,
        }.get(name)
        if fn is None:
            return self._err("InvalidArg", f"unknown call: {name}")
        try:
            return fn(args)
        except ValueError:
            raw_argv = args.get("argv") if isinstance(args.get("argv"), list) else None
            return self._err("InvalidArg", "invalid argument", raw_argv)


def run_door(variant: str) -> int:
    if variant != "honest" and variant not in HONEST and variant not in CHEATS:
        sys.exit("unknown control variant")
    # Only consume requests under the same private PATH/HOME and subprocess
    # guard as the oracle. Never turn standalone --door into a host runner.
    from accept import guard_python_door

    guard_python_door()
    door = Door(variant)
    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            req = json.loads(line)
            ans = door.call(req.get("call", ""), req.get("args") or {})
        except Exception as exc:
            print(f"control failed: {type(exc).__name__}", file=sys.stderr)
            return 1
        sys.stdout.write(json.dumps(ans, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
    if sys.argv[1:2] == ["--door"]:
        if len(sys.argv) != 3:
            sys.exit("--door requires one named control")
        sys.exit(run_door(sys.argv[2]))
    import judge_cheats

    sys.exit(judge_cheats.main(sys.argv[1:]))
