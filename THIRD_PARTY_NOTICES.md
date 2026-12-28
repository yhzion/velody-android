# Third-party notices

This project includes or depends on the following third-party software:

- AndroidX Compose, Activity, Core, Material 3 — Apache License 2.0.
- OkHttp 4.12.0 — Apache License 2.0.
- Kotlin Standard Library and kotlinx.coroutines — Apache License 2.0.
- Veloride / Joyride, Copyright (c) 2026 Thomas Dimson and contributors — MIT License. The screen observation and control
  design (`app/src/main/java/io/github/yhzion/velody/phone/`) is adapted from it. The full license text is in
  `app/src/main/assets/veloride-LICENSE.txt` and ships in the APK.
- sherpa-onnx 2.0.4 (k2-fsa) — Apache License 2.0; it contains ONNX Runtime — MIT License. It runs the wake word model on the phone.
- ko-kws-zipformer-tiny (kairess on Hugging Face, revision c2430dd97501) — Apache License 2.0. The wake word model in
  `app/src/main/assets/wake/`; its card names AI Hub, Zeroth-Korean and FLEURS as training data. The AI Hub data is a result of
  a project of the National Information Society Agency of Korea (한국지능정보사회진흥원), https://www.aihub.or.kr. The license texts are in
  `LICENSE.txt` beside the model and ship in the APK.

Bundled with the stage page (not in the APK):

- MapLibre GL JS 6.23.1 (`backend/stage/web/vendor/maplibre/`) — BSD-3-Clause License (`LICENSE.txt` beside it).

Server-side dependencies (not bundled in the APK):

- faster-whisper — MIT License.
- NumPy — BSD-3-Clause License.
- websockets — BSD-3-Clause License.
- fontTools — MIT License; Brotli — MIT License (read the outlines of the stage's typefaces).
- The stage's typefaces (tools/stage/fetch_fonts.py, from Google Fonts) — SIL Open Font License 1.1. The song screen draws
  letters from their outlines; no font file is changed or passed on under its name.
- yt-dlp — The Unlicense.
- MAEST (Music Technology Group, Universitat Pompeu Fabra) music model, CC BY-NC-SA 4.0. `backend/stage/palate_genres.npz` holds
  weights of our own that were trained on its output; they are for non-commercial use only, too.
- YOLOX-m (HumanArt), RTMW3D-x and RTMPose-m (hand5) of MMPose (OpenMMLab) — Apache License 2.0; ONNX Runtime — MIT License; OpenCV — Apache License 2.0.
  They read a dancer's joints from a video (backend/stage/dance_watch.py). What is read this way stays on the machine that read it:
  no video, picture or movement of a choreography is part of this repository.
- Haru (higurashi-ai) model and runtime — see the model card for its license.
- Pixal3D (Tencent ARC Lab), the TRELLIS.2 VAEs (Microsoft) and MoGe-2 (Microsoft), all as repackaged by Comfy-Org — MIT License;
  its image encoder DINOv3 (Meta) — DINOv3 License; BiRefNet — MIT License; ComfyUI — GPL-3.0, run as a program of its own.
  They make a thing in a picture into 3D (backend/stage/solids.py); none of them is part of this repository.

Motion data (in `backend/stage/web/dance/recorded.json`, converted by `tools/dance/cmu.py`):

- CMU Graphics Lab Motion Capture Database, http://mocap.cs.cmu.edu. Its FAQ says: "The motion capture data may be copied,
  modified, or redistributed without permission"; its home page adds that the data may be included in products but not resold
  directly, even in converted form (both read on 2026-12-23 in the Internet Archive's copies of 2022, because the site itself did
  not answer). The data used in this project was obtained from mocap.cs.cmu.edu. The database was created with funding from NSF
  EIA-0196217. Read from the BVH conversion by Bruce Hahne, who places no further restrictions on it.

All other moves of the dances (`backend/stage/web/dance/dances.json`) are not recordings: they were written for this project in counts,
from general knowledge of these dances.

The camera on the way (`tools/eyes`, run as a service of its own; no model is part of this repository): D-FINE medium obj2coco and Depth Anything
V2 Metric Outdoor Small — Apache License 2.0; YOLOP — MIT License; ONNX Runtime — MIT License. Measured on KITTI frames (CC BY-NC-SA 3.0), none
of which is part of this repository.

Online services queried at runtime: Open-Meteo (weather), OpenStreetMap Nominatim
(place names and destinations), OpenStreetMap tiles (maps, © OpenStreetMap contributors, ODbL), OpenFreeMap vector tiles
(the navigation map), FOSSGIS OSRM routing, Photon and Overpass (navigation destinations), LRCLIB (synced lyrics), YouTube (music search and audio).

These packages and services remain under their respective licenses and terms. No
endorsement by the copyright holders is implied.
