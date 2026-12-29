"""The old side: today's Python, asked the calls of a case. ``python3 -B pyworker.py BACKEND ADAPTER.py``

An adapter (``slices/<slice>.py``) has ``reset()``, ``call(name, args, kwargs)`` and ``said(exception)``. For ``--record`` a case may
ask for a trace (which functions and lines of the product ran) or carry a mutant (a changed source of one of its modules)."""

import dataclasses
import importlib.machinery
import importlib.util
import json
import math
import os
import sys
import threading
import time
from pathlib import Path


# Longer than the longest a client of ours waits (90 s, stage/models.py): a thread that is left earlier is cut off by the world,
# and the Python seems to give up before the Rust does. Below HANGS_S of side.py, and the outside itself waits GIVES_UP_S (100 s).
ENDS_S = 110.0


def plain(value):
    """As the door says it: a tuple is an array, a dataclass the object of its fields."""
    if dataclasses.is_dataclass(value):
        return {field.name: plain(getattr(value, field.name)) for field in dataclasses.fields(value)}
    if isinstance(value, dict):
        return {key: plain(one) for key, one in value.items()}
    if isinstance(value, (list, tuple)):
        return [plain(one) for one in value]
    if isinstance(value, float) and not math.isfinite(value):
        return {"$float": repr(value)}
    return value


class Trace:
    """Which functions of the product were entered and which of its lines ran, in every thread."""

    def __init__(self, backend):
        self.backend = os.path.realpath(backend) + os.sep
        self.functions, self.lines = set(), set()
        tools = sys.monitoring
        tools.use_tool_id(tools.COVERAGE_ID, "world")
        tools.register_callback(tools.COVERAGE_ID, tools.events.PY_START, self.entered)
        tools.register_callback(tools.COVERAGE_ID, tools.events.LINE, self.line)

    def module(self, code):
        """The product module a code object is of, or None."""
        path = code.co_filename
        return path[len(self.backend) : -3].replace(os.sep, ".") if path.startswith(self.backend) else None

    def entered(self, code, _):
        if (module := self.module(code)) is None:
            return sys.monitoring.DISABLE
        self.functions.add(f"{module}.{code.co_qualname}")

    def line(self, code, number):
        if (module := self.module(code)) is None:
            return sys.monitoring.DISABLE
        self.lines.add(f"{module}:{number}")

    def watch(self, on):
        events = sys.monitoring.events
        sys.monitoring.set_events(sys.monitoring.COVERAGE_ID, events.PY_START | events.LINE if on else 0)

    def taken(self):
        found = {"reaches": sorted(self.functions), "lines": sorted(self.lines)}
        self.functions, self.lines = set(), set()
        return found


def main():
    backend, adapter_file, archive = sys.argv[1:]
    sys.path.insert(0, backend)
    # Keep __file__, coverage and mutation targets relative to the backend, even for a removed file.
    originals = {str(Path(backend) / path.relative_to(archive)): path for path in Path(archive).rglob("*.py")}
    if originals:

        class Archived:
            @staticmethod
            def find_spec(fullname, path, target=None):
                leaf = fullname.rpartition(".")[2] + ".py"
                for folder in sys.path if path is None else path:
                    at = os.path.realpath(os.path.join(folder, leaf))
                    if at in originals:
                        return importlib.util.spec_from_file_location(fullname, at)
                return None

        sys.meta_path.insert(0, Archived())
    # The one module of the case in hand that is changed in one place, as its loader reads it: a ``reset()`` that reloads it loads the
    # change, and what the adapter puts on the module afterwards stays.
    mutants, loaded = {}, set()
    read = importlib.machinery.SourceFileLoader.get_code

    def get_code(loader, name):
        at = os.path.realpath(loader.path)
        if at in mutants:
            loaded.add(at)
            return mutants[at]
        if at in originals:
            return compile(originals[at].read_bytes(), at, "exec")
        return read(loader, name)

    importlib.machinery.SourceFileLoader.get_code = get_code  # type: ignore[method-assign]
    spec = importlib.util.spec_from_file_location("adapter", adapter_file)
    if spec is None or spec.loader is None:
        sys.exit(f"no adapter at {adapter_file}")
    adapter = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(adapter)
    answers = os.fdopen(os.dup(1), "w")  # the protocol; what the product prints goes to the log
    os.dup2(2, 1)
    trace = None  # made for the first case that asks, and then kept
    for line in sys.stdin:
        case = json.loads(line)
        mutants.clear()
        loaded.clear()
        if "mutant" in case:
            name, source = case["mutant"]
            at = os.path.realpath(os.path.join(backend, name))
            mutants[at] = compile(source, at, "exec")
        adapter.reset()
        for at, code in mutants.items():
            if at not in loaded:  # a module the adapter keeps loaded
                module = next(one for one in list(sys.modules.values()) if os.path.realpath(getattr(one, "__file__", None) or os.sep) == at)
                exec(code, module.__dict__)  # noqa: S102 - our own source, changed in one place
        tracing = None
        if case.get("trace"):
            tracing = trace = trace or Trace(backend)
            tracing.watch(True)
        results, took = [], []
        for call in case["calls"]:
            before = set(threading.enumerate())
            began = time.monotonic()
            try:
                results.append({"got": plain(adapter.call(call["call"], call.get("args", []), call.get("kwargs", {})))})
            except Exception as error:  # noqa: BLE001 - which one is what is compared
                print(f"{case['name']}: {type(error).__name__}: {error}", file=sys.stderr)
                results.append(adapter.said(error))
            took.append(round(time.monotonic() - began, 2))
            for thread in set(threading.enumerate()) - before:  # what goes on after the answer is part of what was done
                vars(thread)["_started"].wait()  # enumerate() lists a thread before it has begun, and join raises on one
                thread.join(ENDS_S)
        told = {"results": results, "took": took}
        if tracing:
            tracing.watch(False)
            told |= tracing.taken()
        answers.write(json.dumps(told, ensure_ascii=False) + "\n")
        answers.flush()


if __name__ == "__main__":
    main()
