# Recognition (velody-stt): the shim over the CTranslate2 of the voice environment, and the OpenBLAS of its NumPy, which
# reckons the mel bands. Sourced by build.sh.
# shellcheck shell=bash
voice="${VELODY_VOICE_VENV:-$HOME/yhzion/velody-voiceprint/.venv}"
site=("$voice"/lib/python*/site-packages)
engine=("${site[0]}"/ctranslate2.libs/libctranslate2-*.so.4.9.4)
blas=("${site[0]}"/numpy.libs/libscipy_openblas64_-*.so)
[[ -f "${engine[0]}" ]] || { echo "CTranslate2 4.9.4 is not in $voice (VELODY_VOICE_VENV)" >&2; exit 1; }
[[ -f "${blas[0]}" ]] || { echo "the OpenBLAS of NumPy is not in $voice" >&2; exit 1; }

# The headers of that version; the wheel brings none.
cache="${XDG_CACHE_HOME:-$HOME/.cache}/velody-ears"
headers="$cache/CTranslate2-4.9.4"
if [[ ! -f "$headers/include/ctranslate2/models/whisper.h" ]]; then
  mkdir -p "$cache"
  sum=c4f13f77e856aacadd0801e52e43fb7605dacd57ac69a135deb4ed1254fffcd3
  curl -sSfL -o "$cache/ct2.tar.gz" https://github.com/OpenNMT/CTranslate2/archive/refs/tags/v4.9.4.tar.gz
  echo "$sum  $cache/ct2.tar.gz" | sha256sum -c --quiet
  tar -xzf "$cache/ct2.tar.gz" -C "$cache" CTranslate2-4.9.4/include
fi

compile velody_ct2 -std=c++17 -I "$headers/include" "$shim/ct2.cpp" "${engine[0]}" "-Wl,-rpath,$(dirname "${engine[0]}")"
ln -sfn -- "${blas[0]}" "$out/libvelody_blas.so"
