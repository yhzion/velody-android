//! Table values exported from `backend/stage/type_direction.py`.

use super::FacePair;

pub(super) const MATTERS: &[&str] = &["paper", "ink", "neon", "clay", "metal", "water", "chalk", "glass", "print"];
pub(super) const ACTS: &[&str] = &[
    "blow", "brush", "drop", "echo", "float", "inflate", "jamo", "magnet", "melt", "merge", "push", "ribbon", "shatter", "stack", "still",
    "stretch", "swing", "throw",
];
pub(super) const SMALL: &[&str] = &[
    "a", "an", "and", "are", "at", "be", "but", "for", "i", "in", "is", "it", "me", "my", "of", "on", "or", "so", "the", "to", "we",
    "with", "you", "것", "그", "나", "난", "내", "너", "넌", "네", "다", "더", "또", "수", "이", "저", "좀",
];
pub(super) const USUAL: FacePair = (("Do Hyeon", 400), ("Bebas Neue", 400));
pub(super) const FACES: &[(&str, FacePair)] = &[
    (r"brush|calligra|ink|raw|grunge", (("East Sea Dokdo", 400), ("East Sea Dokdo", 400))),
    (r"hand|script|diary|pencil|marker", (("Nanum Pen Script", 400), ("Nanum Pen Script", 400))),
    (r"round|cute|bubbl|soft|playful|kawaii|puffy", (("Jua", 400), ("Bagel Fat One", 400))),
    (r"futur|digital|tech|pixel|cyber|geometric|sci-?fi", (("Orbit", 400), ("Unbounded", 600))),
    (r"(?<!sans.)(?<!sans)serif|elegan|editorial|classic|literar|romantic|roman\b", (("Noto Serif KR", 600), ("Playfair Display", 700))),
    (r"condens|narrow|tall|poster|bold|heavy|black|impact|block", (("Black Han Sans", 400), ("Anton", 400))),
    (r"neon|sign|retro|80s|synth", (("Do Hyeon", 400), ("Bebas Neue", 400))),
];
