"""His surroundings in 3D (#480): what the service of ``tools/reality`` makes of the depth of one picture, the road it finds under the
camera, and the surface the page builds of it (``stage/web/surface.js``)."""

import base64
import json
import math
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.append(str(ROOT / "tools" / "reality"))
import geometry


def road(height: float, pitch: float, rows: int = 120, columns: int = 160, focal: float = 100.0) -> np.ndarray:
    """Metres of every pixel of a camera ``height`` metres over a flat road, looking ``pitch`` degrees down; 0 for the sky."""
    u, v = np.meshgrid(np.arange(columns) + 0.5 - columns / 2, np.arange(rows) + 0.5 - rows / 2)
    down = geometry_down(pitch)
    into = (u / focal) * down[0] + (v / focal) * down[1] + down[2]
    with np.errstate(divide="ignore"):
        depth = np.where(into > 1e-6, height / into, 0.0)
    return np.where(depth < 60, depth, 0.0)


def geometry_down(pitch: float) -> list[float]:
    return [0.0, math.cos(math.radians(pitch)), math.sin(math.radians(pitch))]


class GroundTest(unittest.TestCase):
    def test_the_road_is_found_under_a_camera_that_looks_down(self):
        down, height = geometry.ground(road(1.3, 12.0), 100.0)
        self.assertAlmostEqual(height, 1.3, delta=0.05)
        for found, true in zip(down, geometry_down(12.0)):
            self.assertAlmostEqual(found, true, delta=0.02)

    def test_a_car_standing_before_him_is_not_taken_for_the_road(self):
        depth = road(1.4, 0.0)
        depth[55:100, 55:105] = 8.0  # its back, over much of the foot of the picture
        down, height = geometry.ground(depth, 100.0)
        self.assertAlmostEqual(height, 1.4, delta=0.05)
        self.assertAlmostEqual(down[1], 1.0, delta=0.02)

    def test_the_road_is_found_when_he_holds_the_phone_far_down(self):
        for pitch in (30.0, 45.0):
            down, height = geometry.ground(road(1.4, pitch), 100.0)
            self.assertAlmostEqual(height, 1.4, delta=0.05)
            for found, true in zip(down, geometry_down(pitch)):
                self.assertAlmostEqual(found, true, delta=0.02)

    def test_without_a_road_the_camera_is_taken_to_stand_level(self):
        self.assertEqual(geometry.ground(np.zeros((120, 160)), 100.0), ([0.0, 1.0, 0.0], 1.4))


class PackTest(unittest.TestCase):
    def test_the_depth_travels_in_centimetres_and_nothing_where_there_is_none(self):
        depth = np.array([[2.5, np.inf], [np.nan, 175.0]], np.float32)
        self.assertEqual(np.frombuffer(base64.b64decode(geometry.packed(depth)), "<u2").tolist(), [250, 0, 0, 0])

    def test_a_grid_keeps_the_shape_of_the_picture(self):
        self.assertEqual(geometry.grid(640, 480), (224, 168))
        self.assertEqual(geometry.grid(480, 640), (168, 224))


