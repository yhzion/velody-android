"""Figures by construction: a model names what is drawn, code works out where it is.

A picture is a list of statements such as ``sq = square(A, B, away=C)``. Every coordinate, length, area and angle is computed
here, so a picture that is shown is right, and what is said about it can be checked against it (``Figure.value``). A statement
that cannot be carried out is left out and named in ``Figure.faults``; it never becomes a wrong picture."""
from __future__ import annotations

import ast
import cmath
import contextlib
import copy
import itertools
import math
import operator
import re
from dataclasses import dataclass, field
from html import escape
from itertools import pairwise

Point = complex
COLORS = {"white": "var(--ink)", "blue": "#8ec5ff", "yellow": "#ffd479", "pink": "#ff9fb2", "green": "#9be3b0", "gray": "color-mix(in srgb,var(--ink) 55%,transparent)"}
FAINT = 0.2  # how strongly an area is filled
NEAR = 1e-6
GAP = 26  # px between two pictures
PARTS = 200  # more than this is no picture any more
SHORT = 1e-3  # an endless line takes no room of its own
RUN = 10  # places at which a running point is worked out on each stretch
FONT = "'Gowun Dodum','Noto Sans KR',sans-serif"


class Wrong(ValueError):
    """A statement that cannot be carried out; the text goes back to whoever wrote it."""


# ------------------------------------------------------------------ what there is

@dataclass(eq=False)
class Shape:
    pass


@dataclass(eq=False)
class Line(Shape):
    a: Point
    b: Point
    endless: bool = False


@dataclass(eq=False)
class Polygon(Shape):
    corners: list[Point]
    unfolds: bool = False  # out of its first side


@dataclass(eq=False)
class Circle(Shape):
    o: Point
    r: float


@dataclass(eq=False)
class Arc(Shape):
    """From one direction counterclockwise to another."""

    o: Point
    r: float
    start: float
    turn: float
    sector: bool = False


@dataclass(eq=False)
class Corner(Shape):
    """An angle at ``o``, marked by a small arc, or by a small square when it is a right one."""

    a: Point
    o: Point
    b: Point


@dataclass(eq=False)
class Dot(Shape):
    p: Point


@dataclass(eq=False)
class Tiles(Shape):
    """An area of four corners cut into equal pieces that can be counted, and can travel."""

    corners: list[list[Point]]  # of each piece
    across: int
    up: int


@dataclass(eq=False)
class Cells(Shape):
    texts: list[str]


@dataclass(eq=False)
class CellMark(Shape):
    cells: Cells
    first: int
    last: int
    out: bool  # they are ruled out, not pointed at


@dataclass(eq=False)
class Box(Shape):
    text: str


@dataclass(eq=False)
class Arrow(Shape):
    a: Point | Box
    b: Point | Box


@dataclass(eq=False)
class Bar(Shape):
    text: str
    value: float


@dataclass(eq=False)
class Part:
    """Something on the board: what it is, how it looks, and from which act to which it is there."""

    shape: Shape | Label
    scene: int
    first: tuple[int, int]  # (step, the how manieth act)
    name: str = ""
    color: str = "white"
    dashed: bool = False
    fill: bool = False
    last: tuple[int, int] = (10**6, 0)
    drawn: Shape | None = None  # as it was when it came; ``shape`` is where it is now
    moves: list[tuple[tuple[int, int], Shape]] = field(default_factory=list)  # when it went where
    runs: list[tuple[tuple[int, int], list[Shape]]] = field(default_factory=list)  # when it followed a running point, and how

    @property
    def id(self) -> str:
        return f"s{self.scene}-{self.first[0]}-{self.first[1]}-{type(self.shape).__name__.lower()}"


@dataclass(eq=False)
class Label:
    target: Shape | Point
    text: str


def _placed(shape: Shape, to) -> Shape:
    """The same shape where the rigid movement ``to`` takes it."""
    if isinstance(shape, Polygon):
        return Polygon([to(p) for p in shape.corners], shape.unfolds)
    if isinstance(shape, Tiles):
        return Tiles([[to(p) for p in piece] for piece in shape.corners], shape.across, shape.up)
    if isinstance(shape, Line):
        return Line(to(shape.a), to(shape.b), shape.endless)
    if isinstance(shape, Circle):
        return Circle(to(shape.o), shape.r)
    if isinstance(shape, Arc):
        return Arc(to(shape.o), shape.r, shape.start + cmath.phase(to(1 + 0j) - to(0j)), shape.turn, shape.sector)
    if isinstance(shape, Corner):
        return Corner(to(shape.a), to(shape.o), to(shape.b))
    raise Wrong("this cannot be moved")


def _direction(z: Point) -> Point:
    if abs(z) < NEAR:
        raise Wrong("two points that have to be apart are the same")
    return z / abs(z)


def _dot(a: Point, b: Point) -> float:
    return a.real * b.real + a.imag * b.imag


def _cross(a: Point, b: Point) -> float:
    return a.real * b.imag - a.imag * b.real


def _area(corners: list[Point]) -> float:
    return abs(sum(_cross(a, b) for a, b in pairwise([*corners, corners[0]]))) / 2


def _ears(corners: list[Point]) -> list[list[Point]]:
    """An outline as triangles."""
    left = corners if sum(_cross(a, b) for a, b in pairwise([*corners, corners[0]])) > 0 else corners[::-1]
    left, out = list(left), []
    while len(left) > 3:
        for i in range(len(left)):
            a, b, c = left[i - 1], left[i], left[(i + 1) % len(left)]
            if _cross(b - a, c - b) > NEAR and not any(_inside(p, [a, b, c]) for p in left if p not in (a, b, c)):
                out.append([a, b, c])
                break
        del left[i]
    return [*out, left]


def _shared(a: list[Point], b: list[Point]) -> float:
    """How much area two outlines have in common."""
    total = 0.0
    for one in _ears(a):
        for other in _ears(b):
            if _cross(other[1] - other[0], other[2] - other[0]) < 0:
                other = other[::-1]
            kept = one
            for p, q in pairwise([*other, other[0]]):
                sides = [_cross(q - p, c - p) for c in kept]
                cutting = []
                for (c, x), (d, y) in pairwise([*zip(kept, sides), *zip(kept[:1], sides[:1])]):
                    if x >= 0:
                        cutting.append(c)
                    if x * y < 0:
                        cutting.append(c + (d - c) * x / (x - y))
                kept = cutting
                if len(kept) < 3:
                    break
            else:
                total += _area(kept)
    return total


def _centroid(corners: list[Point]) -> Point:
    whole = sum(_cross(a, b) for a, b in pairwise([*corners, corners[0]]))
    if abs(whole) < NEAR:
        return sum(corners) / len(corners)
    return sum((a + b) * _cross(a, b) for a, b in pairwise([*corners, corners[0]])) / (3 * whole)


def _angle(a: Point, o: Point, b: Point) -> float:
    return abs(math.degrees(cmath.phase(_direction(b - o) / _direction(a - o))))


def _on(p: Point, x) -> float:
    """How far a point is from something."""
    if isinstance(x, Point):
        return abs(p - x)
    if isinstance(x, Line):
        d = _direction(x.b - x.a)
        t = _dot(p - x.a, d)
        return abs(p - (x.a + d * (t if x.endless else min(max(t, 0), abs(x.b - x.a)))))
    if isinstance(x, (Circle, Arc)):
        return abs(abs(p - x.o) - x.r)
    if isinstance(x, Polygon):
        return min(_on(p, Line(a, b)) for a, b in pairwise([*x.corners, x.corners[0]]))
    raise Wrong("this is no place a point can be on")


def _inside(p: Point, corners: list[Point]) -> bool:
    inside = False
    for a, b in pairwise([*corners, corners[0]]):
        if (a.imag > p.imag) != (b.imag > p.imag) and p.real < a.real + (p.imag - a.imag) * (b.real - a.real) / (b.imag - a.imag):
            inside = not inside
    return inside


# ------------------------------------------------------------------ the language

OPERATORS = {ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv, ast.FloorDiv: operator.floordiv, ast.Mod: operator.mod}
COMPARES = {ast.Eq: lambda a, b: alike(a, b), ast.NotEq: lambda a, b: not alike(a, b), ast.Lt: lambda a, b: a < b and not alike(a, b),
            ast.Gt: lambda a, b: a > b and not alike(a, b), ast.LtE: lambda a, b: a < b or alike(a, b), ast.GtE: lambda a, b: a > b or alike(a, b)}


TROUBLE = (Wrong, SyntaxError, ValueError, TypeError, ZeroDivisionError, OverflowError, RecursionError, AttributeError, IndexError)


def alike(a: float, b: float) -> bool:
    return math.isclose(a, b, rel_tol=1e-3, abs_tol=1e-6)  # 3.14 is pi


