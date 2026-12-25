"""Made-up dancers on a made-up stage, filmed by made-up cameras: the places are known, so what comes back can be held against them."""
import math
import unittest
from types import SimpleNamespace

import numpy as np

from test_stage_sandbox import StageTest

import formation
import skeleton

N = 120
TALL_PX, WIDE_PX = 1080, 1920
P = skeleton.P
MARKS = [(-2, -1), (2, -1), (-2, 1), (2, 1), (0, 0), (0, 1.5)]


def dancer(marks, seed=1, jump=None):
    """(places of the pelvis, 133 points) in standing heights; marks are (frame, x, z), feet go in steps of eight frames."""
    steps = np.arange(N)
    at, x, z = np.array(marks, float).T
    root = np.stack([np.interp(steps, at, x), np.interp(steps, at, z)], 1)
    side = np.array([[-.055, 0], [.055, 0]])
    stand, feet = root[0] + side, np.zeros((N, 2, 3))
    for block in range(0, N, 8):
        j = block // 8 % 2
        goal, begun = root[min(N - 1, block + 12)] + side[j], stand[j].copy()
        for k in range(min(8, N - block)):
            s = (k + 1) / 8
            feet[block + k, j, [0, 2]] = begun + (goal - begun) * s * s * (3 - 2 * s)
            feet[block + k, j, 1] = .08 * math.sin(math.pi * s) if np.linalg.norm(goal - begun) > .02 else 0
            feet[block + k, 1 - j, [0, 2]] = stand[1 - j]
        stand[j] = goal
    up = np.zeros(N)
    if jump:
        s = np.clip((steps - jump[0]) / (jump[1] - jump[0]), 0, 1)
        up = .21 * 4 * s * (1 - s)
    feet[:, :, 1] += up[:, None]

    def above(dx, y, dz=0.0):
        return np.stack([root[:, 0] + dx, y + up, root[:, 1] + dz], 1)
    points = np.repeat(above(0, .93, .06)[:, None], 133, 1)
    second = steps / 30
    for j, (s, o, toes, hand) in enumerate((("L", -1, (20, 21, 22), 112), ("R", 1, (17, 18, 19), 91))):
        turn = 1.2 + .7 * np.sin(2 * np.pi * (1.1 + .13 * seed) * second + seed + j) + .4 * np.sin(2 * np.pi * 2.3 * second + 2 * seed)
        reach = [np.stack([o * np.sin(q), -np.cos(q), q * 0], 1) for q in (turn, 1.4 * turn)]
        points[:, P[f"ear{s}"]] = above(o * .045, .94)
        points[:, P[f"shoulder{s}"]] = above(o * .1, .814)
        points[:, P[f"elbow{s}"]] = above(o * .1, .814) + .17 * reach[0]
        points[:, P[f"wrist{s}"]] = wrist = points[:, P[f"elbow{s}"]] + .145 * reach[1]
        points[:, hand: hand + 21] = wrist[:, None] + reach[1][:, None] * np.linspace(0, .06, 21)[None, :, None]
        points[:, P[f"hip{s}"]] = hip = above(o * .055, .523)
        points[:, P[f"ankle{s}"]] = ankle = feet[:, j] + [0, .045, 0]
        points[:, P[f"knee{s}"]] = (hip + ankle) / 2 + [0, 0, .02]
        for toe, off in zip(toes, ([0, 0, .08], [o * .03, 0, .07], [0, 0, -.03])):
            points[:, toe] = feet[:, j] + off
    return root, points


def look(place, target, fov):
    """(lens in heights of the picture, rows right, down and forward, place)"""
    place = np.array(place, float)
    ahead = np.array(target, float) - place
    ahead /= np.linalg.norm(ahead)
    right = np.cross(ahead, [0, 1, 0])
    right /= np.linalg.norm(right)
    return .5 / math.tan(math.radians(fov / 2)), np.stack([right, np.cross(ahead, right), ahead]), place


