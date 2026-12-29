//! No text ends the program: whatever a model writes is carried out or refused.

use super::{board::Figure, draw::draw, value::Value};

/// A plain generator of pseudo-random numbers, so that a failure comes back.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0.checked_rem(u64::try_from(sides).unwrap()).unwrap()).unwrap()
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.roll(of.len())]
    }
}

const WORDS: &[&str] = &[
    "A",
    "B",
    "C",
    "x",
    "sq",
    "c",
    "=",
    "=",
    "(",
    "(",
    "(",
    ")",
    ")",
    ")",
    "[",
    "]",
    "{",
    "}",
    ",",
    ",",
    ",",
    ".",
    ":",
    ";",
    "+",
    "-",
    "*",
    "**",
    "/",
    "//",
    "%",
    "<",
    "==",
    "~",
    "|",
    "point",
    "square",
    "circle",
    "segment",
    "line",
    "polygon",
    "regular",
    "arc",
    "sector",
    "half",
    "angle",
    "right",
    "tiles",
    "cells",
    "mark",
    "cross",
    "box",
    "arrow",
    "bar",
    "label",
    "scene",
    "hide",
    "move",
    "copy",
    "repeat",
    "fly",
    "run",
    "on",
    "meet",
    "corner",
    "dot",
    "fills",
    "length",
    "round",
    "cell",
    "0",
    "1",
    "2",
    "3",
    "12",
    "90",
    "1e15",
    "1e400",
    "99999999999999999999999999999999999999999",
    "0x1f",
    "1j",
    "'a'",
    "\"?\"",
    "f'{x!r:>{1}}'",
    "'",
    "True",
    "None",
    "if",
    "else",
    "for",
    "in",
    "not",
    "and",
    "lambda",
    "def",
    "match",
    "case",
    "yield",
    "\n",
    "\n    ",
    "\\",
    "#",
    "가",
    "²",
    "°",
    "$",
    "into",
    "color",
    "text",
    "from",
];

/// Statements that build a board, so that the random ones have something to hit.
const START: &[&str] = &[
    "A, B, C = point(0, 0), point(4, 0), point(0, 3)",
    "sq = square(A, B)",
    "c = circle(A, 2)",
    "t = tiles(sq, 2)",
    "row = cells(1, 2, 3)",
    "P = on(c, 30)",
    "box1, box2 = box('a'), box('b')",
    "label(sq, '16')",
    "s = segment(P, B, 'r')",
];

const CALLS: &[&str] = &[
    "dot({}, {})",
    "segment({}, {})",
    "line({}, {}, {})",
    "polygon({}, {}, {})",
    "square({}, {}, {})",
    "regular({}, {}, {})",
    "circle({}, {})",
    "arc({}, {}, {}, sector={})",
    "angle({}, {}, {}, '?')",
    "tiles({}, {}, {})",
    "mark({}, {}, {})",
    "arrow({}, {})",
    "bar({}, {})",
    "label({}, {})",
    "move({}, {}, {})",
    "copy({}, {}, {}, {})",
    "repeat({}, {}, {})",
    "fly({}, into={})",
    "run({}, {}, {})",
    "fills({}, {}, {})",
    "x = meet({}, {})",
    "hide({})",
    "x = [{}, {}]",
    "scene(); dot({}, color={})",
];

const ARGS: &[&str] = &[
    "A",
    "B",
    "C",
    "P",
    "sq",
    "c",
    "t",
    "row",
    "s",
    "box1",
    "box2",
    "x",
    "0",
    "1",
    "-7",
    "2.5",
    "1e15",
    "''",
    "'xx yy'",
    "[x, x]",
    "point(1, 1)",
    "True",
];