class Figure:
    """The board as it is built up, statement by statement. A new ``scene`` begins on an empty one."""

    def __init__(self):
        self.names: dict[str, object] = {"pi": math.pi}
        self.parts: list[Part] = []
        self.faults: list[tuple[int, str]] = []  # (step, what is wrong)
        self.scene = 0
        self.scenes: dict[int, tuple[int, int]] = {0: (0, 0)}  # when each of them began
        self.now = (0, 0)
        self.made: list[tuple[str, int]] = []
        self.riding: dict[str, tuple[Circle, float]] = {}  # points that were put on a circle
        self.moved: dict[str, float] = {}  # where they are instead

    # -- reading it

    def add(self, statement: str, step: int) -> None:
        """Carries out one statement, or notes why not."""
        kept = copy.deepcopy((self.names, self.parts, self.scene, self.scenes, self.riding))
        try:
            self._carry_out(statement, step)
        except TROUBLE as exc:
            self.names, self.parts, self.scene, self.scenes, self.riding = kept  # nothing half done
            why = str(exc) if isinstance(exc, Wrong) else "it cannot be read" if isinstance(exc, SyntaxError) else "its arguments do not fit"
            self.faults.append((step, f"{statement.strip()[:120]}: {why}"))
        else:
            self.made.append((statement, step))

    def _carry_out(self, statement: str, step: int) -> None:
        if step != self.now[0]:
            self.now = (step, 0)
        for node in ast.parse(statement.strip()).body:
            self._do(node)

    def _do(self, node: ast.stmt) -> None:
        if isinstance(node, ast.Expr):
            self._value(node.value)
            return
        if not isinstance(node, ast.Assign) or len(node.targets) != 1:
            raise Wrong("only name = something(...) or something(...)")
        value, target = self._value(node.value), node.targets[0]
        names = target.elts if isinstance(target, (ast.Tuple, ast.List)) else [target]
        if not all(isinstance(n, ast.Name) for n in names):
            raise Wrong("only a plain name can stand left of =")
        if len(names) > 1 and (not isinstance(value, (list, tuple)) or len(value) != len(names)):
            raise Wrong(f"it gives {len(value) if isinstance(value, (list, tuple)) else 1} things, not {len(names)}")
        call = node.value
        if len(names) == 1 and isinstance(call, ast.Call) and isinstance(call.func, ast.Name) and call.func.id == "on" and len(call.args) == 2:
            circle, name = self._value(call.args[0]), names[0].id
            self.riding[name] = circle, self._value(call.args[1])
            if name in self.moved:
                value = self.do_on(circle, self.moved[name])
        for name, one in zip(names, value if len(names) > 1 else [value]):
            self.names[name.id] = one
            if part := self.part_of(one):
                part.name = part.name or name.id

    def _value(self, node: ast.expr):
        if isinstance(node, ast.Constant) and isinstance(node.value, (int, float, str, bool)):
            return node.value
        if isinstance(node, ast.Name):
            if node.id not in self.names:
                raise Wrong(f"{node.id} is not known")
            return self.names[node.id]
        if isinstance(node, (ast.Tuple, ast.List)):
            return [self._value(n) for n in node.elts]
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
            value = _number(self._value(node.operand))
            return -value if isinstance(node.op, ast.USub) else value
        if isinstance(node, ast.BinOp):
            a, b = _number(self._value(node.left)), _number(self._value(node.right))
            if isinstance(node.op, ast.Pow):
                if abs(b) > 400 or abs(a) > 1e6:
                    raise Wrong("too large")
                return _number(a ** b)
            if type(node.op) in OPERATORS:
                return OPERATORS[type(node.op)](a, b)
        if isinstance(node, ast.BoolOp):
            values = [self._value(v) for v in node.values]
            return all(values) if isinstance(node.op, ast.And) else any(values)
        if isinstance(node, ast.Compare):
            sides = [_number(self._value(n)) for n in (node.left, *node.comparators)]
            if all(type(op) in COMPARES for op in node.ops):
                return all(COMPARES[type(op)](a, b) for op, (a, b) in zip(node.ops, pairwise(sides)))
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
            does = getattr(self, f"do_{node.func.id}", None)
            if does is None:
                raise Wrong(f"there is no {node.func.id}()")
            return does(*[self._value(a) for a in node.args], **{k.arg: self._value(k.value) for k in node.keywords if k.arg})
        raise Wrong("this is not part of the language")

    def value(self, expression: str):
        """What an expression about the board comes to: a number, or whether it is so. Raises ``Wrong``."""
        try:
            return self._value(ast.parse(expression.strip(), mode="eval").body)
        except Wrong:
            raise
        except TROUBLE as exc:
            raise Wrong("it cannot be worked out") from exc

    # -- what is there

    def part_of(self, shape) -> Part | None:
        """The latest thing on the board that is this shape, or the point that is marked there."""
        if isinstance(shape, Point):
            return next((p for p in reversed(self.parts) if isinstance(p.shape, Dot) and p.shape.p == shape), None)
        return next((p for p in reversed(self.parts) if p.shape is shape), None)

    def _here(self, shape) -> Part:
        part = self.part_of(shape)
        if part is None or part.scene != self.scene or part.last[0] < 10**6:
            raise Wrong("only what stands on the board now")
        return part

    def label_of(self, target, step: int | None = None) -> Part | None:
        """The words that name something, now or in a step."""
        return next((p for p in reversed(self.parts) if isinstance(p.shape, Label) and (p.shape.target is target or isinstance(target, Point) and p.shape.target == target)
                     and (p.last[0] == 10**6 if step is None else p.first[0] <= step < p.last[0])), None)

    def seen(self, name: str, step: int) -> list[Part]:
        """What of this name stands on the board at the end of a step: a thing with its words, or the words at a point."""
        thing = self.names.get(name)
        found = [p for t in (thing if isinstance(thing, list) else [thing]) if isinstance(t, (Shape, Point)) for p in (self.part_of(t), self.label_of(t, step)) if p]
        return [p for p in found if p.first[0] <= step < p.last[0]]

    def _when(self) -> tuple[int, int]:
        self.now = (self.now[0], self.now[1] + 1)
        return self.now

    def _put(self, shape: Shape | Label, color: str = "white", dashed: bool = False, fill: bool = False):
        if color not in COLORS:
            raise Wrong(f"no color {color}; there are {', '.join(COLORS)}")
        if len(self.parts) >= PARTS:
            raise Wrong("too many parts")
        self.parts.append(Part(shape, self.scene, self._when(), "", color, bool(dashed), bool(fill), drawn=copy.copy(shape)))
        return shape

    def _drawn(self, shape: Shape, text: str, look: dict):
        self._put(shape, **look)
        if text:
            self.do_label(shape, text)
        return shape

    def _line(self, args: tuple) -> Line:
        if len(args) == 1 and isinstance(args[0], Line):
            return args[0]
        if len(args) == 2 and all(isinstance(a, Point) for a in args):
            _direction(args[1] - args[0])
            return Line(*args)
        raise Wrong("a line is needed: two points, or a segment or line")

    def do_point(self, x, y):
        return complex(_number(x), _number(y))

    def do_mid(self, *between):
        line = self._line(between)
        return (line.a + line.b) / 2

    def do_between(self, a: Point, b: Point, ratio: float):
        return _point(a) + (_point(b) - a) * _number(ratio)

    def do_foot(self, p: Point, *line):
        line = self._line(line)
        d = _direction(line.b - line.a)
        return line.a + d * _dot(_point(p) - line.a, d)

    def do_on(self, circle: Circle, degrees: float):
        if not isinstance(circle, Circle):
            raise Wrong("on(circle, degrees) needs a circle")
        return circle.o + cmath.rect(circle.r, math.radians(_number(degrees)))

    def do_turn(self, p: Point, around: Point, degrees: float):
        return _point(around) + (_point(p) - around) * cmath.rect(1, math.radians(_number(degrees)))

    def do_shift(self, p: Point, dx: float, dy: float):
        return _point(p) + complex(_number(dx), _number(dy))

    def do_mirror(self, p: Point, *line):
        return 2 * self.do_foot(p, *line) - p

    def do_center(self, shape):
        if isinstance(shape, Polygon):
            return _centroid(shape.corners)
        if isinstance(shape, (Circle, Arc)):
            return shape.o
        raise Wrong("center() needs a polygon or a circle")

    def do_meet(self, a: Shape, b: Shape, near: Point | None = None):
        """Where two lines, or a line and a circle, or two circles meet."""
        if isinstance(a, Line) and isinstance(b, Line):
            d, e = a.b - a.a, b.b - b.a
            if abs(_cross(_direction(d), _direction(e))) < NEAR:
                raise Wrong("these lines are parallel, they do not meet")
            found = [a.a + d * _cross(b.a - a.a, e) / _cross(d, e)]
        elif isinstance(a, Circle) and isinstance(b, Line) or isinstance(a, Line) and isinstance(b, Circle):
            circle, line = (a, b) if isinstance(a, Circle) else (b, a)
            foot, d = self.do_foot(circle.o, line), _direction(line.b - line.a)
            half = circle.r ** 2 - abs(foot - circle.o) ** 2
            if half < -NEAR:
                raise Wrong("the line passes the circle by")
            found = [foot - d * math.sqrt(max(half, 0)), foot + d * math.sqrt(max(half, 0))]
        elif isinstance(a, Circle) and isinstance(b, Circle):
            apart = abs(b.o - a.o)
            if not abs(a.r - b.r) - NEAR <= apart <= a.r + b.r + NEAR or apart < NEAR:
                raise Wrong("these circles do not meet")
            along = (a.r ** 2 - b.r ** 2 + apart ** 2) / (2 * apart)
            d, up = _direction(b.o - a.o), math.sqrt(max(a.r ** 2 - along ** 2, 0))
            found = [a.o + d * complex(along, up), a.o + d * complex(along, -up)]
        else:
            raise Wrong("meet() needs lines or circles")
        if near is not None:
            return min(found, key=lambda p: abs(p - _point(near)))
        return found[0] if len(found) == 1 else found

    def do_corner(self, shape: Polygon, n: int):
        """Where the nth corner of a shape is now, from 1."""
        if not isinstance(shape, Polygon) or not 1 <= n <= len(shape.corners):
            raise Wrong("there is no such corner")
        return shape.corners[int(n) - 1]

    # -- what is drawn

    def do_dot(self, p: Point, text: str = "", **look):
        self._put(Dot(_point(p)), **look)
        if text:
            self.do_label(p, text)
        return p

    def do_segment(self, a: Point, b: Point, text: str = "", **look):
        return self._drawn(self._line((a, b)), text, look)

    def do_line(self, a: Point, b: Point, text: str = "", **look):
        line = self._line((a, b))
        return self._drawn(Line(line.a, line.b, True), text, look)

    def do_parallel(self, p: Point, *line, **look):
        """The line through a point along another one."""
        line = self._line(line)
        return self._put(Line(_point(p), p + _direction(line.b - line.a) * SHORT, True), **look)

    def do_perpendicular(self, p: Point, *line, **look):
        line = self._line(line)
        return self._put(Line(_point(p), p + _direction(line.b - line.a) * SHORT * 1j, True), **look)

    def do_polygon(self, *corners, text: str = "", **look):
        if len(corners) == 1 and isinstance(corners[0], list):
            corners = tuple(corners[0])
        if len(corners) < 3 or _area([_point(c) for c in corners]) < NEAR:
            raise Wrong("these corners make no area")
        return self._drawn(Polygon(list(corners)), text, look)

    do_triangle = do_polygon

    def do_square(self, a: Point, b: Point, away: Point | None = None, text: str = "", **look):
        """On the side from a to b, on the far side of ``away``."""
        return self.do_regular(a, b, 4, away, text, **look)

    def do_regular(self, a: Point, b: Point, n: int, away: Point | None = None, text: str = "", **look):
        n = int(_number(n))
        if not 3 <= n <= 24:
            raise Wrong("3 to 24 sides")
        side = self._line((a, b)).b - a
        way = 1 if away is None or _cross(side, _point(away) - a) < 0 else -1
        corners = [a, b]
        for k in range(1, n - 1):
            corners.append(corners[-1] + side * cmath.rect(1, way * k * math.tau / n))
        return self._drawn(Polygon(corners, True), text, {"fill": True, **look})

    def do_circle(self, o: Point, r, text: str = "", **look):
        """By its radius, or by a point it goes through."""
        r = abs(r - _point(o)) if isinstance(r, Point) else _number(r)
        if r < NEAR:
            raise Wrong("a circle needs a radius")
        return self._drawn(Circle(_point(o), r), text, look)

    def do_circumcircle(self, a: Point, b: Point, c: Point, **look):
        side, other = Line(_point(a), _point(b)), Line(b, _point(c))
        o = self.do_meet(*(Line(m, m + (l.b - l.a) * 1j, True) for l in (side, other) for m in [(l.a + l.b) / 2]))
        return self._put(Circle(o, abs(a - o)), **look)

    def do_arc(self, o: Point, a: Point, b: Point, text: str = "", sector: bool = False, **look):
        """Around o, counterclockwise from a to the direction of b."""
        start = cmath.phase(_direction(_point(a) - _point(o)))
        turn = (cmath.phase(_direction(_point(b) - o)) - start) % math.tau
        return self._drawn(Arc(o, abs(a - o), start, turn or math.tau, sector), text, look)

    def do_sector(self, o: Point, a: Point, b: Point, text: str = "", **look):
        return self.do_arc(o, a, b, text, True, **{"fill": True, **look})

    def do_half(self, circle: Circle, towards: Point, **look):
        """The half of a circle that faces a point, filled: the lit side of a ball."""
        if not isinstance(circle, Circle):
            raise Wrong("half(circle, towards=point) needs a circle")
        facing = cmath.phase(_direction(_point(towards) - circle.o))
        return self._put(Arc(circle.o, circle.r, facing - math.pi / 2, math.pi, True), **{"fill": True, **look})

    def do_angle(self, a: Point, o: Point, b: Point, text: str = "", **look):
        _angle(_point(a), _point(o), _point(b))
        return self._drawn(Corner(a, o, b), text, look)

    def do_right(self, a: Point, o: Point, b: Point, **look):
        if not alike(_angle(_point(a), _point(o), _point(b)), 90):
            raise Wrong(f"this angle is {_angle(a, o, b):.1f} degrees, no right angle")
        return self._put(Corner(a, o, b), **look)

    def do_tiles(self, shape: Polygon, across: int, up: int | None = None, **look):
        """Cuts a shape of four corners into equal pieces that can be counted: so many along its first side, so many along the next."""
        across, up = int(_number(across)), int(_number(across if up is None else up))
        if not isinstance(shape, Polygon) or len(shape.corners) != 4 or not (1 <= across <= 12 and 1 <= up <= 12):
            raise Wrong("tiles(shape, across, up) needs a shape of four corners and at most 12 by 12 pieces")
        a, b, c, d = shape.corners
        if abs(a + c - b - d) > NEAR * max(1, abs(c - a)):
            raise Wrong("only a square, rectangle or parallelogram can be cut into equal tiles")
        u, v = (b - a) / across, (d - a) / up
        pieces = [[a + u * (i + x) + v * (j + y) for x, y in ((0, 0), (1, 0), (1, 1), (0, 1))] for j in range(up) for i in range(across)]
        color = self._here(shape).color
        return self._put(Tiles(pieces, across, up), **{"color": color, "fill": True, **look})

    def do_cells(self, *texts, **look):
        """Values side by side."""
        if len(texts) == 1 and isinstance(texts[0], list):
            texts = tuple(texts[0])
        if not 1 <= len(texts) <= 16:
            raise Wrong("1 to 16 cells")
        return self._put(Cells([_plain(t) for t in texts]), **look)

    def _cells(self, cells: Cells, first: int, last: int | None, out: bool, text: str, look: dict):
        first = int(_number(first))
        last = first if last is None else int(_number(last))
        if not isinstance(cells, Cells) or not 1 <= first <= last <= len(cells.texts):
            raise Wrong("there are no such cells; the first one is 1")
        return self._drawn(CellMark(cells, first, last, out), text, look)

    def do_mark(self, cells: Cells, first: int, last: int | None = None, text: str = "", **look):
        if isinstance(last, str):
            last, text = None, last
        return self._cells(cells, first, last, False, text, {"color": "yellow", **look})

    def do_cross(self, cells: Cells, first: int, last: int | None = None, **look):
        return self._cells(cells, first, last, True, "", {"color": "gray", **look})

    def do_box(self, text: str, **look):
        return self._put(Box(_plain(text)), **look)

    def do_arrow(self, a, b, text: str = "", **look):
        """Between two points, or between two boxes."""
        if isinstance(a, Box) != isinstance(b, Box) or a is b:
            raise Wrong("an arrow goes from point to point or from box to box")
        if not isinstance(a, Box):
            self._line((a, b))
        return self._drawn(Arrow(a, b), text, look)

    def do_bar(self, text: str, value: float, shown: str = "", **look):
        """One of several bars side by side, as high as its value."""
        if _number(value) < 0:
            raise Wrong("a bar cannot be less than nothing")
        return self._drawn(Bar(_plain(text), value), shown or f"{round(value, 1):,.10g}", {"color": "blue", "fill": True, **look})

    def do_label(self, target, text: str, color: str = ""):
        """Names something; a second name takes the place of the first, as when ? becomes a number."""
        if isinstance(target, (Cells, Box, Tiles)) or not isinstance(target, (Shape, Point)):
            raise Wrong("label(thing, text) needs a point or a shape without words of its own")
        own = self.part_of(target) if isinstance(target, Point) else self._here(target)
        if before := self.label_of(target):
            before.last = self._when()
        self._put(Label(target, _plain(text)), color or (own.color if own else "white"))

    # -- what happens

    def do_scene(self):
        """An empty board, for a new thought."""
        if any(p.scene == self.scene for p in self.parts):
            when = self._when()
            for part in self.parts:
                part.last = min(part.last, when)
            self.scene += 1
            self.scenes[self.scene] = when

    def do_hide(self, *shapes):
        for shape in shapes:
            when = self._when()
            for part in (self._here(shape), self.label_of(shape)):
                if part:
                    part.last = when

    def _go(self, part: Part, there: Shape) -> None:
        part.shape.__dict__.update(there.__dict__)
        part.moves.append((self._when(), copy.copy(there)))

    @staticmethod
    def _rigid(start: Point, end: Point, degrees: float):
        turn = cmath.rect(1, math.radians(_number(degrees)))
        _point(start), _point(end)
        return lambda p: end + (p - start) * turn

    def do_move(self, shape: Shape, start: Point, end: Point, degrees: float = 0):
        """Slides something until the point ``start`` of it lies at ``end``, turning it on the way."""
        self._go(self._here(shape), _placed(shape, self._rigid(start, end, degrees)))
        return shape

    def do_copy(self, shape: Shape, start: Point, end: Point, degrees: float = 0, text: str = "", **look):
        """Another one of the same shape, which leaves it and goes where ``move`` would take it."""
        own = self._here(shape)
        twin = self._put(copy.copy(shape), **{"color": own.color, "fill": own.fill, "dashed": own.dashed, **look})
        self._go(self.part_of(twin), _placed(shape, self._rigid(start, end, degrees)))
        if text:
            self.do_label(twin, text)
        return twin

    def do_repeat(self, shape: Shape, around: Point, times: int):
        """The shape and its copies, evenly spread around a point."""
        times = int(_number(times))
        if not 2 <= times <= 12:
            raise Wrong("2 to 12 times")
        return [shape, *(self.do_copy(shape, around, around, 360 * k / times) for k in range(1, times))]

    def do_fly(self, *tiles, into: Polygon | None = None):
        """The tiles travel one after another into a square or rectangle, each to a place of its own."""
        if not tiles or not all(isinstance(t, Tiles) for t in tiles) or not isinstance(into, Polygon) or len(into.corners) != 4:
            raise Wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle")
        a, b, _, d = into.corners
        one = tiles[0].corners[0]
        wide, high = abs(one[1] - one[0]), abs(one[3] - one[0])
        across, up = abs(b - a) / wide, abs(d - a) / high
        if abs(_dot(_direction(b - a), _direction(d - a))) > NEAR or not (alike(across, round(across)) and alike(up, round(up))):
            raise Wrong(f"the tiles do not fit: {across:.4g} by {up:.4g} of them would lie in it")
        across, up = round(across), round(up)
        if any(not (alike(abs(p[1] - p[0]), wide) and alike(abs(p[3] - p[0]), high)) for t in tiles for p in t.corners):
            raise Wrong("the tiles are not all of the same size")
        u, v = (b - a) / across, (d - a) / up
        places = [[a + u * (i + x) + v * (j + y) for x, y in ((0, 0), (1, 0), (1, 1), (0, 1))] for j in range(up) for i in range(across)]
        taken = sum(1 for place in places for p in self.parts if isinstance(p.shape, Tiles) and p.scene == self.scene and p.last[0] == 10**6
                    for piece in p.shape.corners if abs(_centroid(piece) - _centroid(place)) < NEAR * 10)
        count = sum(len(t.corners) for t in tiles)
        if taken + count > len(places):
            raise Wrong(f"{taken + count} tiles do not fit into {len(places)} places")
        for t in tiles:
            part = self._here(t)
            one, there = t.corners[0], places[taken:taken + len(t.corners)]
            if _cross(one[1] - one[0], one[3] - one[0]) * _cross(u, v) < 0:  # a tile is turned, never turned over
                there = [[p[1], p[0], p[3], p[2]] for p in there]
            self._go(part, Tiles(there, t.across, t.up))
            taken += len(t.corners)

    def do_run(self, p: Point, first: float, last: float):
        """A point that was put on a circle runs along it, between two directions and back, and takes along what hangs on it."""
        if self.moved:  # another point is being followed; this one comes home again, so nothing is elsewhere for it
            return
        name = next((n for n in self.riding if self.names.get(n) == p), None)
        if name is None:
            raise Wrong("only a point made by name = on(circle, degrees) can run")
        home, frames = self.riding[name][1], []
        for start, end in ((home, _number(first)), (first, _number(last)), (last, home)):
            for i in range(RUN):
                frame = Figure()
                frame.moved = {name: start + (end - start) * i / RUN}
                for statement, step in self.made:
                    try:
                        frame._carry_out(statement, step)
                    except TROUBLE as exc:
                        raise Wrong(f"it cannot run there: {statement.strip()[:120]}: {exc}") from exc
                if len(frame.parts) != len(self.parts):
                    raise Wrong("it cannot run there: something is missing on the way")
                frames.append(frame)
        when = self._when()
        for i, part in enumerate(self.parts):
            if part.scene == self.scene and part.last[0] == 10**6 and isinstance(part.shape, PLANE):
                part.runs.append((when, [f.parts[i].shape for f in frames]))

    # -- what can be measured

    def do_length(self, *of):
        if len(of) == 1 and isinstance(of[0], Arc):
            return of[0].r * of[0].turn
        if len(of) == 2:
            return abs(_point(of[1]) - _point(of[0]))
        line = self._line(of)
        if line.endless:
            raise Wrong("an endless line has no length")
        return abs(line.b - line.a)

    do_distance = do_length

    def do_area(self, shape):
        if isinstance(shape, Polygon):
            return _area(shape.corners)
        if isinstance(shape, Circle):
            return math.pi * shape.r ** 2
        if isinstance(shape, Arc) and shape.sector:
            return shape.r ** 2 * shape.turn / 2
        if isinstance(shape, Tiles):
            return sum(map(_area, shape.corners))
        raise Wrong("this has no area")

    def do_around(self, shape):
        if isinstance(shape, Polygon):
            return sum(abs(b - a) for a, b in pairwise([*shape.corners, shape.corners[0]]))
        if isinstance(shape, Circle):
            return math.tau * shape.r
        raise Wrong("around() needs a polygon or a circle")

    def do_degrees(self, *of):
        if len(of) == 1 and isinstance(of[0], Corner):
            of = of[0].a, of[0].o, of[0].b
        if len(of) == 1 and isinstance(of[0], Arc):
            return math.degrees(of[0].turn)
        return _angle(*map(_point, of))

    def do_radius(self, circle):
        if isinstance(circle, (Circle, Arc)):
            return circle.r
        raise Wrong("radius() needs a circle")

    def do_is_parallel(self, a: Line, b: Line):
        return abs(_cross(_direction(self._line((a,)).b - a.a), _direction(self._line((b,)).b - b.a))) < 1e-4

    def do_is_on(self, p: Point, thing):
        return _on(_point(p), thing) < 1e-4 * max(1, abs(p))

    def do_cell(self, cells: Cells, n: int):
        return _number(float(cells.texts[int(_number(n)) - 1].replace(",", "")))

    def do_count(self, things):
        return len(things.corners if isinstance(things, Tiles) else things.texts)

    def do_height(self, bar: Bar):
        return bar.value

    def do_fills(self, whole: Polygon, *pieces):
        """Whether the pieces cover a shape exactly: none sticks out, no two overlap, nothing stays empty."""
        pieces = [q for p in pieces for q in (p if isinstance(p, list) else [p])]

        def outline(s) -> list[Point]:
            if isinstance(s, Polygon):
                return s.corners
            if isinstance(s, Corner):  # as wide a slice as the angle is
                first, turn = cmath.phase(s.a - s.o), cmath.phase((s.b - s.o) / (s.a - s.o))
                s = Arc(s.o, 1, first, turn, True)
            if isinstance(s, Circle):
                s = Arc(s.o, s.r, 0, math.tau * 0.99999, True)
            if isinstance(s, Arc) and s.sector:
                n = max(2, math.ceil(abs(s.turn) / math.radians(2)))
                return [s.o, *(s.o + cmath.rect(s.r, s.start + s.turn * i / n) for i in range(n + 1))]
            raise Wrong("fills(whole, piece, ...) needs polygons, tiles, sectors or angles")
        if not pieces:
            raise Wrong("fills(whole, piece, ...) needs pieces")
        flat = [c for p in pieces for c in (p.corners if isinstance(p, Tiles) else [outline(p)])]
        whole = Polygon(outline(whole))
        room = _area(whole.corners)
        for i, a in enumerate(flat):
            if _area(a) - _shared(a, whole.corners) > room * 1e-4:
                raise Wrong(f"piece {i + 1} sticks out of the whole")
            for j, b in enumerate(flat[:i]):
                if _shared(a, b) > room * 1e-4:
                    raise Wrong(f"pieces {j + 1} and {i + 1} overlap")
        covered = sum(map(_area, flat))
        if abs(covered - room) > room * 1e-3:
            raise Wrong(f"the pieces cover {covered:.4g} of {room:.4g}")
        return True

    def do_round(self, x: float, digits: int = 0):
        return round(_number(x), int(digits))

    def do_sqrt(self, x: float):
        return math.sqrt(_number(x))

    def do_log2(self, x: float):
        return math.log2(_number(x))

    def do_ceil(self, x: float):
        return math.ceil(_number(x) - 1e-9)

    # -- telling about it

    def measures(self, thing) -> dict[str, float]:
        """Every measure of something, by what it is called."""
        found = {}
        for what in ("length", "area", "around", "degrees", "radius", "height"):
            with contextlib.suppress(Wrong, TypeError, AttributeError):
                found[what] = getattr(self, f"do_{what}")(thing)
        if isinstance(thing, (Tiles, Cells)):
            found["count"] = self.do_count(thing)
        if isinstance(thing, CellMark):
            found["count"] = thing.last - thing.first + 1
            if thing.first == thing.last:
                found["place"] = thing.first
                with contextlib.suppress(Wrong, ValueError):
                    found["value"] = self.do_cell(thing.cells, thing.first)
        return found

    def numbers(self) -> set[float]:
        """All that the board and the given values come to."""
        out = {float(v) for n, v in self.names.items() if isinstance(v, (int, float)) and not isinstance(v, bool) and n != "pi"}
        for part in self.parts:
            out |= set(self.measures(part.shape).values())
            if isinstance(part.shape, Polygon):
                out |= {abs(b - a) for a, b in pairwise([*part.shape.corners, part.shape.corners[0]])}
            if isinstance(part.shape, Line) and not part.shape.endless:
                out.add(self.do_length(part.shape) ** 2)  # said on the way to a length
            if isinstance(part.shape, Tiles):
                out |= {float(part.shape.across), float(part.shape.up)}
            if isinstance(part.shape, Cells):
                out |= {float(t.replace(",", "")) for t in part.shape.texts if re.fullmatch(r"[\d,]*\d(?:\.\d+)?", t)}
        return out

    def told(self, step: int) -> list[str]:
        """What happens on the board in a step, in words, for a reader who cannot see it."""
        rows: list[tuple[tuple[int, int], str]] = [(at, "a new, empty board") for n, at in self.scenes.items() if n and at[0] == step]
        for p in self.parts:
            s = p.shape
            name = f"{p.color} {type(s).__name__.lower()} {p.name}".strip()
            if isinstance(s, Corner) and alike(self.do_degrees(s), 90):
                name = f"right angle {p.name}"
            if isinstance(s, Label):
                own = self.part_of(s.target)
                target = own.name if own and own.name else next((n for n, v in self.names.items() if isinstance(v, Point) and v == s.target), "") or type(s.target).__name__.lower()
                name = f'the words "{s.text}" at {target}'
            own = {Cells: lambda: " ".join(s.texts), Box: lambda: s.text, Bar: lambda: s.text, Tiles: lambda: f"{s.across} by {s.up}",
                   Arrow: lambda: f"{s.a.text} -> {s.b.text}" if isinstance(s.a, Box) else "",
                   CellMark: lambda: f"{'ruled out' if s.out else 'pointed at'}: {' '.join(s.cells.texts[s.first - 1:s.last])}"}.get(type(s), str)()
            measured = "" if isinstance(s, Label) else ", ".join(f"{k} {v:.4g}" for k, v in self.measures(s).items())
            if p.first[0] == step:
                rows.append((p.first, " ".join(filter(None, [name, own and f'"{own}"', measured and f"({measured})"]))))
            rows += [(at, f"{name} moves to another place") for at, _ in p.moves if at[0] == step]
            if p.last[0] == step and p.last not in self.scenes.values():
                rows.append((p.last, f"{name} goes away"))
            for at, frames in p.runs:
                if at[0] == step and p.name and _extent(frames[RUN]) != _extent(frames[0]):
                    for what in self.measures(s):
                        seen = [self.measures(f).get(what, math.nan) for f in frames]
                        rows.append((at, f"while a point runs along the circle, {what} of {name} " + (
                            f"stays {seen[0]:.4g}" if max(seen) - min(seen) < 1e-6 * max(1, abs(seen[0])) else f"goes from {min(seen):.4g} to {max(seen):.4g}")))
        return [row for _, row in sorted(rows, key=lambda r: r[0])]


