# Navigation

Say "서울역까지 안내해 줘" and the whole screen becomes a 3D map that follows you as Velody calls out each turn. If the phone's rear camera can see the road, the map drops to eye level and shows the cars, people, traffic lights, and lane markings the camera sees around you in 3D (#349).

## Reality View

On 2026-12-27, you asked for an experience like Reality View in Tesla FSD 15. Tesla uses multiple cameras on the car and a generative video model to recreate the surroundings in realistic detail. The phone has only one camera facing the road and can't run a generative model in real time, so we took a different approach. We place 3D models of the objects the camera detects at their real-world locations.

| On screen | What you see |
|---|---|
| You or your car | A blue circle at the bottom center of the screen |
| Nearby cars, trucks, buses, bicycles, motorcycles, people, and dogs | Models appear at the distance and lateral position measured by the camera and move smoothly. Oncoming vehicles face you |
| Traffic lights | If the camera can tell which color is lit, only that color lights up |
| Lane markings | Drawn as white lines |
| Buildings, roads, and the route | These come from map data, not the camera |
| Camera feed | In the upper right corner (expand for a larger view) |

Tap "Map" to return to the overhead map. If the camera or recognition service is unavailable, only the map appears. Mount the phone so its rear camera faces the road.

## Design

We decided that "immersive" navigation meant having the visuals and voice guidance follow the route together throughout the trip, rather than just displaying a static map.

| When | On screen | Voice guidance |
|---|---|---|
| Start | An overhead view of the entire route, then a descent to your current location | Distance and estimated travel time |
| On the move | A tilted map with your heading at the top, 3D buildings, and a glowing route. The part you've traveled fades | None |
| Approaching a turn | A banner at the top shows an arrow, the distance, and the road name. A dot marks the turn | At 300 m and 60 m before the turn (80 m and 20 m on foot). Above 72 km/h, at 700 m and 150 m |
| Long straight stretch | No change | "2킬로미터 동안 직진하세요" |
| Travel mode | "Walk" / "Drive" buttons | "차로 이동하시는 것 같아 자동차 길로 바꿨어요" |
| Off route | The map redraws the route | "길을 벗어나서 새 길로 안내할게요" |
| Arrival | The view focuses on the destination and closes 8 seconds later | Arrival announcement |

Dragging the map pauses automatic tracking for 10 seconds. Music keeps playing, and cards and the question button appear over the map. Pressing Back doesn't end navigation.

## Driving and walking

If you say "걸어서" or "차로", Velody uses the mode you specify. Otherwise, it checks the following conditions in order.

| Signal | Mode |
|---|---|
| Phone connected to the car's Bluetooth system (car audio or hands-free) | Driving |
| Speed of at least 4 m/s within the past 30 seconds | Driving |
| Destination within 1.2 km as the crow flies | Walking |
| Otherwise | Driving |

The mode can also change during navigation. Velody switches to a driving route when the phone connects to a car or when four consecutive speed readings are at least 5 m/s. It switches to a walking route when the phone disconnects from the car and ten consecutive readings indicate a slow walk. If Velody has never detected a car connection, it switches to walking only if 30 consecutive readings show a walking pace of 1.8 m/s or less, no more than 3 km remain, and there were no earlier high-speed readings. A car stopped or inching along in traffic doesn't count as walking. Choosing a mode with an on-screen button stops automatic switching. If you tap again while Velody is finding a new route, it uses your last selection.

## Architecture

- `backend/navigation.py` (gateway): Finds destinations, plans routes, tracks location, gives turn directions, and detects when you go off route or arrive.
- `backend/stage/web/nav.js` (display): Renders the map with MapLibre GL JS. The stage doesn't render other graphics during navigation.
- `backend/stage/basemap.py`: The stage fetches map tiles on behalf of the display. The display doesn't access external URLs directly.
- App: Only during navigation, the app sends the location once a second and runs a foreground service of type `location`. It sends rear-camera frames (640×480, about 6 per second) to the stage's `/eyes` endpoint only while the app is in the foreground.
- `tools/eyes/server.py` (127.0.0.1:8132): Detects objects, estimates distances, reads traffic light colors, and identifies lane markings in a single frame. It doesn't store the images.
- `backend/stage/eyes.py`: Converts detections to coordinates in meters and tracks the same objects across frames.
- `backend/stage/web/reality.js`: Places 3D models on the map using three.js.

The [Cuestream contract](cuestream-contract.md) documents the messages.

## Technology choices

| Purpose | Choice | Reason |
|---|---|---|
| Map | MapLibre GL JS 6 + OpenFreeMap | Free, with no API key required. The vector tiles include building heights for 3D rendering. Tilting the existing raster map in `maps.py` blurs the tiles and rotates the labels |
| Routing | FOSSGIS's OSRM (`routing.openstreetmap.de`) | Supports both driving and walking and provides turn-by-turn instructions |
| Destination search | Nominatim, Photon, Overpass. If one service doesn't respond, Velody tries another | On 2026-12-27, the Kakao search endpoint used by `lookup.find_place` returned a 404 |

## Camera models (2026-12-27)

We used `backend/model_scout.py` to find and download the models. We tested them on 60 KITTI images with ground truth. Recall and precision are for cars and people in KITTI's "moderate" category at a score threshold of 0.55.

| Model | Recall | Precision | Time (RTX PRO 6000) |
|---|---|---|---|
| **D-FINE medium obj2coco** (Apache 2.0, selected) | 93% | 82% | About 60–90 ms with the GPU also handling other work |
| RT-DETRv2 r50 (Apache 2.0) | 93% | 83% | About 55–70 ms |
| RF-DETR medium (Apache 2.0) | 88% | 89% | About 100 ms |

D-FINE matches RT-DETRv2's accuracy with a smaller file (0.1 GB). Both work well.

Distance estimates (median error relative to KITTI ground truth):

| Method | Error |
|---|---|
| **Depth Anything V2 Metric Outdoor Small** (Apache 2.0, selected), full image | 12% |
| Same model, image cropped to 4:3 to match a phone camera | 7% |
| Calculated from the bottom of the object and the camera height | 13% |
| Same calculation with the camera tilted 2 degrees | 38% |

We use the depth model because we don't know the angle at which the phone is mounted. For lane detection, we run the ONNX version of YOLOP (MIT) on the CPU (about 120–170 ms, with less frequent updates than object detection). The service as a whole takes about 80–100 ms per frame and uses about 1.5 GB of GPU memory.

Installation: `tools/eyes/install.sh`, `systemctl --user enable --now velody-eyes`.

## Limitations

- No live traffic data, lane guidance, or speed enforcement information.
- Reality View only looks ahead. It doesn't show vehicles beside or behind you or draw anything more than 70 m away.
- Distance estimates can be off by several meters. Don't use them to make driving decisions.
- We haven't measured detection performance at night, in rain, or in backlit conditions.
- Keeping the camera and screen on increases battery drain and heat. We haven't measured either on an actual phone.
- OpenStreetMap may not list small businesses in Korea. "가까운 …" searches predefined categories such as gas stations, convenience stores, and cafés. Other queries search by name.
- Routing and maps rely on public servers. If those servers go down, navigation can't start.