def pixels(camera, at):
    f, R, C = camera
    q = (np.asarray(at, float) - C) @ R.T
    return q[..., :2] / q[..., 2:] * f * TALL_PX + [WIDE_PX / 2, TALL_PX / 2], q[..., 2]


def background(before, after):
    """What far things do between two pictures, by least squares, as (right, down, logarithm of the scale, turn)."""
    x, y = np.meshgrid(np.linspace(-.4, .4, 5), np.linspace(-.25, .25, 5))
    rays = np.stack([x.ravel() / before[0], y.ravel() / before[0], np.ones(25)], 1) @ before[1]
    q = rays @ after[1].T
    a, b = (x + 1j * y).ravel(), (q[:, 0] + 1j * q[:, 1]) / q[:, 2] * after[0]
    grow = (a.conj() * (b - b.mean())).sum() / (abs(a) ** 2).sum()
    return [b.mean().real * TALL_PX / WIDE_PX, b.mean().imag, math.log(abs(grow)), np.angle(grow)]


def film(cameras, people, shot=None, t=None, at=None):
    """An archive as group_watch.py writes them. people: (track, points, first frame, end); at: the frame of the stage in every picture."""
    t = np.arange(N) / 30 if t is None else t
    at = np.arange(len(t), dtype=float) if at is None else at
    shot = np.zeros(len(t), int) if shot is None else shot
    flow = np.zeros((len(t), 4))
    for i in range(1, len(t)):
        if shot[i] == shot[i - 1] and cameras[i] is not cameras[i - 1]:
            flow[i] = background(cameras[i - 1], cameras[i])
    rows = {k: [] for k in ("frame", "track", "xy", "z", "box")}
    for i, now in enumerate(at):
        low = int(now)
        high, part = min(low + 1, N - 1), now - low
        for track, points, first, end in people:
            if not first <= now < end:
                continue
            px, deep = pixels(cameras[i], points[low] * (1 - part) + points[high] * part)
            for k, v in (("frame", i), ("track", track), ("xy", px), ("z", (deep - deep[[11, 12]].mean()) * 1.65), ("box", np.r_[px.min(0), px.max(0)])):
                rows[k].append(v)
    out = {k: np.array(v) for k, v in rows.items()}
    return {**out, "t": t, "size": np.array([TALL_PX, WIDE_PX]), "shot": shot, "flow": flow, "camera_score": np.full(len(t), .9), "score": np.full(out["z"].shape, .9)}


def calibration(camera, marks=MARKS, unit=1.0):
    px, _ = pixels(camera, [[x, 0, z] for x, z in marks])
    return {"points": [[*p, x * unit, z * unit] for p, (x, z) in zip(px.tolist(), marks)]}


def source(name, kind, data, tracks, **more):
    return {"id": name, "edition": "first", "kind": kind, "offset": 0.0, "tracks": tracks, "data": data, **more}


def flipped(data):
    xy, box = data["xy"][:, skeleton.SWAP].copy(), data["box"].copy()
    xy[..., 0], box[:, [0, 2]] = WIDE_PX - xy[..., 0], WIDE_PX - box[:, [2, 0]]
    return {**data, "xy": xy, "box": box, "z": data["z"][:, skeleton.SWAP], "flow": data["flow"] * [-1, 1, 1, -1]}


FRONT = look((0, 2.2, 6.5), (0, .55, 0), 52)


def wide(people, tracks, camera=FRONT, name="hall", **more):
    return source(name, "wide", film([camera] * N, people), tracks, **{"calibration": calibration(camera), **more})


class FormationTest(StageTest):
    def near(self, actor, root, most, where=slice(None)):
        self.assertTrue(np.isfinite(actor["root"][where]).all())
        off = np.linalg.norm(actor["root"] - root, axis=1)[where]
        self.assertLess(off.max(), most, int(off.argmax()))

    def whys(self, out, scope):
        return {b["why"] for b in out["blockers"] if b["scope"] == scope}