def _number(x) -> float:
    if isinstance(x, bool) or not isinstance(x, (int, float)) or not math.isfinite(x) or abs(x) > 1e15:
        raise Wrong("a number is needed")
    return x


def _point(x) -> Point:
    if not isinstance(x, Point):
        raise Wrong("a point is needed")
    return x


def _plain(text) -> str:
    text = f"{text:,.10g}" if isinstance(text, float) else str(text)
    return " ".join(text.split())[:40]


# ------------------------------------------------------------------ on paper

Rect = tuple[float, float, float, float]  # left, top, right, bottom
When = tuple[int, int]


def width_of(text: str, size: float) -> float:
    """About as wide as it will be set, rather too wide."""
    return size * sum(1.0 if "\u1100" <= c <= "\uffdc" and c not in "²³" else 0.32 if c in " .,:;'!|il()" else 0.42 if c in "²³" else 0.66 for c in text)


def _crosses(a: Point, b: Point, r: Rect) -> bool:
    """Whether a stroke runs through a rectangle."""
    t0, t1, d = 0.0, 1.0, b - a
    for start, step, low, high in ((a.real, d.real, r[0], r[2]), (a.imag, d.imag, r[1], r[3])):
        if abs(step) < 1e-9:
            if not low <= start <= high:
                return False
            continue
        near, far = sorted(((low - start) / step, (high - start) / step))
        t0, t1 = max(t0, near), min(t1, far)
    return t0 <= t1


