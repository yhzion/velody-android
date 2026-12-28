#!/usr/bin/python3 -IS
"""Running judge's user-manager boundary. The two PATH entries are copies of this
program. The judge also uses it directly for fixtures, observations and teardown.
A prefix scopes reads, never authority to stop a unit.
"""

import fcntl
import json
import os
import re
import subprocess
import sys
import time
from contextlib import contextmanager
from os.path import dirname, join, realpath


class Manager:
    XDG = f"/run/user/{os.getuid()}"
    PYTHON = "/usr/bin/python3"
    PREFIX = re.compile(r"vqr-[0-9a-f]{12}")

    def __init__(self, directory):
        self.dir = directory
        room, self.prefix = os.path.split(directory)
        if not self.PREFIX.fullmatch(self.prefix) or not re.fullmatch(r"/tmp/vqr-run-[a-z0-9_]+", room) or realpath(directory) != directory:
            raise ValueError("not a running judge directory")
        self.attempt = re.compile(self.prefix + r"-(q-[0-9a-f]{32})-(a[1-9][0-9]*)\.service")
        self.xdg = join(self.XDG, os.path.basename(room), self.prefix)
        self.runtime = join(self.xdg, "velody-queue-test-" + self.prefix)
        self.home = join(directory, "home")
        self.fakehome = join(directory, "home-of-nobody")
        self.bin = join(directory, "bin")
        self.tools = join(directory, "unit-bin")
        self.workers = join(directory, "workers")
        self.config = join(directory, "test.json")
        self.faults = join(directory, "faults.json")
        self.sdlog = join(directory, "sd.log")
        self.sdresults = join(directory, "sd.results")
        self.registry = join(directory, "units")
        self.gate = join(directory, "manager.lock")
        self.closing = join(directory, "closing")
        # These are ours to clean up, but NOT the queue's to stop.
        self.raw = {
            f"{self.prefix}-q-{'2' * 32}-a3.service": join(directory, "elsewhere"),
            f"{self.prefix}-misc-1.service": directory,
        }

    def install(self, source, helper, test, settings):
        for path in (self.home, self.fakehome, self.workers, self.bin, self.tools, self.registry, self.xdg):
            os.mkdir(path, 0o700)
        # systemd parses and expands Exec* strings; no shell or specifier syntax.
        if not re.fullmatch(r"/[a-zA-Z0-9_./+@:-]+/velody-queue", helper) or realpath(helper) != helper:
            raise ValueError("expected an absolute queue helper beside the tested binary")
        if settings["memory_max"] != "200M":
            raise ValueError("unexpected test memory limit")
        with open(join(self.dir, "manager.json"), "x") as f:
            json.dump(dict(helper=helper, test=test, times=settings["times"]), f)
        wrapper = join(self.bin, "manager.py")
        with open(wrapper, "xb") as f:
            f.write(source)
        os.chmod(wrapper, 0o700)
        for name in ("systemd-run", "systemctl"):
            os.symlink(wrapper, join(self.bin, name))
        os.symlink(self.PYTHON, join(self.tools, "python3"))
        if self.names():
            raise ValueError(f"unit prefix already in use: {self.prefix}")
        open(self.gate, "x").close()

    @contextmanager
    def client(self):
        # Include detached and delayed calls. A fork shares this lock until its
        # LAST copy closes. No release-by-PID or lookup of a logged process.
        with open(self.gate, "rb") as gate:
            fcntl.flock(gate, fcntl.LOCK_SH)
            if os.path.exists(self.closing):
                raise RuntimeError("row is closing")
            yield gate.fileno()

    def _exec(self, program, args, fd=None):
        # Don't inherit a caller-selected bus, host, pager or executable search path.
        env = dict(LC_ALL="C.UTF-8", HOME=self.fakehome, PATH=self.tools, XDG_RUNTIME_DIR=self.XDG, DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.XDG}/bus")
        return subprocess.run([program, "--user", *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, pass_fds=() if fd is None else (fd,), timeout=30)

    def _ctl(self, *args, fd=None):
        return self._exec("/usr/bin/systemctl", args, fd)

    def listing(self):
        result = self._ctl("list-units", "--all", "--no-legend", "--output=json", self.prefix + "-*")
        if result.returncode:
            raise RuntimeError(f"list-units for {self.prefix} exited {result.returncode}: {result.stderr[-200:]}")
        rows = json.loads(result.stdout)
        if not isinstance(rows, list) or any(not isinstance(r, dict) or not isinstance(r.get("unit"), str) or not r["unit"].startswith(self.prefix + "-") for r in rows):
            raise ValueError(f"invalid listing for {self.prefix}: {result.stdout[:120]!r}")
        return rows

    def names(self):
        return [row["unit"] for row in self.listing()]

    def _unit(self, name, fixtures=False):
        unit = name if name.endswith(".service") else name + ".service"
        if not self.attempt.fullmatch(unit) and not (fixtures and unit in self.raw):
            raise ValueError(f"not an exact owned unit name: {name}")
        return unit

    def inspect_units(self, units, properties):
        if not units:
            raise ValueError("show without a unit")
        return self._ctl("show", "-p", properties, *(self._unit(u, fixtures=True) for u in units))

    def _folder(self, unit):
        match = self.attempt.fullmatch(unit)
        if not match:
            raise ValueError("not an attempt unit")
        return join(self.home, "work", *match.groups())

    def _registration(self, unit, fixtures=False):
        expected = self.raw[unit] if fixtures and unit in self.raw else self._folder(unit)
        try:
            with open(join(self.registry, unit)) as f:
                record = json.load(f)
        except FileNotFoundError:
            raise ValueError(f"unregistered unit: {unit}") from None
        if record["folder"] != expected or realpath(expected) != expected:
            raise ValueError(f"foreign working directory for {unit}")
        return record

    def _mutate(self, verb, options, unit, *, fixtures=False, worker=None, fd=None):
        # Check again immediately before sending, including after injected delays.
        # A unit collected since the service's observation gets no command.
        unit = self._unit(unit, fixtures)
        record = self._registration(unit, fixtures)
        shown = self._ctl("show", "--all", "-p", "Id,LoadState,Transient,Description,WorkingDirectory,InvocationID,MainPID", unit, fd=fd)
        props = dict(line.split("=", 1) for line in shown.stdout.splitlines() if "=" in line)
        if shown.returncode or props.get("LoadState") == "not-found":
            return None
        if (
            props.get("Id") != unit
            or props.get("LoadState") != "loaded"
            or props.get("Transient") != "yes"
            or props.get("Description") != record["description"]
            or props.get("WorkingDirectory") != record["folder"]
        ):
            raise ValueError(f"manager did not confirm ownership of {unit}")
        if worker is not None:
            invocation = props.get("InvocationID", "")
            if (
                not re.fullmatch("[0-9a-f]{32}", invocation)
                or invocation != worker["inv"]
                or invocation != worker["claim_at_start"]
                or worker["pid"] <= 1
                or props.get("MainPID") != str(worker["pid"])
            ):
                raise ValueError(f"worker of {unit} changed")
        return self._ctl(verb, *options, unit, fd=fd)

    def interrupt_worker(self, unit, worker, *, kill):
        result = self._mutate("kill", ["--signal=SIGKILL", "--kill-whom=main"], unit, worker=worker) if kill else self._mutate("stop", [], unit, worker=worker)
        if result is None or result.returncode:
            raise RuntimeError(f"could not {'kill' if kill else 'stop'} worker of {unit}")

    def drain(self):
        """Fence new launches, drain in-flight clients, then stop only verified registrations."""
        open(self.closing, "a").close()
        with open(self.gate, "rb") as gate:
            deadline = time.monotonic() + 50
            while True:
                try:
                    fcntl.flock(gate, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    if time.monotonic() >= deadline:
                        raise RuntimeError(f"manager clients still running for {self.prefix}") from None
                    time.sleep(0.05)
        errors = []
        live = set(self.names())
        for unit in os.listdir(self.registry):
            if unit not in live:
                continue
            try:
                # KillMode=control-group and the bounded TimeoutStopSec cover
                # workers ignoring TERM. A blocking stop drains ExecStopPost too.
                self._mutate("stop", [], unit, fixtures=True)
            except (ValueError, OSError, subprocess.TimeoutExpired) as exc:
                errors.append(str(exc))
        deadline = time.monotonic() + 3
        while left := self.names():
            if time.monotonic() >= deadline:
                errors.append(f"units left: {left[:3]}")
                break
            time.sleep(0.1)
        if errors:
            raise RuntimeError("; ".join(errors))

    def _ctl_args(self, args):
        if args[:2] == ["--no-block", "stop"]:
            args = ["stop", "--no-block", *args[2:]]
        verb, *tail = args
        if verb in ("stop", "kill"):
            # Exactly one target, last; never a pattern, a selector or an implied target.
            *options, name = tail
            valid = options in ([], ["--no-block"]) if verb == "stop" else options in (["-s", "KILL", "--kill-who=all"], ["-s", "KILL", "--kill-whom=all"], ["--signal=SIGKILL", "--kill-whom=all"])
            if not valid:
                raise ValueError(f"unapproved {verb} arguments")
            unit = self._unit(name)
            self._registration(unit)
            return verb, options, [unit]
        if args[:2] == ["--quiet", "is-active"]:
            verb, tail = "is-active", ["--quiet", *args[2:]]
        if verb == "is-active":
            # A single exact attempt. Answer from the already permitted show,
            # never forward an additional verb or accept a manager-wide query.
            names = [a for a in tail if a != "--quiet"]
            if len(names) != 1 or len(tail) > 2:
                raise ValueError("expected one exact is-active target")
            return verb, ["--quiet"] if "--quiet" in tail else [], [self._unit(names[0])]
        if verb not in ("show", "list-units"):
            raise ValueError("unapproved manager verb")
        options, targets = [], []
        properties = r"[A-Za-z][A-Za-z0-9]*(?:,[A-Za-z][A-Za-z0-9]*)*"
        it = iter(tail)
        for arg in it:
            if arg in ("--all", "--no-legend", "--no-pager") or verb == "list-units" and arg in ("--plain", "--output=json", "--type=service"):
                options.append(arg)
            elif verb == "show" and (arg in ("-p", "--property") or arg.startswith("--property=")):
                value = arg.partition("=")[2] if "=" in arg else next(it, "")
                if not re.fullmatch(properties, value):
                    raise ValueError("invalid property selection")
                options.extend(("-p", value))
            elif arg in (self.prefix + "-*", self.prefix + "-*.service"):
                targets.append(arg)
            else:
                targets.append(self._unit(arg))
        if not targets:
            if verb != "list-units":
                raise ValueError("show without a unit")
            targets.append(self.prefix + "-*")
        return verb, options, targets

    @staticmethod
    def _base(memory, runtime, timeout):
        return dict(
            UMask="0077",
            RuntimeMaxSec=str(runtime),
            TimeoutStopSec=str(timeout),
            KillMode="control-group",
            StandardOutput="null",
            StandardError="null",
            MemoryMax=memory,
            MemorySwapMax="0",
            LimitCORE="0",
        )

    def _worker(self, unit, folder, script, *, hand=False, timeout=None):
        if folder != self._folder(unit) or realpath(folder) != folder or not os.path.isdir(folder):
            raise ValueError("wrong working directory for the attempt")
        if dirname(script) != self.workers or not re.fullmatch(r"[a-z0-9_]{1,32}\.py", os.path.basename(script)) or realpath(script) != join(self.workers, "qworker.py") or not os.path.isfile(script):
            raise ValueError("not a judge worker")
        with open(join(self.dir, "manager.json")) as f:
            config = json.load(f)
        test = config["test"]
        if hand:
            props = self._base("200M", 60, timeout if timeout is not None else 1)
        elif test:
            props = self._base("200M", config["times"]["runtime_max"], config["times"]["timeout_stop"])
        else:
            props = self._base("12G", 1800, 10)
        helper = config["helper"]
        props.update(ExecStartPre=f"{helper} claim {folder}", ExecStopPost=f"{helper} exit-record {folder}")
        env = dict(TMPDIR=folder, PATH=self.bin, XDG_RUNTIME_DIR=self.xdg, VELODY_QUEUE_RUNTIME_DIR=self.runtime)
        if test:
            env.update(VELODY_QUEUE_TEST_CONFIG=self.config, VELODY_QUEUE_HOME=self.home, VELODY_QUEUE_UNIT_PREFIX=self.prefix)
        return props, env, [self.PYTHON, "-I", script, folder]

    def _run_args(self, args):
        # Parse the entire request before allowing any call. Reconstruct from
        # known values, not caller-supplied Exec*, environment or command text.
        options, properties, env = {}, {}, {}
        it = iter(args)
        for arg in it:
            if arg == "--":
                command = list(it)
                break
            if not arg.startswith("-"):
                command = [arg, *it]
                break
            key, sep, value = arg.partition("=")
            target = options
            if arg in ("--collect", "--quiet"):
                value = True
            elif key in ("--unit", "--working-directory"):
                if not sep:
                    value = next(it, "")
            elif arg in ("-p", "--property") or key in ("--property", "--setenv") and sep:
                target = env if key == "--setenv" else properties
                key, equals, value = (value if sep else next(it, "")).partition("=")
                if not equals:
                    raise ValueError("missing value")
            else:
                raise ValueError(f"unapproved transient option: {arg}")
            if key in target:
                raise ValueError(f"repeated option: {key}")
            target[key] = value
        else:
            raise ValueError("missing worker command")
        if set(options) != {"--collect", "--quiet", "--unit", "--working-directory"}:
            raise ValueError("missing transient options")
        unit, folder = self._unit(options["--unit"]), options["--working-directory"]
        python, script, argument = command
        props, expected, program = self._worker(unit, folder, script)
        # The production configuration names exactly 'python3'. Resolve it
        # here to the pinned absolute interpreter, never by searching PATH.
        if python == "python3" and "VELODY_QUEUE_TEST_CONFIG" not in expected:
            python = program[0]
        if python != program[0] or argument != folder:
            raise ValueError("unapproved worker command")
        job, attempt = self.attempt.fullmatch(unit).groups()
        tmp = join(self.runtime, job, attempt, "tmp")
        if env.get("TMPDIR") == tmp and realpath(tmp) == tmp:
            expected["TMPDIR"] = tmp
        gpu = env.get("CUDA_VISIBLE_DEVICES")
        if gpu == "":
            props["UnsetEnvironment"] = "VELODY_PODCAST_GPU"
        elif gpu in ("0", "1"):
            expected["VELODY_PODCAST_GPU"] = gpu
        else:
            raise ValueError("invalid GPU environment")
        expected["CUDA_VISIBLE_DEVICES"] = gpu
        if env != expected or properties != props:
            raise ValueError("unexpected unit environment, limits or helpers")
        return unit, folder, props, expected, program

    def _launch(self, fd, unit, folder, props, env, program):
        # Register BEFORE exec: the client may be lost after the manager has
        # accepted the unit. A random description binds that exact request.
        description = self.prefix + "-" + os.urandom(16).hex()
        with open(join(self.registry, unit), "x") as f:
            json.dump(dict(folder=folder, description=description), f)
        args = ["--collect", "--quiet", "--unit=" + unit, "--working-directory=" + folder, "--description=" + description, "-p", "PrivateNetwork=yes"]
        for key, value in props.items():
            args.extend(("-p", f"{key}={value}"))
        env.update(HOME=self.fakehome, PATH=self.tools)
        args.extend(f"--setenv={key}={value}" for key, value in env.items())
        return self._exec("/usr/bin/systemd-run", [*args, "--", *program], fd)

    def start_worker(self, name, folder, kind, timeout):
        with self.client() as fd:
            unit = self._unit(name)
            worker = self._worker(unit, folder, join(self.workers, kind + ".py"), hand=True, timeout=timeout)
            return self._launch(fd, unit, folder, *worker)

    def start_raw(self, name, folder):
        with self.client() as fd:
            unit = self._unit(name, fixtures=True)
            if self.raw.get(unit) != folder or realpath(folder) != folder or not os.path.isdir(folder):
                raise ValueError("unexpected stray fixture")
            return self._launch(fd, unit, folder, self._base("200M", 120, 1), dict(XDG_RUNTIME_DIR=self.xdg), ["/usr/bin/sleep", "120"])

    def _active(self, options, target, fd):
        shown = self._ctl("show", "-p", "LoadState,ActiveState", target, fd=fd)
        fields = dict(line.split("=", 1) for line in shown.stdout.splitlines() if "=" in line)
        state = fields.get("ActiveState")
        if not state or (shown.returncode and fields.get("LoadState") != "not-found"):
            return subprocess.CompletedProcess(shown.args, shown.returncode or 1, "", shown.stderr)
        rc = 4 if fields.get("LoadState") == "not-found" else 0 if state in ("active", "reloading", "refreshing") else 3
        return subprocess.CompletedProcess(shown.args, rc, "" if options else state + "\n", shown.stderr)

    @staticmethod
    def fence_id(folder):
        """Observe the link itself, not the older mtime of the revoked marker."""
        if realpath(folder) != folder:
            return None
        try:
            claim = os.lstat(join(folder, "claim"))
            revoked = os.lstat(join(dirname(folder), "revoked"))
        except FileNotFoundError:
            return None
        if claim.st_nlink >= 2 and os.path.samestat(claim, revoked):
            return [claim.st_dev, claim.st_ino]
        return None

    def _rule(self, name, args):
        # Only tokens derived from the validated operation, never substrings
        # of properties, environment, script paths or manager patterns.
        with open(self.faults + ".lock", "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            try:
                with open(self.faults) as f:
                    config = json.load(f)
            except FileNotFoundError:
                return {}
            rules = config.get("rules", [])
            if not rules:
                return {}
            try:
                with open(self.faults + ".used") as f:
                    used = json.load(f)
            except (FileNotFoundError, ValueError) as _:
                used = {}
            for i, rule in enumerate(rules):
                if rule.get("prog", name) != name or not all(a in args for a in rule.get("has", [])):
                    continue
                count = used.get(str(i), 0)
                if rule.get("count", "all") != "all" and count >= int(rule["count"]):
                    continue
                used[str(i)] = count + 1
                with open(self.faults + ".used", "w") as f:
                    json.dump(used, f)
                return dict(rule, _i=i, _batch=config.get("batch"))
        return {}

    def forward(self, name, args, fd):
        event = dict(t=time.time(), pid=os.getpid(), prog=name, args=args, rule=-1, call=os.urandom(12).hex())

        def log(why=""):
            with open(self.sdlog, "a") as stream:
                stream.write(json.dumps(dict(event, refused=bool(why), why=why)) + "\n")
            if why:
                sys.stderr.write("refused by the judge's wrapper: " + why + "\n")

        def complete(rc, reply, **details):
            # Separate stream: rates, counts and restore's readers still see
            # one sd.log entry per request. Only the forwarding child writes
            # a result, and only AFTER the real client returned (or nocall).
            if name == "systemd-run" or event["rule"] >= 0:
                record = dict(call=event["call"], op=op, targets=targets, rc=rc, reply=reply, done=time.time(), **details)
                with open(self.sdresults, "a") as stream:
                    stream.write(json.dumps(record) + "\n")
            return reply

        try:
            if args[:1] != ["--user"]:
                raise ValueError("missing --user")
            if name == "systemd-run":
                launch = self._run_args(args[1:])
                op, targets = "launch", [launch[0]]
                tokens = {op, os.path.basename(launch[-1][-2])}
                event["mark"] = os.path.isfile(join(launch[1], "launching"))
            elif name == "systemctl":
                verb, options, targets = self._ctl_args(args[1:])
                # Bulk show enumerates the prefix; it cannot also consume a
                # fault for a particular attempt's stop confirmation.
                op = "list-units" if any("*" in u for u in targets) else "show" if verb == "is-active" else verb
                tokens = {op}
            else:
                raise ValueError("unknown manager program")
            tokens.update(targets)
            tokens.update(u.removesuffix(".service") for u in targets)
            rule = self._rule(name, tokens)
            event.update(op=op, targets=targets, rule=rule.get("_i", -1), batch=rule.get("_batch"))
            if rule.get("hang"):
                log()
            if rule.get("hang") or (rule.get("detach") and os.fork() > 0):
                # Never answer the service. An orphan after a crash of the
                # service must still exit at teardown, without a PID lookup.
                while os.path.isdir(self.dir) and not os.path.exists(self.closing):
                    time.sleep(0.1)
                return 1
            if rule.get("detach"):
                with open(os.devnull, "wb") as sink:
                    os.dup2(sink.fileno(), 1)
                    os.dup2(sink.fileno(), 2)
                event.update(pid=os.getpid(), detached=True)
            if op == "show" and rule:
                event["fences"] = {u: self.fence_id(self._folder(u)) for u in targets}
            event["t"] = time.time()
            log()
            if rule.get("nocall"):
                return complete(None, int(rule.get("exit", 1)), nocall=True)
            if rule.get("before"):
                time.sleep(float(rule["before"]))
            details = dict(sent=time.time())
            if name == "systemd-run":
                details["fence"] = self.fence_id(launch[1])
                result = self._launch(fd, *launch)
            elif verb in ("stop", "kill"):
                result = self._mutate(verb, options, targets[0], fd=fd)
            elif verb == "is-active":
                result = self._active(options, targets[0], fd)
            else:
                result = self._ctl(verb, *options, *targets, fd=fd)
        except (ValueError, FileExistsError) as exc:
            log(str(exc))
            return 1
        details["returned"] = time.time()
        rc = None if result is None else result.returncode
        if rule.get("exit") is not None:
            return complete(rc, int(rule["exit"]), **details)
        if rule.get("silent"):
            return complete(rc, 0, silent=True, **details)
        if rule.get("after"):
            time.sleep(float(rule["after"]))
        if result is None:
            return complete(None, 1, **details)
        sys.stdout.write(result.stdout)
        sys.stderr.write(result.stderr)
        if rule:
            sys.stdout.flush()
            sys.stderr.flush()
        return complete(rc, rc, **details)


if __name__ == "__main__":
    manager = Manager(dirname(dirname(realpath(__file__))))
    with manager.client() as lease:
        sys.exit(manager.forward(os.path.basename(sys.argv[0]), sys.argv[1:], lease))
