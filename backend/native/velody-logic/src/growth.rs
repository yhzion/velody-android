//! How Velody gets better by being used, from `backend/growth.py`: what he makes of her cards, and her own mistakes in a log.

use crate::py::raised::{Result, re};
use std::collections::BTreeMap;

/// The cards of so long are looked at, in seconds.
pub const LOOK_BACK_S: f64 = 30.0 * 86400.0;
/// So many cards of a kind must have been seen before anything is made of it.
const ENOUGH: i64 = 6;
const PUT_AWAY: f64 = 0.5;
const KEPT: f64 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liked {
    Less,
    More,
}

impl Liked {
    pub fn word(self) -> &'static str {
        match self {
            Self::Less => "less",
            Self::More => "more",
        }
    }
}

/// What he does with the cards of each kind he has a clear mind about: "less" when he puts them away unread, "more" when he keeps them.
/// `outcomes`: for each kind, how often each thing happened.
pub fn habits(outcomes: &[(String, Vec<(String, i64)>)]) -> Vec<(&str, Liked)> {
    let mut found = Vec::new();
    for (kind, how) in outcomes {
        let seen = how.iter().fold(0_i64, |sum, (_, n)| sum.saturating_add(*n));
        let share = |what: &str| how.iter().find(|(had, _)| had == what).map_or(0, |(_, n)| *n) as f64 / seen as f64;
        if seen < ENOUGH {
            continue;
        }
        if share("away") >= PUT_AWAY {
            found.push((kind.as_str(), Liked::Less));
        } else if share("kept") >= KEPT {
            found.push((kind.as_str(), Liked::More));
        }
    }
    found
}

/// The same for the model that chooses the cards.
pub fn told<'a>(liked: impl IntoIterator<Item = (&'a str, &'a str)> + Clone) -> String {
    let of = |want: &str| liked.clone().into_iter().filter(|(_, how)| *how == want).map(|(kind, _)| kind).collect::<Vec<_>>();
    let (less, more) = (of("less"), of("more"));
    let mut said = Vec::new();
    if !less.is_empty() {
        said.push(format!("He mostly puts away cards of kind {}: only when it really matters.", less.join(", ")));
    }
    if !more.is_empty() {
        said.push(format!("He likes to keep cards of kind {}.", more.join(", ")));
    }
    said.join(" ")
}

/// What went wrong in a log: for every traceback that passes through code of this repository, its kind and the place, and how often. The
/// words of the message are left out: what stands here becomes a public issue when he has it repaired, and a message may hold his words.
pub fn errors<'a>(service: &str, lines: impl IntoIterator<Item = &'a str>) -> Result<BTreeMap<String, u64>> {
    let frame = re!(r#"\s+File ".*?/((?:backend|tools|deploy)/[\w/]+\.py)", line \d+, in (\S+)"#);
    // whatever it is called: SignInRequired holds no "Error", and eleven of them were not seen
    let kind = re!(r"(?:\w+\.)*([A-Za-z_]\w*)(?=:|\s*$)");
    let mut found = BTreeMap::new();
    let mut place: Option<String> = None;
    for line in lines {
        if line.starts_with("Traceback") {
            place = Some(String::new());
            continue;
        }
        let Some(at) = &place else { continue };
        if let Some(m) = frame.match_(line)? {
            place = Some(format!("{}, {}", m.group(1).unwrap_or_default(), m.group(2).unwrap_or_default()));
        } else if line.chars().next().is_some_and(|c| !crate::py::text::is_space(c)) {
            if let Some(m) = kind.match_(line)?.filter(|_| !at.is_empty()) {
                let count = found.entry(format!("{service}: {} in {at}", m.group(1).unwrap_or_default())).or_insert(0_u64);
                *count = count.saturating_add(1);
            }
            place = None;
        }
    }
    Ok(found)
}