def _meets(a: Rect, b: Rect) -> bool:
    return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]


def _round(o: Point, r: float, start: float, turn: float) -> list[Point]:
    """An arc on paper (y down) as points close to each other, of which there are always as many."""
    return [o + r * complex(math.cos(start + turn * i / 60), -math.sin(start + turn * i / 60)) for i in range(61)]


def _path(points: list[Point], digits: int = 2) -> str:
    return "M" + "L".join(f"{p.real:.{digits}f} {p.imag:.{digits}f}" for p in points)


class Paper:
    """One picture in its room: strokes first, then every label where it touches none of them and no other label that is there at
    the same time."""

    def __init__(self, room: Rect, size: float):
        self.room, self.size = room, size
        self.strokes: list[tuple[Point, Point, When, When]] = []
        self.taken: list[tuple[Rect, When, When]] = []  # by words
        self.shapes: list[str] = []
        self.texts: list[str] = []
        self.acts: list[tuple[When, list]] = []
        self.lost: list[Part] = []  # labels there is no room for

    def stroke(self, points: list[Point], first: When, last: When) -> None:
        self.strokes += [(a, b, first, last) for a, b in pairwise(points)]

    def add(self, part: Part, inner: str, how: str = "") -> None:
        self.shapes.append(f'<g data-id="{part.id}" style="display:none"{how and f" data-in={chr(34)}{how}{chr(34)}"}{part.name and f" data-part={chr(34)}{part.name}{chr(34)}"}>{inner}</g>')
        self.comes(part)

    def comes(self, part: Part) -> None:
        self.acts.append((part.first, ["in", part.id]))
        if part.last[0] < 10**6:
            self.acts.append((part.last, ["out", part.id]))

    def free(self, r: Rect, first: When, last: When) -> bool:
        x0, y0, x1, y1 = self.room
        if r[0] < x0 or r[1] < y0 or r[2] > x1 or r[3] > y1:
            return False
        return (not any(first < end and start < last and _meets(r, t) for t, start, end in self.taken)
                and not any(first < end and start < last and _crosses(a, b, r) for a, b, start, end in self.strokes))

    def write(self, part: Part, spots, name: str = "") -> Point | None:
        """At the first of the ``spots`` (middles of the words) that is free."""
        text = part.shape.text
        w, h = width_of(text, self.size), self.size * 1.12
        for at in spots(w, h):
            r = (at.real - w / 2 - 4, at.imag - h / 2 - 2, at.real + w / 2 + 4, at.imag + h / 2 + 2)
            if self.free(r, part.first, part.last):
                self.taken.append((r, part.first, part.last))
                self.texts.append(f'<g data-id="{part.id}" style="display:none" data-in="write"{name and f" data-part={chr(34)}{name}{chr(34)}"}>{words(text, at, self.size, part.color)}</g>')
                self.comes(part)
                return at
        self.lost.append(part)
        return None