class WideTest(FormationTest):
    def test_a_pair_becomes_a_group(self):
        cast = {"a": dancer([(0, -1, .2), (40, -1, .2), (72, -1.4, -.2)], 1), "b": dancer([(0, 1, 0)], 2), "c": dancer([(0, 0, -.6), (70, 0, -.6), (110, 0, .1)], 3)}
        out = formation.recover([wide([(1, cast["a"][1], 0, N), (2, cast["b"][1], 0, N), (3, cast["c"][1], 60, N)], {"1": "a", "2": "b", "3": "c"})], list("abc"), N)
        self.assertEqual((out["blockers"], out["conflicts"], out["gaps"]), ([], [], []))
        for m, first in (("a", 0), ("b", 0), ("c", 60)):
            actor = out["actors"][m]
            np.testing.assert_array_equal(actor["track"] > 0, np.arange(N) >= first)
            np.testing.assert_array_equal(actor["observed"], np.arange(N) >= first)
            self.near(actor, cast[m][0], .16, slice(first, None))
            self.assertTrue(actor["planted"][first:].any(1).mean() > .8)
            self.assertEqual(np.abs(actor["feet"][..., 1][actor["planted"]]).max(), 0)
        self.assertEqual({int(out["actors"][m]["track"].max()) for m in "abc"}, {1, 2, 3})
        rail = out["camera"]["rail"]
        np.testing.assert_allclose(rail, np.tile([0, math.degrees(math.atan2(1.65, 6.5)), 0, math.hypot(1.65, 6.5)], (N, 1)), atol=.05)
        parts = skeleton.pieces(out["actors"]["c"]["points"])
        self.assertEqual([len(p["t"]) for p in parts], [N - 60])
        self.assertTrue(np.isfinite(skeleton.body(parts[0])["turns"]).all())

    def test_a_jump_is_no_step_to_the_back(self):
        root, points = dancer([(0, .4, .3)], jump=(50, 66))
        actor = formation.recover([wide([(1, points, 0, N)], {1: "a"})], ["a"], N)["actors"]["a"]
        self.assertFalse(actor["planted"][53:63].any())
        self.assertTrue(actor["planted"][70:].all())
        self.assertGreater(actor["feet"][58, :, 1].min(), .1)
        self.near(actor, root, .1)

    def test_another_pace_and_a_later_beginning(self):
        root, points = dancer([(0, -1, .2), (40, -1, .2), (72, -.4, -.2)])
        t = np.arange(0, 1.5 + N / 30 + .1, 1 / 25)
        data = film([FRONT] * len(t), [(1, points, 0, N)], t=t, at=np.clip((t - 1.5) * 30, 0, N - 1))
        out = formation.recover([source("hall", "wide", data, {1: "a"}, offset=1.5, calibration=calibration(FRONT))], ["a"], N)
        self.assertTrue(out["actors"]["a"]["observed"].all())
        self.near(out["actors"]["a"], root, .16)

    def test_a_mirror(self):
        root, points = dancer([(0, -1, .2), (40, -1, .2), (72, -.4, -.2)])
        plain = wide([(1, points, 0, N)], {1: "a"})
        marks = {"points": [[WIDE_PX - x, y, *place] for x, y, *place in plain["calibration"]["points"]]}
        turned = {**plain, "data": flipped(plain["data"]), "calibration": marks}
        want, got = (formation.recover([s], ["a"], N)["actors"]["a"] for s in (plain, {**turned, "mirrored": True}))
        np.testing.assert_allclose(got["root"], want["root"], atol=1e-3)
        np.testing.assert_allclose(got["points"]["xy"], want["points"]["xy"], atol=.05)
        out = formation.recover([turned], ["a"], N)  # nobody has said so: the floor shows it
        self.assertEqual(out["sources"][0]["geometry"][0]["why"], "mirrored")
        self.assertFalse(out["actors"]["a"]["observed"].any())
        self.assertIsNone(out["camera"])

    def test_marks_that_cannot_be_right(self):
        _, points = dancer([(0, 0, 0)])
        for why, marks in (("few_points", calibration(FRONT, MARKS[:3])), ("flat_points", calibration(FRONT, [(x, 0) for x in range(-2, 3)])),
                           ("calibration_scale", calibration(FRONT, unit=1.65))):  # metres
            with self.subTest(why):
                out = formation.recover([wide([(1, points, 0, N)], {1: "a"}, calibration=marks)], ["a"], N)
                self.assertEqual(out["sources"][0]["geometry"][0]["why"], why)
                self.assertTrue(np.isnan(out["actors"]["a"]["root"]).all())
                self.assertIsNone(out["camera"])

    def test_the_points_of_the_one_in_front_for_both(self):
        cast = {"a": dancer([(0, 0, .4)], 1), "b": dancer([(0, .95, -.6)], 2)}
        one = wide([(1, cast["a"][1], 0, N), (2, cast["b"][1], 0, N)], {1: "a", 2: "b"})
        d = one["data"]
        for i in range(40, 50):
            d["xy"][(d["frame"] == i) & (d["track"] == 2)] = d["xy"][(d["frame"] == i) & (d["track"] == 1)]
        out = formation.recover([one], ["a", "b"], N)
        self.assertEqual(out["gaps"], [{"member": "b", "from": 40, "till": 50, "why": "hidden", "filled": True}])
        self.assertTrue(out["actors"]["a"]["observed"].all())
        b = out["actors"]["b"]
        np.testing.assert_array_equal(np.flatnonzero(~b["observed"]), np.arange(40, 50))
        np.testing.assert_array_equal(b["interpolated"], ~b["observed"])
        self.assertTrue(np.isinf(b["uncertainty"][40:50]).all() and (b["points"]["who"][40:50] == -1).all())
        self.near(b, cast["b"][0], .1)

    def test_somebody_nobody_has_named_is_no_proof_that_another_one_left(self):
        cast = [dancer([(0, x, 0)], i)[1] for i, x in enumerate((-1, 1), 1)]
        out = formation.recover([wide([(1, cast[0], 0, N), (2, cast[1], 0, 50), (3, cast[1], 50, N)], {1: "a", 2: "b"})], ["a", "b"], N)
        b = out["actors"]["b"]
        self.assertTrue((b["track"] == 2).all())
        self.assertFalse(b["observed"][50:].any())
        self.assertIn({"scope": "member", "id": "b", "from": 50, "till": N, "why": "unseen"}, out["blockers"])


