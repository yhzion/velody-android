"""Figures by construction: what is drawn is right, and what cannot be is left out."""
import re
import unittest
from unittest import mock

from test_stage_sandbox import director  # noqa: F401 - puts the stage on the path

import figures
from figures import Figure, Label, Wrong


def board(*steps: tuple[str, ...]) -> Figure:
    f = Figure()
    for n, statements in enumerate(steps, 1):
        for statement in statements:
            f.add(statement, n)
    return f


RIGHT = ("A = point(0, 0)", "B = point(4, 0)", "C = point(0, 3)", "t = polygon(A, B, C)")


class ConstructionTest(unittest.TestCase):
    def worth(self, f: Figure, expression: str, value: float) -> None:
        self.assertAlmostEqual(f.value(expression), value, places=6)

    def test_squares_stand_on_their_sides_away_from_the_triangle(self) -> None:
        f = board(RIGHT, ("a = square(A, C, away=B)", "b = square(A, B, away=C)", "c = square(B, C, away=A)"))
        self.assertEqual(f.faults, [])
        self.assertTrue(f.value("area(a) + area(b) == area(c)"))
        self.worth(f, "area(c)", 25)
        for one in ("a", "b", "c"):
            self.assertLess(figures._shared(f.names[one].corners, f.names["t"].corners), 1e-9, "it does not cover the triangle")

    def test_points_lie_where_they_are_said_to(self) -> None:
        f = board(("O = point(1, 1)", "k = circle(O, 2)", "P = on(k, 30)", "Q = on(k, 170)", "R = on(k, 290)", "F = foot(P, Q, R)", "M = mid(Q, R)",
                   "X, Y = meet(k, line(P, F))", "Z = meet(segment(P, M), segment(Q, mid(P, R)))", "g = center(polygon(P, Q, R))"))
        self.assertEqual(f.faults, [])
        self.worth(f, "degrees(P, F, Q)", 90)
        self.worth(f, "degrees(Q, P, R) * 2", f.value("degrees(Q, O, R)"))
        self.worth(f, "distance(Z, g)", 0)
        self.assertTrue(f.value("is_on(X, k) and is_on(Y, k)"))

    def test_tiles_fly_to_places_of_their_own(self) -> None:
        f = board(RIGHT, ("a = square(A, C, away=B)", "b = square(A, B, away=C)", "c = square(B, C, away=A)", "x = tiles(a, 3)", "y = tiles(b, 4)"), ("fly(x, y, into=c)",))
        self.assertEqual(f.faults, [])
        self.assertTrue(f.value("fills(c, x, y)"))
        f.add("z = tiles(square(point(20, 0), point(21, 0)), 1)", 4)
        f.add("fly(z, into=c)", 4)
        self.assertIn("26 tiles do not fit into 25 places", f.faults[-1][1])

    def test_pieces_that_overlap_or_leave_a_gap_do_not_fill(self) -> None:
        f = board(("w = polygon(point(0, 0), point(2, 0), point(2, 2), point(0, 2))", "p = polygon(point(0, 0), point(1, 0), point(1, 2), point(0, 2))",
                   "q = copy(p, point(0, 0), point(1, 0))"))
        self.assertTrue(f.value("fills(w, p, q)"))
        with self.assertRaisesRegex(Wrong, "cover 2 of 4"):
            f.value("fills(w, p)")
        f.add("move(q, point(1, 0), point(0.5, 0))", 2)
        with self.assertRaisesRegex(Wrong, "overlap"):
            f.value("fills(w, p, q)")
        f.add("move(q, point(0.5, 0), point(1.5, 0))", 3)
        with self.assertRaisesRegex(Wrong, "sticks out"):
            f.value("fills(w, p, q)")

    def test_an_angle_stays_while_its_point_runs(self) -> None:
        f = board(("O = point(0, 0)", "k = circle(O, 2)", "A = on(k, 200)", "B = on(k, 340)", "P = on(k, 80)", "u = angle(A, P, B)", "dot(P)", "run(P, 20, 150)"))
        self.assertEqual(f.faults, [])
        self.assertIn("while a point runs along the circle, degrees of white corner u stays 70", f.told(1))

    def test_the_name_of_a_whole_does_not_stand_on_one_of_its_parts(self) -> None:
        whole = ("w = polygon(point(0, 0), point(7, 0), point(7, 7), point(0, 7))", "q = polygon(point(0, 2), point(5, 2), point(5, 7), point(0, 7), color='yellow', fill=True)")
        svg = figures.draw(board((*whole, "label(q, 'b²')", "label(w, 'sum')")), 730, 600)[0]
        size = 600 - 8
        at = {text: (float(x), float(y)) for x, y, text in re.findall(r'<text x="([\d.-]+)" y="([\d.-]+)"[^>]*>([^<]*)</text>', svg)}
        left, scale = (730 - size) / 2, size / 7
        on = {text: left < x < left + 5 * scale and 4 < y < 4 + 5 * scale for text, (x, y) in at.items()}
        self.assertEqual(on, {"b²": True, "sum": False})

    def test_a_point_that_runs_again_and_again_costs_no_more_each_time(self) -> None:
        f, carried = Figure(), []
        whole = Figure._carry_out
        with mock.patch.object(Figure, "_carry_out", lambda figure, *a: (carried.append(a), whole(figure, *a))):
            for step, statement in enumerate(("O = point(0, 0)", "k = circle(O, 2)", "P = on(k, 80)", "dot(P)", *["run(P, 20, 150)"] * 6), 1):
                f.add(statement, step)
        self.assertEqual(f.faults, [])
        self.assertEqual(len(f.parts[1].runs), 6)
        self.assertLess(len(carried), 6 * 3 * figures.RUN * 10 + 11)

    def test_what_cannot_be_done_is_left_out_and_named(self) -> None:
        for bad, why in (("right(A, B, C)", "36.9 degrees, no right angle"), ("D = meet(line(A, B), parallel(C, A, B))", "parallel"), ("segment(A, Z)", "Z is not known"),
                         ("circle(A, 0)", "needs a radius"), ("polygon(A, B, mid(A, B))", "no area"), ("draw it", "cannot be read"), ("x = 9 ** 999", "too large"),
                         ("a, b = point(0, 0)", "not 2"), ("__import__('os')", "there is no __import__"), ("A.real", "not part of the language"),
                         ("hide(polygon)", "not known"), ("segment(A, B, color='red')", "no color red"), ("x = 1 / 0", "do not fit")):
            with self.subTest(bad):
                f = board(RIGHT)
                before = len(f.parts)
                f.add(bad, 2)
                self.assertEqual(len(f.parts), before, "nothing half done")
                self.assertEqual(len(f.faults), 1)
                self.assertIn(why, f.faults[0][1])