def words(text: str, at: Point, size: float, color: str) -> str:
    return (f'<text x="{at.real:.1f}" y="{at.imag + size * 0.35:.1f}" font-size="{size:.1f}" text-anchor="middle" '
            f'fill="{COLORS[color]}" stroke="#18232d" stroke-width="{size / 5:.1f}" stroke-linejoin="round" paint-order="stroke" font-weight="700">{escape(text)}</text>')


def _look(part: Part, thin: bool = False) -> str:
    dash = ' stroke-dasharray="9 8"' if part.dashed else ""
    return f'fill="none" stroke="{COLORS[part.color]}" stroke-width="{2.5 if part.dashed or thin else 4}" stroke-linecap="round" stroke-linejoin="round"{dash}'


def _filled(color: str, d: str, strength: float = FAINT) -> str:
    return f'<path class="area" d="{d}Z" fill="{COLORS[color]}" fill-opacity="{strength}"/>'


def _head(a: Point, b: Point, size: float) -> list[Point]:
    d = _direction(b - a) * size
    return [b - d * complex(0.87, 0.5), b, b - d * complex(0.87, -0.5)]


def _around(middle: Point, w: float, h: float, reach: tuple[float, ...], first: Point = -1j):
    """Middles of words around a point, the direction ``first`` before the others."""
    for r in reach:
        for k in (0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6):
            d = first * cmath.rect(1, k * math.pi / 6)
            yield middle + d * r + complex(d.real * w / 2, d.imag * h / 2)


