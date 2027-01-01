# Third-party notices

This project includes or depends on the following third-party software:

- AndroidX Compose, Activity, Core, Material 3 — Apache License 2.0.
- OkHttp 4.12.0 — Apache License 2.0.
- Kotlin Standard Library and kotlinx.coroutines — Apache License 2.0.

Bundled with the stage page (not in the APK):

- MapLibre GL JS 6.23.1 (`backend/stage/web/vendor/maplibre/`) — BSD-3-Clause License (`LICENSE.txt` beside it).
- meshoptimizer 1.3.0, the simplifier (`backend/stage/web/vendor/meshopt_simplifier.js`), Copyright (C) 2016-2026 Arseny Kapoulkine — MIT License.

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
- Pixal3D (Tencent ARC Lab), the TRELLIS.2 VAEs (Microsoft) and MoGe-2 (Microsoft), all as repackaged by Comfy-Org — MIT License;
  its image encoder DINOv3 (Meta) — DINOv3 License; BiRefNet — MIT License; ComfyUI — GPL-3.0, run as a program of its own.
  They make a thing in a picture into 3D (backend/stage/solids.py); none of them is part of this repository.
- FLiTo (Apple) — Apple Machine Learning Research Model license: research purposes only, no commercial exploitation or product
  development. Optional; `tools/flito/install.sh` fetches its code and weights on the machine that runs it, which then accepts
  that license. Nothing of it is part of this repository, and the quick model it makes is not to be used commercially.

Queue service (`backend/queue`):

- tokio 1.55.0 — MIT License.
- axum 0.8.9 — MIT License.
- rusqlite 0.44.0 — MIT License. Bundled SQLite 3.55.0 is public domain.
- serde 1.0.230 — MIT OR Apache-2.0.
- serde_json 1.0.157 — MIT OR Apache-2.0.
- tracing 0.1.45 — MIT License.
- tracing-subscriber 0.3.24 — MIT License.
- thiserror 2.0.24 — MIT OR Apache-2.0.
- hmac 0.13.0 — MIT OR Apache-2.0.
- sha2 0.11.3 — MIT OR Apache-2.0.
- hyper 1.13.1 — MIT License.
- hyper-util 0.1.22 — MIT License.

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

The reality view (`tools/reality`, run as a service of its own; no model is part of this repository): MoGe-2 ViT-S (Microsoft) at revision
`679230677b4d`, published under the MIT License (later uploads are CC BY-NC-SA 4.0 and are not used); its code and utils3d — MIT License; its
image encoder DINOv2 (Meta) — Apache License 2.0.

Online services queried at runtime: Open-Meteo (weather), OpenStreetMap Nominatim
(place names and destinations), OpenStreetMap tiles (maps, © OpenStreetMap contributors, ODbL), OpenFreeMap vector tiles
(the navigation map), FOSSGIS OSRM routing, Photon and Overpass (navigation destinations), LRCLIB (synced lyrics), YouTube (music search and audio).

These packages and services remain under their respective licenses and terms. No
endorsement by the copyright holders is implied.