class DrawingTest(unittest.TestCase):
    def boxes(self, svg: str) -> list[tuple[str, tuple[float, float, float, float]]]:
        out = []
        for x, y, size, text in re.findall(r'<text x="([\d.-]+)" y="([\d.-]+)" font-size="([\d.]+)"[^>]*>([^<]*)</text>', svg):
            w, h, mid = figures.width_of(text, float(size)), float(size) * 1.12, float(y) - float(size) * 0.35
            out.append((text, (float(x) - w / 2, mid - h / 2, float(x) + w / 2, mid + h / 2)))
        return out

    def test_labels_touch_no_line_and_no_other_label(self) -> None:
        f = board((*RIGHT, "right(B, A, C)", "segment(A, C, '3')", "segment(A, B, '4')", "segment(B, C, '빗변')", "label(A, 'A')", "label(B, 'B')", "label(C, 'C')",
                   "angle(A, B, C, '37°')", "angle(B, C, A, '53°')", "s = square(B, C, away=A, text='넓이 25')"))
        self.assertEqual(f.faults, [])
        for size in ((730, 600), (440, 380), (560, 620)):
            with self.subTest(size):
                svg, _, lost = figures.draw(f, *size)
                self.assertEqual(lost, [])
                boxes = self.boxes(svg)
                self.assertEqual(len(boxes), 9)
                strokes = [[complex(*map(float, p.split())) for p in d[1:].split("L")] for d in re.findall(r'<path d="(M[^"]*)" fill="none"', svg)]
                for i, (text, r) in enumerate(boxes):
                    self.assertTrue(r[0] >= 0 and r[1] >= 0 and r[2] <= size[0] and r[3] <= size[1], f"{text} is cut off")
                    self.assertFalse(any(figures._meets(r, other) for _, other in boxes[:i]), f"{text} lies on a word")
                    self.assertFalse(any(figures._crosses(a, b, r) for points in strokes for a, b in zip(points, points[1:])), f"{text} lies on a line")

    def test_what_is_drawn_has_the_proportions_of_the_construction(self) -> None:
        svg, _, _ = figures.draw(board(RIGHT), 730, 600)
        a, b, c = [complex(*map(float, p.split())) for p in re.search(r'd="M([^"]*)"', svg)[1].split("L")][:3]
        self.assertAlmostEqual(abs(b - a) / abs(c - a), 4 / 3, places=3)
        self.assertAlmostEqual(abs(c - b) / abs(c - a), 5 / 3, places=3)

    def test_the_drawn_tiles_end_exactly_in_their_places(self) -> None:
        """Whichever way round the corners of the shapes run: the picture itself is measured, not the construction."""
        for one, two in (("A, C", "A, B"), ("C, A", "B, A"), ("A, C", "B, A"), ("C, A", "A, B")):
            with self.subTest(f"{one}; {two}"):
                f = board(RIGHT, (f"a = square({one}, away=B)", f"b = square({two}, away=C)", "c = square(B, C, away=A)", "x = tiles(a, 3)", "y = tiles(b, 4)"), ("fly(x, y, into=c)",))
                self.assertEqual(f.faults, [])
                svg, acts, _ = figures.draw(f, 730, 600)
                points = lambda d: [complex(*map(float, p.split())) for p in d[1:].rstrip("Z").split("L")]  # noqa: E731
                tiles = []
                for _, name, ways in (act for act in acts[3] if act[0] == "fly"):
                    drawn = re.findall(r'class="area" d="([^"]*)"', re.search(rf'<g data-id="{name}".*?</g>', svg)[0])
                    for d, (x, y, degrees) in zip(drawn, ways, strict=True):
                        corners = points(d)[:4]
                        middle = sum(corners) / 4
                        tiles.append([middle + complex(x, y) + (p - middle) * figures.cmath.rect(1, figures.math.radians(degrees)) for p in corners])
                whole = points(re.search(r'data-part="c"><path class="area" d="([^"]*)"', svg)[1])[:4]
                self.assertEqual(len(tiles), 25)
                area = figures._area(whole)
                for i, tile in enumerate(tiles):
                    self.assertAlmostEqual(figures._shared(tile, whole) / figures._area(tile), 1, places=2, msg=f"tile {i} sticks out")
                    self.assertFalse([j for j in range(i) if figures._shared(tile, tiles[j]) > area * 1e-4], f"tile {i} lies on another")

    def test_a_name_goes_along_with_its_shape(self) -> None:
        f = board(("A = point(0, 0)", "B = point(2, 0)", "q = square(A, B, text='c²')"), ("move(q, A, point(5, 1))",))
        svg, acts, _ = figures.draw(f, 730, 600)
        (_, _, shape), (_, name, label) = [act for act in acts[2] if act[0] == "move"]
        self.assertIn("label", name)
        self.assertEqual(shape, label)
        self.assertGreater(label[0], 100)

    def test_a_label_changes_and_a_scene_ends(self) -> None:
        f = board((*RIGHT, "h = segment(B, C, '?')"), ("label(h, '5')",), ("scene()", "k = circle(A, 1)"))
        _, acts, _ = figures.draw(f, 730, 600)
        self.assertEqual([a[0] for a in acts[2]], ["out", "in"])
        self.assertEqual([a[0] for a in acts[3]], ["scene", "in"])
        self.assertEqual([p.shape.text for p in f.seen("h", 1) if isinstance(p.shape, Label)], ["?"])
        self.assertEqual(f.seen("h", 3), [])

    def test_boxes_bars_and_cells_have_room(self) -> None:
        f = board(("a = box('증발기')", "b = box('압축기')", "c = box('응축기')", "d = box('밸브')", "arrow(a, b, '기체')", "arrow(b, c)", "arrow(c, d)", "arrow(d, a)"),
                  ("scene()", "bar('1년', 105)", "bar('10년', 163)", "x = cells(1, 3, 5, 7, 9)", "mark(x, 3, '가운데')", "cross(x, 1, 2)"))
        self.assertEqual(f.faults, [])
        svg, _, lost = figures.draw(f, 730, 600)
        self.assertEqual(lost, [])
        for word in ("증발기", "기체", "10년", "163", "가운데"):
            self.assertIn(f">{word}</text>", svg)


if __name__ == "__main__":
    unittest.main()