def _beside(a: Point, b: Point, w: float, h: float):
    """Middles of words along a stroke, on either side."""
    d = _direction(b - a)
    for gap in (10, 16, 24, 34, 48):
        for t in (0.5, 0.4, 0.6, 0.28, 0.72):
            for n in (d * 1j, d * -1j):
                yield a + (b - a) * t + n * (abs(n.real) * w / 2 + abs(n.imag) * h / 2 + gap)


def _within(corners: list[Point], w: float, h: float):
    """Middles of words inside an outline, the middle of it first; then next to it."""
    c = _centroid(corners)
    xs, ys = [p.real for p in corners], [p.imag for p in corners]
    grid = [complex(min(xs) + (max(xs) - min(xs)) * i / 14, min(ys) + (max(ys) - min(ys)) * j / 14) for i in range(1, 14) for j in range(1, 14)]
    for p in sorted([c, *grid], key=lambda p: abs(p - c)):
        if all(_inside(p + complex(x, y), corners) for x in (-w / 2, 0, w / 2) for y in (-h / 2, h / 2)):
            yield p
    outside = [[p for p in _beside(a, b, w, h) if not _inside(p, corners)] for a, b in pairwise([*corners, corners[0]]) if abs(b - a) > 1]
    yield from (p for near in itertools.zip_longest(*outside) for p in near if p is not None)  # the closest on any side


def _own(spots, others: list[list[Point]]):
    """Those outside the areas of others first."""
    later = []
    for p in spots:
        if any(_inside(p, area) for area in others):
            later.append(p)
        else:
            yield p
    yield from later


def _bounds(points: list[Point]) -> Rect:
    return min(p.real for p in points), min(p.imag for p in points), max(p.real for p in points), max(p.imag for p in points)


PLANE = (Line, Polygon, Circle, Arc, Corner, Dot, Tiles)


def _extent(shape: Shape) -> list[Point]:
    if isinstance(shape, Line):
        return [shape.a, shape.b]
    if isinstance(shape, Polygon):
        return shape.corners
    if isinstance(shape, Tiles):
        return [p for piece in shape.corners for p in piece]
    if isinstance(shape, Circle):
        return [shape.o - complex(shape.r, shape.r), shape.o + complex(shape.r, shape.r)]
    if isinstance(shape, Arc):
        n = 24
        return [shape.o + cmath.rect(shape.r, shape.start + shape.turn * i / n) for i in range(n + 1)] + [shape.o] * shape.sector
    if isinstance(shape, Corner):
        return [shape.o]
    if isinstance(shape, Dot):
        return [shape.p]
    if isinstance(shape, Arrow) and not isinstance(shape.a, Box):
        return [shape.a, shape.b]
    return []


def _way(old: list[Point], new: list[Point], before: float) -> tuple[list[float], float]:
    """How a rigid outline gets from one place to another, as x, y and degrees around the middle of the old one."""
    turn = _direction(new[1] - new[0]) / _direction(old[1] - old[0])
    x0, y0, x1, y1 = _bounds(old)
    middle = complex((x0 + x1) / 2, (y0 + y1) / 2)
    there = new[0] + (middle - old[0]) * turn
    degrees = math.degrees(cmath.phase(turn))
    degrees += 360 * round((before - degrees) / 360)  # it turns on, not all the way back
    return [round((there - middle).real, 2), round((there - middle).imag, 2), round(degrees, 2)], degrees