class CrossingTest(FormationTest):
    def setUp(self):
        super().setUp()
        self.cast = {"a": dancer([(0, -1, .3), (20, -1, .3), (100, 1, .3)], 1), "b": dancer([(0, 1, -.6), (20, 1, -.6), (100, -1, -.6)], 2)}
        self.people = [(1, self.cast["a"][1], 0, N), (2, self.cast["b"][1], 0, N)]

    def swapped(self):
        one = wide(self.people, {1: "a", 2: "b"})
        late = one["data"]["frame"] >= 60
        one["data"]["track"][late] = 3 - one["data"]["track"][late]
        return one

    def test_a_pair_passes(self):
        out = formation.recover([wide(self.people, {1: "a", 2: "b"})], ["a", "b"], N)
        self.assertEqual(out["conflicts"], [])
        for m in "ab":
            self.near(out["actors"][m], self.cast[m][0], .2)
            self.assertTrue(out["actors"][m]["observed"][90:].all())

    def test_names_that_changed_hands_are_not_believed(self):
        out = formation.recover([self.swapped()], ["a", "b"], N)
        self.assertIn("crossing", {c["kind"] for c in out["conflicts"]})
        for m in "ab":
            self.assertFalse(out["actors"][m]["observed"][60:].any())
            self.assertTrue(out["actors"][m]["observed"][:40].all())
        self.assertIn("crossing", self.whys(out, "member"))

    def test_a_video_from_the_side_settles_it(self):
        side = wide(self.people, {1: "a", 2: "b"}, look((5.5, 2.2, 3.5), (0, .55, -.1), 52), "side")
        out = formation.recover([self.swapped(), side], ["a", "b"], N)
        for m in "ab":
            actor = out["actors"][m]
            off = np.linalg.norm(actor["root"] - self.cast[m][0], axis=1)
            self.assertLess(off[actor["observed"]].max(), .25)
            self.assertTrue(actor["observed"][105:].all())

    def test_a_video_from_the_side_that_ends_does_not_vouch_for_what_comes_after(self):
        people = [(track, points, 0, 72) for track, points, *_ in self.people]
        side = wide(people, {1: "a", 2: "b"}, look((5.5, 2.2, 3.5), (0, .55, -.1), 52), "side")
        out = formation.recover([self.swapped(), side], ["a", "b"], N)
        for m in "ab":
            actor = out["actors"][m]
            self.assertTrue(actor["observed"][:18].all())
            self.assertFalse(actor["observed"][72:].any())
            self.assertLess(np.linalg.norm(actor["root"] - self.cast[m][0], axis=1)[actor["observed"]].max(), .3)
        self.assertIn("crossing", self.whys(out, "member"))