@unittest.skipUnless(shutil.which("node"), "needs node")
class SurfaceTest(unittest.TestCase):
    """The page's side: from the grid to the triangles of his surroundings."""

    def mesh(self, depth: np.ndarray, near: float = 2.5) -> dict:
        given = {"columns": depth.shape[1], "rows": depth.shape[0], "focal": depth.shape[1] / 1.6, "down": [0, 1, 0], "height": 1.4, "depth": geometry.packed(depth)}
        ask = (
            f"import {{ surfaceMesh }} from {json.dumps((ROOT / 'backend/stage/web/surface.js').as_uri())};"
            f"const m = surfaceMesh({json.dumps(given)}, {near});"
            "console.log(JSON.stringify({p: [...m.positions], uv: [...m.uvs], i: [...m.index], s: [...m.sides]}));"
        )
        run = subprocess.run(["node", "--no-warnings", "--input-type=module", "-e", ask], capture_output=True, text=True, timeout=30, check=True)
        out = json.loads(run.stdout)
        points = np.array(out["p"]).reshape(-1, 3)
        return {"points": points, "uv": np.array(out["uv"]).reshape(-1, 2), "triangles": points[np.array(out["i"], int).reshape(-1, 3)], "sides": points[np.array(out["s"], int).reshape(-1, 3)]}

    def test_the_road_lies_flat_at_his_wheels_and_what_is_seen_stands_over_it(self):
        depth = road(1.4, 0.0, 30, 40, 25.0)
        depth[5:19, 18:22] = 10.0  # a post ten metres ahead
        made = self.mesh(depth)
        heights = made["triangles"][..., 1]
        self.assertTrue((heights > -0.01).all())
        self.assertTrue((heights == 0).any())
        post = made["triangles"][(np.abs(made["triangles"][..., 2] + 10) < 0.01).all(1) & (heights.max(1) > 1)]
        self.assertTrue(len(post))
        self.assertTrue((np.abs(post[..., 0]) < 1.5).all())
        self.assertEqual(made["uv"].shape[0], 1200)

    def test_nothing_is_stretched_from_a_thing_to_what_is_far_behind_it(self):
        depth = np.full((30, 40), 40.0)
        depth[3:15, 15:25] = 8.0  # a sign over the road
        for triangle in self.mesh(depth)["triangles"]:
            self.assertLess(np.ptp(triangle[:, 2]), 1.0)

    def test_the_sky_and_his_own_bonnet_are_left_out(self):
        depth = np.zeros((30, 40))
        depth[20:] = 1.5  # the bonnet, close before the camera
        self.assertEqual(len(self.mesh(depth)["triangles"]), 0)

    def test_of_what_he_has_passed_only_the_roadside_is_kept(self):
        depth = np.full((30, 40), 10.0)  # a wall across the way, 16 m wide
        sides = self.mesh(depth)["sides"]
        self.assertTrue(len(sides))
        self.assertTrue((np.abs(sides[..., 0]) > 5).all())


@unittest.skipUnless(shutil.which("node"), "needs node")
class ViewTest(unittest.TestCase):
    """The page's reality view (``reality.js``) with a car seen ahead, given one picture as surroundings."""

    def given(self, depth: np.ndarray) -> dict:
        made = {"columns": depth.shape[1], "rows": depth.shape[0], "focal": depth.shape[1] / 1.6, "down": [0, 1, 0], "height": 1.4, "depth": geometry.packed(depth), "picture": ""}
        web = ROOT / "backend/stage/web"
        hook = f"export const resolve = (name, context, next) => name === 'three' ? {{url: {json.dumps((web / 'vendor/three.module.js').as_uri())}, shortCircuit: true}} : next(name, context);"
        ask = (
            "import { register } from 'node:module';"
            f"register('data:text/javascript,' + encodeURIComponent({json.dumps(hook)}));"
            "const pixels = { canvas: {}, drawImage() {}, getImageData: (x, y, w, h) => ({ data: new Uint8ClampedArray(4 * w * h) }) };"
            "globalThis.document = { createElement: () => ({ getContext: () => pixels }) };"
            "globalThis.Image = class { set src(v) { setTimeout(() => this.onload()); } };"
            f"const {{ Reality }} = await import({json.dumps((web / 'reality.js').as_uri())});"
            "const view = new Reality({ MercatorCoordinate: { fromLngLat: () => ({}) } }, {});"
            "view.self({ lon: 127, lat: 37.5, heading: 0 }, false);"
            "view.see({ objects: [{ id: 1, kind: 'car', x: 0, z: 15 }] });"
            f"view.surface({json.dumps(made)});"
            "const surrounded = view.surrounded();"
            "await new Promise((done) => setTimeout(done, 20));"
            "view.ease(performance.now());"
            "console.log(JSON.stringify({ surrounded, figures: view.figures.visible }));"
        )
        run = subprocess.run(["node", "--no-warnings", "--input-type=module", "-e", ask], capture_output=True, text=True, timeout=30, check=True)
        return json.loads(run.stdout)

    def test_surroundings_stand_in_place_of_the_figures(self):
        self.assertEqual(self.given(road(1.4, 0.0, 30, 40, 25.0)), {"surrounded": True, "figures": False})

    def test_a_picture_with_nothing_to_stand_around_him_leaves_the_figures(self):
        bonnet = np.zeros((30, 40))
        bonnet[20:] = 1.5  # close before the camera, under the sky
        for depth in (np.zeros((30, 40)), bonnet):
            self.assertEqual(self.given(depth), {"surrounded": False, "figures": True})


if __name__ == "__main__":
    unittest.main()