def _plane(parts: list[Part], labels: list[Part], room: Rect, size: float, shrink: float) -> Paper:
    """Everything that has coordinates, as large as its room and its words let it be."""
    paper = Paper(room, size)
    x0, y0, x1, y1 = _bounds([p for part in parts for s in (part.drawn, *(m for _, m in part.moves)) for p in _extent(s)]
                             + [l.shape.target for l in labels if isinstance(l.shape.target, Point)])
    w, h = room[2] - room[0], room[3] - room[1]
    scale = min((w - 8) / max(x1 - x0, 1e-9), (h - 8) / max(y1 - y0, 1e-9)) * shrink
    middle, there = complex((x0 + x1) / 2, (y0 + y1) / 2), complex((room[0] + room[2]) / 2, (room[1] + room[3]) / 2)

    def at(p: Point) -> Point:
        return there + ((p - middle) * scale).conjugate()

    marks: dict[Point, int] = {}

    def outline(s: Shape, nth: int = 0, right: bool = False) -> list[Point]:
        if isinstance(s, Dot):
            return [at(s.p)]
        if isinstance(s, Corner):
            o, a, b = at(s.o), _direction(at(s.a) - at(s.o)), _direction(at(s.b) - at(s.o))
            r = min(max(0.2 * min(abs(at(s.a) - o), abs(at(s.b) - o)), 16), 34) + 9 * nth
            return [o + a * r * 0.75, o + (a + b) * r * 0.75, o + b * r * 0.75] if right else _round(o, r, cmath.phase(s.a - s.o), cmath.phase((s.b - s.o) / (s.a - s.o)))
        if isinstance(s, Line) and s.endless:  # as far as the paper goes
            a, d = at(s.a), _direction(at(s.b) - at(s.a))
            far = [(edge - v) / k for v, k, edges in ((a.real, d.real, (room[0], room[2])), (a.imag, d.imag, (room[1], room[3]))) if abs(k) > 1e-9 for edge in edges]
            inside = [t for t in far if room[0] - 1 <= (a + d * t).real <= room[2] + 1 and room[1] - 1 <= (a + d * t).imag <= room[3] + 1]
            return [a + d * min(inside), a + d * max(inside)]
        if isinstance(s, (Line, Arrow)):
            return [at(s.a), at(s.b)]
        if isinstance(s, Polygon):
            return [at(p) for p in (*s.corners, s.corners[0])]
        if isinstance(s, Circle):
            return _round(at(s.o), s.r * scale, 0, math.tau)
        points = _round(at(s.o), s.r * scale, s.start, s.turn)
        return [at(s.o), *points, at(s.o)] if s.sector else points

    places: dict[int, list[Point]] = {}  # where the outline of a thing is when it comes
    for part in parts:
        s, first, last = part.drawn, part.first, part.last
        stops = [*(when for when, _ in part.moves), last]
        if isinstance(s, Tiles):
            pieces = [[at(p) for p in piece] for piece in s.corners]
            inner = "".join(_filled(part.color, _path([c + (p - c) * 0.94 for p in piece for c in [_centroid(piece)]]), 0.45) for piece in pieces)
            before, seen = [0.0] * len(pieces), first
            for stage, until in zip([s, *(m for _, m in part.moves)], stops):
                now = [[at(p) for p in piece] for piece in stage.corners]
                for piece in now:
                    paper.stroke([*piece, piece[0]], seen, until)
                if stage is not s:
                    ways = []
                    for k, (a, b) in enumerate(zip(pieces, now)):
                        way, before[k] = _way(a, b, before[k])
                        ways.append(way)
                    paper.acts.append((seen, ["fly", part.id, ways]))
                seen = until
            paper.add(part, inner, "tiles")
            continue
        nth, right = 0, False
        if isinstance(s, Corner):
            nth = marks[s.o] = marks.get(s.o, -1) + 1
            right = alike(_angle(s.a, s.o, s.b), 90)
        points = places[id(part.shape)] = outline(s, nth, right)
        if isinstance(s, Dot):
            p = points[0]
            paper.taken.append(((p.real - 7, p.imag - 7, p.real + 7, p.imag + 7), first, last))
            inner, how = f'<circle cx="{p.real:.2f}" cy="{p.imag:.2f}" r="5.5" fill="{COLORS[part.color]}"/>', "pop"
        else:
            inner, how = f'<path d="{_path(points)}" {_look(part, isinstance(s, Corner))}/>', "draw"
            if part.fill:
                inner = _filled(part.color, _path(points)) + inner
            if isinstance(s, Arrow):
                head = _head(*points, 15)
                paper.stroke(head, first, last)
                inner += f'<path d="{_path(head)}" {_look(part)}/>'
            if isinstance(s, Polygon) and s.unfolds:  # its far corners rise out of its first side
                a, d = points[0], _direction(points[1] - points[0])
                how = f"unfold {_path([a + d * _dot(p - a, d) for p in points])}"
        before, seen = 0.0, first
        for stage, until in zip([s, *(m for _, m in part.moves)], stops):
            now = outline(stage, nth, right)
            if len(now) > 1:
                paper.stroke(now, seen, until)
            if stage is not s:
                way, before = _way(points, now, before)
                paper.acts.append((seen, ["move", part.id, way]))
            seen = until
        for when, frames in part.runs:
            seen_ = [_path(outline(f, nth, right), 1) for f in frames]
            if len(set(seen_)) > 1 and (not right or all(alike(_angle(f.a, f.o, f.b), 90) for f in frames)):
                paper.acts.append((when, ["run", part.id, seen_]))
                if isinstance(s, (Dot, Corner)):  # its name goes along
                    way = [at(f.p if isinstance(f, Dot) else f.o) - at(frames[0].p if isinstance(f, Dot) else frames[0].o) for f in frames]
                    for label in labels:
                        if label.first < when < label.last and (label.shape.target is part.shape or isinstance(s, Dot) and label.shape.target == s.p):
                            paper.acts.append((when, ["ride", label.id, [[round(v.real, 1), round(v.imag, 1)] for v in way]]))
        paper.add(part, inner, how)

    def spots(label: Part):
        t = label.shape.target
        if isinstance(t, Point):
            p = at(t)
            lines = [b - a for a, b, _, _ in paper.strokes if abs(a - p) < 1] + [a - b for a, b, _, _ in paper.strokes if abs(b - p) < 1]
            away = -sum(_direction(d) for d in lines if abs(d) > 1e-6) if lines else -1j
            return lambda w, h: _around(p, w, h, (10, 15, 22, 32), away / abs(away) if abs(away) > 0.05 else -1j)
        points = places[id(t)]
        if (own := next(p for p in parts if p.shape is t)).moves:  # where it is when it gets its name
            points = outline(next((m for when, m in reversed(own.moves) if when < label.first), own.drawn))
        if isinstance(t, Dot):
            return lambda w, h: _around(points[0], w, h, (10, 15, 22, 32))
        if isinstance(t, Corner):
            o = at(t.o)
            half = _direction(_direction(at(t.a) - o) + _direction(at(t.b) - o)) if _angle(t.a, t.o, t.b) < 179 else -1j
            r = abs(points[len(points) // 2] - o)
            return lambda w, h: (o + d * (r + 5 + reach + abs(d.real) * w / 2 + abs(d.imag) * h / 2) for reach in range(3, 93, 6)
                                 for side in (0, 0.25, -0.25, 0.5, -0.5) for d in [half * cmath.rect(1, side)])
        if isinstance(t, (Line, Arrow)):
            return lambda w, h: _beside(points[0], points[1], w, h)
        if isinstance(t, Arc) and not t.sector:
            return lambda w, h: (p for j in (30, 15, 45) for p in _beside(points[j], points[j + 1], w, h))
        if isinstance(t, Arc):  # inside it, or beyond its arc
            o, d = points[0], _direction(points[31] - points[0]) if t.turn < math.tau - 0.01 else -1j
            r = abs(points[31] - o)
            return lambda w, h: (p for spot in ((p for p in _within(points[:-1], w, h) if _inside(p, points)),
                                                (o + d * cmath.rect(1, side) * (r + reach + abs(d.real) * w / 2 + abs(d.imag) * h / 2) for reach in (8, 14, 22, 32, 46) for side in (0, 0.2, -0.2, 0.4, -0.4)),
                                                _within(points[:-1], w, h)) for p in spot)
        return lambda w, h: _own(_within(points[:-1], w, h), others(label, points))

    def others(label: Part, points: list[Point]) -> list[list[Point]]:
        """The smaller areas that lie there while a name is there: what is written on one of them names that one."""
        found = []
        for p in parts:
            if p.fill and p.shape is not label.shape.target and isinstance(p.shape, (Polygon, Circle)):
                stages = [(p.first, p.drawn), *p.moves]
                for (since, stage), until in zip(stages, [*(when for when, _ in p.moves), p.last]):
                    if since < label.last and label.first < until and _area(area := outline(stage)[:-1]) < 0.98 * _area(points[:-1]):
                        found.append(area)
        return found

    def follow(label: Part, written: Point) -> None:
        """A name goes along when its thing is moved."""
        own = next((p for p in parts if p.shape is label.shape.target), None)
        if own is None or not own.moves:
            return

        def centre(s: Shape) -> Point:
            x0, y0, x1, y1 = _bounds(outline(s))
            return complex(x0 + x1, y0 + y1) / 2
        start = centre(next((m for when, m in reversed(own.moves) if when < label.first), own.drawn))
        w, h = width_of(label.shape.text, size), size * 1.12
        for when, stage in own.moves:
            if label.first < when < label.last:
                way = centre(stage) - start
                now = written + way
                paper.taken.append(((now.real - w / 2, now.imag - h / 2, now.real + w / 2, now.imag + h / 2), when, label.last))
                paper.acts.append((when, ["move", label.id, [round(way.real, 2), round(way.imag, 2), 0]]))

    order = {Point: 0, Dot: 0, Corner: 1, Line: 2, Arrow: 2}  # who has the least choice goes first
    for label in sorted(labels, key=lambda l: order.get(type(l.shape.target), 3)):
        t = label.shape.target
        written = paper.write(label, spots(label), next((p.name for p in parts if p.shape is t), "") if not isinstance(t, Point) else "")
        if written is not None:
            follow(label, written)
    return paper


def _boxes(parts: list[Part], labels: list[Part], room: Rect, size: float, shrink: float) -> Paper:
    """Boxes and arrows: a ring when they go round, otherwise in the order of the arrows."""
    paper = Paper(room, size)
    boxes = [p for p in parts if isinstance(p.shape, Box)]
    arrows = [p for p in parts if isinstance(p.shape, Arrow)]
    index = {id(p.shape): i for i, p in enumerate(boxes)}
    ways = [(index[id(p.shape.a)], index[id(p.shape.b)]) for p in arrows]
    n, (x0, y0, x1, y1) = len(boxes), room
    middle = complex((x0 + x1) / 2, (y0 + y1) / 2)
    following = dict(ways)
    ring, k = [0], following.get(0)
    while k is not None and k not in ring:
        ring.append(k)
        k = following.get(k)
    round_ = n > 2 and k == 0 and len(ring) == n and len(ways) == n
    if round_:
        cols, rows = 3 if n > 4 else 2.4, 3 if n > 4 else 2.4
        ranks = None
    else:
        rank = [0] * n
        for _ in range(n):
            for a, b in ways:
                if a < b or rank[a] < n:
                    rank[b] = max(rank[b], min(rank[a] + 1, n - 1)) if a != b and (b, a) not in ways[:ways.index((a, b))] else rank[b]
        if not ways:
            rank = list(range(n))
        used = sorted(set(rank))
        ranks = [[i for i in range(n) if rank[i] == r] for r in used]
        across = (x1 - x0) > 1.25 * (y1 - y0)
        cols, rows = (len(ranks), max(map(len, ranks))) if across else (max(map(len, ranks)), len(ranks))
    share = 0.62 * shrink if ways else 0.86
    bw, bh = min((x1 - x0) / cols * share, 270), min((y1 - y0) / rows * share, 108)
    if round_:
        radius = complex((x1 - x0 - bw) / 2, (y1 - y0 - bh) / 2)
        middles = [0j] * n
        for place, i in enumerate(ring):
            a = -math.pi / 2 + math.tau * place / n
            middles[i] = middle + complex(math.cos(a) * radius.real, math.sin(a) * radius.imag)
    else:
        middles = [0j] * n
        for r, row in enumerate(ranks):
            for c, i in enumerate(row):
                u, v = (r + 0.5) / len(ranks), (c + 0.5) / len(row)
                middles[i] = complex(x0 + (x1 - x0) * (u if across else v), y0 + (y1 - y0) * (v if across else u))

    for part, m in zip(boxes, middles):
        r = (m.real - bw / 2, m.imag - bh / 2, m.real + bw / 2, m.imag + bh / 2)
        paper.taken.append((r, part.first, part.last))
        frame = [complex(r[0], r[1]), complex(r[2], r[1]), complex(r[2], r[3]), complex(r[0], r[3]), complex(r[0], r[1])]
        lines = _lines(part.shape.text, bw - 16, size)
        fit = min(size, *((bw - 14) / width_of(l, 1) for l in lines), (bh - 8) / (1.2 * len(lines)))
        paper.add(part, _filled(part.color, _path(frame)) + f'<path d="{_path(frame)}" {_look(part, True)}/>'
                  + "".join(words(l, m + (i - (len(lines) - 1) / 2) * fit * 1.2j, fit, part.color) for i, l in enumerate(lines)), "draw")
    for part, (a, b) in zip(arrows, ways):
        d = _direction(middles[b] - middles[a])
        edge = min(bw / 2 / max(abs(d.real), 1e-9), bh / 2 / max(abs(d.imag), 1e-9)) + 7
        side = d * 1j * 9 if (b, a) in ways else 0  # there and back lie side by side
        ends = [middles[a] + d * edge + side, middles[b] - d * edge + side]
        if _dot(ends[1] - ends[0], d) < 12:
            paper.lost.append(part)
            continue
        head = _head(*ends, 14)
        paper.stroke(ends, part.first, part.last)
        paper.stroke(head, part.first, part.last)
        paper.add(part, "".join(f'<path d="{_path(p)}" {_look(part)}/>' for p in (ends, head)), "draw")
        for label in labels:
            if label.shape.target is part.shape:
                paper.write(label, lambda w, h, ends=ends: _beside(*ends, w, h), part.name)
    return paper


def _lines(text: str, width: float, size: float) -> list[str]:
    out: list[str] = []
    for word in text.split():
        if out and width_of(f"{out[-1]} {word}", size) <= width:
            out[-1] += f" {word}"
        else:
            out.append(word)
    return out or [""]


def _row(part: Part, marks: list[Part], labels: list[Part], room: Rect, size: float) -> Paper:
    """Cells side by side, with what is pointed at and what is ruled out."""
    paper = Paper(room, size)
    texts = part.shape.texts
    x0, y0, x1, y1 = room
    side = min((x1 - x0 - 6) / len(texts), y1 - y0 - 2 * size * 1.5, 96)
    left, top = (x0 + x1 - side * len(texts)) / 2, (y0 + y1 - side) / 2
    fit = min(size * 1.1, side * 0.6, *((side - 6) / width_of(t or " ", 1) for t in texts))

    def frame(first: int, last: int, inset: float = 0) -> list[Point]:
        a, b = left + side * (first - 1) + inset, left + side * last - inset
        return [complex(a, top + inset), complex(b, top + inset), complex(b, top + side - inset), complex(a, top + side - inset), complex(a, top + inset)]
    paper.taken.append(((left, top, left + side * len(texts), top + side), part.first, part.last))
    lines = [frame(1, len(texts))] + [[complex(left + side * i, top), complex(left + side * i, top + side)] for i in range(1, len(texts))]
    paper.add(part, "".join(f'<path d="{_path(p)}" {_look(part, True)}/>' for p in lines)
              + "".join(words(t, complex(left + side * (i + 0.5), top + side / 2), fit, part.color) for i, t in enumerate(texts)), "draw")
    for mark in marks:
        s = mark.shape
        if s.out:
            across = _path([complex(left + side * (s.first - 1) + 6, top + side - 6), complex(left + side * s.last - 6, top + 6)])
            paper.add(mark, f'<path class="area" d="{_path(frame(s.first, s.last, 2))}Z" fill="var(--ground)" fill-opacity=".62"/><path d="{across}" {_look(mark, True)}/>', "draw")
        else:
            points = frame(s.first, s.last, 3)
            paper.add(mark, _filled(mark.color, _path(points)) + f'<path d="{_path(points)}" {_look(mark)}/>', "draw")
        for label in labels:
            if label.shape.target is s:
                paper.write(label, lambda w, h, f=frame(s.first, s.last): (p for a, b in (f[0:2], f[2:4]) for p in _beside(a, b, w, h)), mark.name)
    return paper


def _bars(bars: list[Part], labels: list[Part], room: Rect, size: float) -> Paper:
    """As high as their values, from one ground."""
    paper = Paper(room, size)
    x0, y0, x1, y1 = room
    each = min((x1 - x0) / len(bars), 170)
    left, wide = (x0 + x1 - each * len(bars)) / 2, each * 0.56
    ground, most = y1 - size * 1.7, max(p.shape.value for p in bars) or 1
    high = ground - y0 - size * 1.7
    for i, part in enumerate(bars):
        x, h = left + each * (i + 0.5), high * part.shape.value / most
        corners = [complex(x - wide / 2, ground), complex(x + wide / 2, ground), complex(x + wide / 2, ground - h), complex(x - wide / 2, ground - h)]
        flat = [complex(p.real, ground) for p in corners]
        paper.add(part, _filled(part.color, _path(corners)) + f'<path d="{_path([*corners, corners[0]])}" {_look(part)}/>'
                  + words(part.shape.text, complex(x, ground + size * 0.85), min(size, (each - 4) / width_of(part.shape.text, 1)), "white"), f"unfold {_path([*flat, flat[0]])}")
        for label in labels:
            if label.shape.target is part.shape:
                paper.size = min(size, (each - 4) / width_of(label.shape.text, 1))
                paper.write(label, lambda w, hh, x=x, h=h: iter([complex(x, ground - h - size * 0.8)]), part.name)
                paper.size = size
    return paper


WEIGHT = {"plane": 5.0, "boxes": 4.0, "bars": 3.4, "cells": 1.6}


def draw(figure: Figure, w: int, h: int) -> tuple[str, dict[int, list], list[tuple[int, str]]]:
    """The board as one SVG with every part in it, what happens to them step by step, and what there was no room for.

    An act is ["in", id], ["out", id], ["move", id, [x, y, degrees]], ["fly", id, [[x, y, degrees], ...]] with one entry for each tile,
    ["run", id, [path, ...]], ["ride", id, [[x, y], ...]] or ["scene", number]."""
    size = min(max(min(w, h) * 0.055, 19), 36)
    acts: list[tuple[When, list]] = [(at, ["scene", n]) for n, at in figure.scenes.items() if n]
    lost: list[tuple[int, str]] = []
    scenes = []
    for scene in figure.scenes:
        papers = _scene([p for p in figure.parts if p.scene == scene], w, h, size)
        scenes.append(f'<g data-scene="{scene}">{"".join(x for p in papers for x in p.shapes)}{"".join(x for p in papers for x in p.texts)}</g>')
        ends = figure.scenes.get(scene + 1)
        acts += [act for p in papers for act in p.acts if not (act[1][0] == "out" and act[0] == ends)]
        lost += [(part.first[0], part.shape.text if isinstance(part.shape, Label) else part.name) for p in papers for part in p.lost]
    steps: dict[int, list] = {}
    for when, act in sorted(acts, key=lambda a: a[0]):
        steps.setdefault(when[0], []).append(act)
    return f'<svg viewBox="0 0 {w} {h}" fill="none" font-family="{FONT}">{"".join(scenes)}</svg>', steps, lost


def _scene(parts: list[Part], w: int, h: int, size: float) -> list[Paper]:
    labels = [p for p in parts if isinstance(p.shape, Label)]
    boxes = [p for p in parts if isinstance(p.shape, Box) or isinstance(p.shape, Arrow) and isinstance(p.shape.a, Box)]
    plane = [p for p in parts if isinstance(p.shape, PLANE) or isinstance(p.shape, Arrow) and not isinstance(p.shape.a, Box)]
    loose = [l for l in labels if isinstance(l.shape.target, Point) or any(l.shape.target is p.shape for p in plane)]
    bars = [p for p in parts if isinstance(p.shape, Bar)]
    blocks = [(kind, some[0].first, some[0]) for kind, some in (("plane", plane + loose), ("boxes", boxes), ("bars", bars)) if some]
    blocks += [("cells", p.first, p) for p in parts if isinstance(p.shape, Cells)]
    blocks.sort(key=lambda b: b[1])
    total, room, top = sum(WEIGHT[k] for k, _, _ in blocks), h - GAP * (len(blocks) - 1), 0.0
    papers = []
    for kind, _, part in blocks:
        high = room * WEIGHT[kind] / total
        area = (4.0, top + 4, w - 4.0, top + high - 4)
        if kind == "bars":
            best = _bars(bars, labels, area, size)
        elif kind == "cells":
            best = _row(part, [p for p in parts if isinstance(p.shape, CellMark) and p.shape.cells is part.shape], labels, area, size)
        else:
            best = None
            for s, k in itertools.product((1, 0.88), (1, 0.92, 0.84, 0.76, 0.66, 0.56)):  # smaller until every label has its place
                paper = _plane(plane, loose, area, size * s, k) if kind == "plane" else _boxes(boxes, labels, area, size * s, k)
                if best is None or len(paper.lost) < len(best.lost):
                    best = paper
                if not paper.lost:
                    break
        papers.append(best)
        top += high + GAP
    return papers