class DoubtTest(StageTest):
    """What several videos say about one member; the names of some are in doubt from frame 20 on."""
    def says(self, x, doubtful=True, seen=(0, 60)):
        steps = np.arange(60)
        ok, doubt = (steps >= seen[0]) & (steps < seen[1]), (steps >= 20) & doubtful
        root = np.where(ok[:, None], np.stack([np.broadcast_to(x, 60), np.zeros(60)], 1), np.nan)
        return SimpleNamespace(ok=ok, doubt=doubt, suspect=doubt.copy(), piece=np.zeros(60, int), root=root, u=np.where(ok, .05, np.inf),
                               feet=np.full((60, 2, 3), np.nan), planted=np.zeros((60, 2), bool))

    def test_a_name_counts_again_only_where_another_video_says_the_same(self):
        for seen in ((0, 40), (0, 60)):
            with self.subTest(seen):
                one = self.says(np.where(np.arange(60) < 40, 0, 1.0))
                formation._merged([one, self.says(0, False, seen)], 60)
                np.testing.assert_array_equal(np.flatnonzero(one.doubt), np.arange(40, 60))

    def test_two_who_pass_each_other_are_no_agreement(self):
        one = self.says(np.where(np.arange(60) < 30, 0, 1.0))
        got = formation._merged([one, self.says(0, False, (0, 40))], 60)
        self.assertTrue(one.doubt[20:].all())
        np.testing.assert_array_equal(got.ok, np.arange(60) < 40)

    def test_two_in_doubt_do_not_clear_each_other(self):
        for order in (1, -1):
            with self.subTest(order):
                one, two, sure = self.says(.15), self.says(.3), self.says(0, False, (0, 40))
                for _ in range(2):  # places are merged once more after the cameras were fitted
                    got = formation._merged([one, two, sure][::order], 60)
                self.assertFalse(one.doubt[:40].any())
                self.assertTrue(one.doubt[40:].all())
                self.assertTrue(two.doubt[20:].all())
                self.assertFalse(got.ok[40:].any())


class BodyTest(FormationTest):
    def test_a_clear_picture_from_nobody_knows_where_does_not_hide_the_one_of_the_hall(self):
        root, points = dancer([(0, .4, .3)])
        close = look((.6, 1.6, 4.2), (.4, .5, .3), 26)
        for marks, index, camera in ((None, 0, FRONT), (calibration(close), 1, close)):
            with self.subTest(index):
                data = film([close] * N, [(1, points, 0, N)])
                data["score"][:] = .99
                out = formation.recover([wide([(1, points, 0, N)], {1: "a"}), source("solo", "individual", data, {1: "a"}, calibration=marks)], ["a"], N)
                actor = out["actors"]["a"]
                self.assertTrue(actor["observed"].all())
                self.assertEqual(set(actor["source"].tolist()), {index})
                np.testing.assert_allclose(actor["eye"], np.tile(camera[2], (N, 1)), atol=.05)
                self.near(actor, root, .1)