fn statement(dice: &mut Dice) -> String {
    match dice.roll(3) {
        0 => {
            let mut out = dice.pick(CALLS).to_owned();
            while out.contains("{}") {
                out = out.replacen("{}", dice.pick(ARGS), 1);
            }
            out
        }
        1 => (0..dice.roll(14)).map(|_| dice.pick(WORDS)).collect::<Vec<_>>().join(if dice.roll(3) == 0 { "" } else { " " }),
        _ => {
            let mut out = String::new();
            for _ in 0..dice.roll(24) {
                let sides = if dice.roll(9) == 0 { 0x3000 } else { 127 };
                out.extend(char::from_u32(u32::try_from(dice.roll(sides)).unwrap()));
            }
            out
        }
    }
}

fn ask(figure: &mut Figure, text: &str, step: i64, dice: &mut Dice) {
    figure.add(text, step);
    if dice.roll(7) == 0 {
        drop(figure.value(text));
    }
    if dice.roll(400) == 0 {
        figure.numbers();
        figure.told(step);
        let sides = [i64::MIN, -5, 0, 40, 300, 730, 2000, i64::MAX];
        let (w, h) = (sides[dice.roll(sides.len())], sides[dice.roll(sides.len())]);
        drop(draw(figure, w, h));
    }
}

#[test]
fn random_texts_are_carried_out_or_refused() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut figure = Figure::new();
    let mut carried_out = 0_usize;
    for n in 0..100_000_i64 {
        if n % 60 == 0 {
            carried_out = carried_out.saturating_add(figure.made.len());
            figure = Figure::new();
            for s in START {
                figure.add(s, 1);
            }
            assert_eq!(figure.faults, [], "the board to start from");
        }
        let text = statement(&mut dice);
        ask(&mut figure, &text, (n % 60).checked_div(12).unwrap().saturating_add(1), &mut dice);
    }
    assert!(carried_out > 20_000, "too few statements were carried out: {carried_out}");
}

/// A debug build keeps far more on the stack than the one that runs: it gets the 8 MB of a program's main thread.
#[test]
fn long_and_deep_texts_are_refused_without_overflow() {
    std::thread::scope(|scope| std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(scope, long_and_deep).map(|_| ())).unwrap();
}

fn long_and_deep() {
    let deep = "1 or 1 and 1 < 1 | 1 ^ 1 & 1 << 1 + 1 * (".repeat(200) + "1" + &")".repeat(200);
    let texts = [
        deep,
        "[".repeat(200) + &"]".repeat(200),
        "{".repeat(200) + &"}".repeat(200),
        "f(".repeat(200) + &")".repeat(200),
        "[".repeat(100_000),
        format!("x = 1{}", "+1".repeat(100_000)),
        format!("x = {}1", "-".repeat(100_000)),
        format!("x = {}1", "not ".repeat(100_000)),
        format!("x = 1{}", "**1".repeat(100_000)),
        format!("x = {}1", "1 if 1 else ".repeat(100_000)),
        format!("x = {}1", "lambda: ".repeat(100_000)),
        format!("a{}", ".b()[0]".repeat(100_000)),
        format!("{}x", "if x:\n ".repeat(10_000)),
        (0..200).map(|i| " ".repeat(i) + "if x:\n").collect::<String>(),
    ];
    let mut figure = Figure::new();
    for text in &texts {
        figure.add(text, 1);
        drop(figure.value(text));
    }
    // A list in a list in a list: each statement adds a floor and doubles what is said.
    figure.add("a = [1]", 1);
    for _ in 0..1000 {
        figure.add("a = [a, a]", 1);
    }
    figure.add("x = cells(a, a)", 1);
    figure.add("dot(point(0, 0), a)", 1);
    assert!(figure.value("1 + 1").is_ok_and(|v| v.same(&Value::Int(2))));
}

#[test]
fn the_recursion_limit_of_python_is_kept() {
    for (one, more) in [("1", "+1"), ("1", "**1"), ("", "-")] {
        let mut figure = Figure::new();
        let text = |n: usize| if one.is_empty() { format!("x = {}1", more.repeat(n)) } else { format!("x = {one}{}", more.repeat(n)) };
        figure.add(&text(991), 1);
        assert_eq!(figure.faults, []);
        figure.add(&text(992), 1);
        assert!(matches!(&figure.faults[..], [(_, why)] if why.ends_with("its arguments do not fit")));
    }
}
