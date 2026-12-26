"""Build missing bundled surfaces or repaint those named: python3 tools/stage/tiles.py [name ...]."""
import argparse
import os
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'backend/stage'))


def main():
    with tempfile.TemporaryDirectory(prefix='velody-tiles-') as scratch:
        os.environ['CUE_DATA'] = scratch
        build()


def build():
    import surfaces

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('names', nargs='*')
    args = parser.parse_args()
    names = args.names or surfaces.PATTERNS
    surfaces.LIBRARY.mkdir(exist_ok=True)
    for name in names:
        if name not in surfaces.PATTERNS:
            parser.error(f'unknown pattern {name}')
        dest = surfaces.LIBRARY / f'{name}.webp'
        if dest.is_file() and not args.names:
            continue
        key = f'tile-{name}.webp'
        surfaces.generate(key, surfaces.PATTERNS[name])
        shutil.copyfile(surfaces.TILES / key, dest)
        print(f'{name} {dest.stat().st_size} bytes', flush=True)


if __name__ == '__main__':
    main()