class SeveralTest(FormationTest):
    def setUp(self):
        super().setUp()
        self.members = list("abcd")
        self.spots = [(-1.5, -.3), (-.5, .5), (.5, -.5), (1.5, .3)]
        self.cast = {m: dancer([(0, *spot)], i) for i, (m, spot) in enumerate(zip(self.members, self.spots), 1)}
        self.hall = wide([(i, self.cast[m][1], 0, N) for i, m in enumerate(self.members, 1)], dict(enumerate(self.members, 1)))
        still = look((1.2, 1.9, 5.2), (.1, .5, 0), 38)
        self.cameras = [look((-1.2, 1.9, 5.2), (-.1 + .6 * i / 69, .5, 0), 40 - 6 * i / 69) for i in range(70)] + [still] * (N - 70)
        people = [(i + 10 * k, self.cast[m][1], *span) for k, span in enumerate(((0, 70), (70, N)), 1) for i, m in enumerate(self.members, 1)]
        self.live = source("live", "broadcast", film(self.cameras, people, shot=(np.arange(N) >= 70).astype(int)), {track: self.members[track % 10 - 1] for track, *_ in people})

    def on_the_rail(self, camera, where):
        for i in where:
            f, R, C = self.cameras[i]
            yaw, up, roll = np.radians(camera["rail"][i, :3])
            towards = np.array([math.sin(yaw) * math.cos(up), math.sin(up), math.cos(yaw) * math.cos(up)])
            self.assertLess(math.degrees(math.acos(min(1, -towards @ R[2]))), 2.5, i)
            self.assertLess(abs(math.degrees(roll)), 2.5, i)
            # as large at the aim as the real camera shows it
            far = (np.array([0, .55, 0]) - C) @ R[2]
            self.assertLess(abs(camera["rail"][i, 3] * f / (far * .5 / math.tan(math.radians(26))) - 1), .1, i)

    def test_a_moving_camera_that_nobody_calibrated(self):
        out = formation.recover([self.hall, self.live], self.members, N)
        self.assertEqual((out["blockers"], out["conflicts"]), ([], []))
        self.assertEqual({g["how"] for g in out["sources"][1]["geometry"]}, {"fitted"})
        camera = out["camera"]
        self.assertEqual(camera["source"], "live")
        self.assertTrue(camera["observed"].all())
        self.assertEqual((np.flatnonzero(np.diff(camera["shot"])) + 1).tolist(), [70])
        self.on_the_rail(camera, (0, 35, 69, 70, N - 1))
        self.assertGreater(camera["fov"][0] - camera["fov"][69], 3)
        for m in self.members:
            self.near(out["actors"][m], self.cast[m][0], .1)

    def test_a_cut_that_was_not_marked(self):
        self.live["data"]["shot"][:] = 0
        out = formation.recover([self.hall, self.live], self.members, N)
        self.assertEqual([(c["kind"], c["from"]) for c in out["conflicts"]], [("unmarked_cut", 70)])
        self.assertEqual((np.flatnonzero(np.diff(out["camera"]["shot"])) + 1).tolist(), [70])
        self.on_the_rail(out["camera"], (0, 69, 70))

    def test_one_track_over_a_cut_is_nobody(self):
        track = self.live["data"]["track"]
        track[track > 20] -= 10
        self.live["tracks"] = {i + 10: m for i, m in enumerate(self.members, 1)}
        out = formation.recover([self.hall, self.live], self.members, N)
        self.assertEqual({c["kind"] for c in out["conflicts"]}, {"track_across_cut"})
        self.assertTrue(np.isnan(out["camera"]["rail"][70:]).all())
        self.assertFalse(out["camera"]["observed"][70:].any())
        self.assertIn("few_contacts", self.whys(out, "camera"))

    def test_a_camera_that_was_lost_is_not_a_cut(self):
        self.live["data"]["camera_score"][30:46] = .35
        out = formation.recover([self.hall, self.live], self.members, N)
        camera = out["camera"]
        self.assertTrue(np.isnan(camera["rail"][31:44]).all())
        self.assertFalse(camera["observed"][31:44].any())
        self.assertEqual((np.flatnonzero(np.diff(camera["shot"])) + 1).tolist(), [70])
        self.assertEqual(self.whys(out, "camera"), {"camera_motion"})
        self.on_the_rail(camera, (0, 60))

    def test_without_any_calibration_there_is_no_stage(self):
        del self.hall["calibration"]
        out = formation.recover([self.hall, self.live], self.members, N)
        self.assertIsNone(out["camera"])
        self.assertEqual(self.whys(out, "camera"), {"missing_calibration"})
        self.assertEqual(self.whys(out, "member"), {"no_geometry"})
        for actor in out["actors"].values():
            self.assertTrue(np.isnan(actor["root"]).all())
            self.assertFalse(actor["observed"].any() or actor["interpolated"].any() or actor["planted"].any())
            self.assertTrue((actor["points"]["who"] >= 0).all())  # how they moved is known all the same

    def test_a_video_laid_wrongly(self):
        self.live["offset"] = .2
        out = formation.recover([self.hall, self.live], self.members, N)
        hall, live = out["sources"]
        self.assertTrue(hall["used"])
        self.assertEqual((live["used"], live["why"], live["against"]), (False, "offset", "hall"))
        self.assertAlmostEqual(live["late_ms"], -200, delta=25)
        self.assertEqual(self.whys(out, "source"), {"offset"})
        self.assertEqual(out["camera"]["source"], "hall")

    def test_another_edition_or_a_broken_archive(self):
        broken = {**self.live, "id": "broken", "data": {k: v for k, v in self.live["data"].items() if k != "flow"}}
        out = formation.recover([{**self.live, "edition": "second"}, broken, self.hall], self.members, N)
        self.assertEqual([(s["used"], s["why"]) for s in out["sources"]], [(False, "edition"), (False, "data"), (True, None)])
        self.assertTrue(all(a["observed"].all() for a in out["actors"].values()))


