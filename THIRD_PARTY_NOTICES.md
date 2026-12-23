# Third-party notices

This project includes or depends on the following third-party software:

- AndroidX Compose, Activity, Core, Material 3 — Apache License 2.0.
- OkHttp 4.12.0 — Apache License 2.0.
- Kotlin Standard Library and kotlinx.coroutines — Apache License 2.0.

Server-side dependencies (not bundled in the APK):

- faster-whisper — MIT License.
- NumPy — BSD-3-Clause License.
- websockets — BSD-3-Clause License.
- yt-dlp — The Unlicense.
- MAEST (Music Technology Group, Universitat Pompeu Fabra) music model, CC BY-NC-SA 4.0. `backend/stage/palate_genres.npz` holds
  weights of our own that were trained on its output; they are for non-commercial use only, too.
- Haru (higurashi-ai) model and runtime — see the model card for its license.

Online services queried at runtime: Open-Meteo (weather), OpenStreetMap Nominatim
(place names), OpenStreetMap tiles (maps, © OpenStreetMap contributors, ODbL), LRCLIB (synced lyrics), YouTube (music search and audio).

These packages and services remain under their respective licenses and terms. No
endorsement by the copyright holders is implied.
