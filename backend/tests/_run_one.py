"""Run one test file, with the contract watch put on after the file loads.

    python3 -m tests._run_one test_music        (from backend/)

The test module is imported first: it sets its environment and imports the
product code; only then is contract_watch imported, which installs the
wrappers on the modules already in place. After unittest, unexcused refusals
fail the file, and excuses that matched nothing in this file are printed
as a hint.
"""
import importlib
import importlib.util
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def main(argv):
    if len(argv) != 2:
        print("usage: _run_one <test-file-stem>", file=sys.stderr)
        return 2
    stem = argv[1].removesuffix(".py")
    path = HERE / f"{stem}.py"
    if not path.is_file():
        print(f"no such test file: {path}", file=sys.stderr)
        return 2
    # discover put backend/ and tests/ on sys.path; do the same before loading,
    # so a file that imports a sibling or a product module loads as before.
    for _p in (str(HERE.parent), str(HERE)):
        if _p not in sys.path:
            sys.path.insert(0, _p)
    spec = importlib.util.spec_from_file_location(stem, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[stem] = module
    spec.loader.exec_module(module)
    # the watch, put on when this module is imported.
    sys.path.insert(0, str(HERE))
    import contract_watch

    if not contract_watch.INSTALLED:
        print("CONTRACT WATCH: contract_watch imported but not installed", file=sys.stderr)
        return 1
    contract_watch.TEST = stem
    # unittest, as before.
    suite = unittest.TestLoader().loadTestsFromModule(module)
    result = unittest.TextTestRunner(verbosity=1).run(suite)
    ok = result.wasSuccessful()
    for direction, name, path_, place in contract_watch.REFUSALS:
        if direction == "watch/error":
            print(f"CONTRACT {direction} {name} at {place}: the watch itself broke; the server went on", file=sys.stderr)
        else:
            print(f"CONTRACT {direction} {name} at {place}: refused at {path_} -- {contract_watch.see(direction)}, "
                  f"or fix the code at {place}; if a test made it up, complete it or add a line to "
                  "backend/tests/contract_excused.json (test, direction, type, path, reason)", file=sys.stderr)
        ok = False
    for i, entry in enumerate(contract_watch.EXCUSES):
        if entry.get("test") == stem and i not in contract_watch.USED_EXCUSES:
            print(f"contract excuse hint: {entry} matched nothing in {stem} -- "
                  "it may be stale or too wide", file=sys.stderr)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
