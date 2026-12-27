#!/usr/bin/env bash
# Prepares this workstation for Velody's generated screen: folders, fonts and units. Safe to repeat; starts nothing.
# (The voice side, i.e. gateway, bridge and transcription, is installed by deploy/install-services.sh.)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
"$here/../native/build.sh"
units="$HOME/.config/systemd/user"

mkdir -p "$units" "$HOME"/.local/share/velody/{images,songs/stage,stage/{fonts,materials,recordings}}

for tool in ffmpeg yt-dlp omp uv acemusic; do
  PATH="$HOME/.local/bin:$PATH" command -v "$tool" >/dev/null || echo "missing: $tool"
done
/usr/bin/python3 -c 'import websockets, PIL, numpy' 2>/dev/null || echo "missing: python3-websockets, python3-pil or python3-numpy"
/usr/bin/python3 -c 'import fontTools, brotli' 2>/dev/null || echo "missing: python3-fonttools or python3-brotli"

/usr/bin/python3 "$here/fetch_fonts.py"

# Her ear for songs (beats, and the moment every syllable is sung) lives in an environment of its own.
stage="$here/../../backend/stage"
ear="$HOME/.local/share/velody/ear"
export PATH="$HOME/.local/bin:$PATH"
uv venv -q --allow-existing --python 3.12 "$ear/venv"
uv pip install -q --python "$ear/venv/bin/python" -r "$stage/align.py"
TORCH_HOME="$ear/weights" "$ear/venv/bin/python" "$stage/align.py" </dev/null

# What tells the genre and the mood of a song has a small one without the graphics card; its networks are fetched and shrunk once.
palate="$HOME/.local/share/velody/palate"
uv venv -q --allow-existing --python 3.12 "$palate/venv"
uv pip install -q --python "$palate/venv/bin/python" -r "$stage/palate.py"
uv run -q "$here/palate/weights.py"

# What redraws pictures as living vectors has one, too; the models are fetched here, because the unit runs offline.
drawing="$HOME/.local/share/velody/vectors/venv"
uv venv -q --allow-existing --python 3.12 "$drawing"
uv pip install -q --python "$drawing/bin/python" -r "$here/vectors/requirements.txt"
"$drawing/bin/python" -c 'from huggingface_hub import snapshot_download as get
for repo in ("unsloth/sam3.1", "depth-anything/Depth-Anything-V2-Small-hf"): get(repo, allow_patterns=["*.json", "*.txt", "*.safetensors"])'

# What reads the body of a dancer from a video has one, and two models of 110 and 370 MB.
dancer="$HOME/.local/share/velody/dance"
uv venv -q --allow-existing --python 3.12 "$dancer/venv"
uv pip install -q --python "$dancer/venv/bin/python" -r "$stage/dance_watch.py"
"$dancer/venv/bin/python" "$stage/dance_watch.py" --install

# The catalogue of public 3D models takes about three minutes to build, once.
[ -s "$HOME/.local/share/velody/stage/finder/models.db" ] || /usr/bin/python3 "$stage/finder.py" prepare

install -m 0644 "$here"/../systemd/velody-{stage,vectors,songs,images,tidy,dances}.service "$here"/../systemd/velody-{tidy,dances}.timer "$units/"
systemctl --user daemon-reload

cat <<'TEXT'
Ready. To start, now and at every boot:
  systemctl --user enable --now velody-images velody-vectors velody-songs velody-stage velody-tidy.timer velody-dances.timer
A picture of a thing into 3D: tools/solids/install.sh
Then: python3 tools/stage/health.py
TEXT