class QuarrelTest(FormationTest):
    def test_two_videos_that_name_them_differently_and_a_third_one(self):
        cast = {"a": dancer([(0, -1, .2)], 1), "b": dancer([(0, 1, -.2)], 1)}  # they dance the same: only the places tell
        people = [(1, cast["a"][1], 0, N), (2, cast["b"][1], 0, N)]
        right, wrong, third = (wide(people, names, look((x, 2.4, 6.5), (0, .55, 0), 52), name) for name, x, names in (
            ("right", 0, {1: "a", 2: "b"}), ("wrong", -1, {1: "b", 2: "a"}), ("third", 1, {1: "a", 2: "b"})))
        out = formation.recover([right, wrong], ["a", "b"], N)
        self.assertEqual({(c["kind"], c["settled"]) for c in out["conflicts"]}, {("identity", False)})
        self.assertFalse(any(a["observed"].any() for a in out["actors"].values()))
        self.assertEqual(self.whys(out, "member"), {"conflict"})
        out = formation.recover([right, wrong, third], ["a", "b"], N)
        self.assertEqual({(c["kind"], c["source"], c["settled"]) for c in out["conflicts"]}, {("identity", "wrong", True)})
        for m in "ab":
            self.assertTrue(out["actors"][m]["observed"].all())
            self.near(out["actors"][m], cast[m][0], .1)


if __name__ == "__main__":
    unittest.main()
