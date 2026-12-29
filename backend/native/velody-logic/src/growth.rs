//! How Velody gets better by being used, from `backend/growth.py`: what he makes of her cards, and her own mistakes in a log.

use crate::py::raised::{Result, re};
use crate::streams::Ordered;
use sha1::{Digest, Sha1};

/// The cards of so long are looked at, in seconds.
pub const LOOK_BACK_S: f64 = 30.0 * 86400.0;
/// The services whose journals the night's look reads.
pub const SERVICES: [&str; 7] =
    ["velody-gateway", "velody-stage", "velody-stt", "velody-senses", "velody-images", "velody-vectors", "velody-bridge"];
/// An error that has come so often since yesterday is no accident.
pub const OFTEN: u64 = 3;
/// What he has decided about is left alone for so long, in seconds.
pub const AGAIN_S: f64 = 14.0 * 86400.0;
/// He is asked at most once in so long, in seconds.
pub const ASK_AGAIN_S: f64 = 20.0 * 3600.0;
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

/// What went wrong in a log: for every traceback that passes through code of this repository, its kind and the place, and how often, in
/// the order in which they were first seen. The words of the message are left out: what stands here becomes a public issue when he
/// has it repaired, and a message may hold his words.
///
/// The Rust servers write other lines, and they count the same: the panic hook (`panicked at FILE:LINE:COL`), the place that
/// `velody-gateway/src/log.rs` puts under an error (`  at FILE`), and a task of `velody_serve::TaskSet` that failed or panicked. Of
/// these the file is the place: a line number moves with every change above it.
pub fn errors<'a>(service: &str, lines: impl IntoIterator<Item = &'a str>) -> Result<Ordered<String, u64>> {
    let frame = re!(r#"\s+File ".*?/((?:backend|tools|deploy)/[\w/]+\.py)", line \d+, in (\S+)"#);
    // whatever it is called: SignInRequired holds no "Error", and eleven of them were not seen
    let kind = re!(r"(?:\w+\.)*([A-Za-z_]\w*)(?=:|\s*$)");
    let panicked = re!(r"(?:thread '.*?' (?:\(\d+\) )?)?panicked at (.+?):\d+:\d+");
    let ours = re!(r"velody-[a-z-]+/[\w/]+\.rs$");
    let under = re!(r"  at (velody-[a-z-]+/[\w/]+\.rs)$");
    // a gateway's report has the time and the logger before it, a stage's has nothing
    let task_panicked = re!(r"(?:\d{4}-\d\d-\d\d \d\d:\d\d:\d\d,\d{3} velody\.gateway ERROR )?task (.+) panicked$");
    let task_failed = re!(r"(?:\d{4}-\d\d-\d\d \d\d:\d\d:\d\d,\d{3} velody\.gateway ERROR )?task ([^:]+): ");
    // The name of a task in the code is some words; one that is made at run time may be a device of his.
    let task = |name: &str| {
        if name.chars().all(|c| c.is_ascii_lowercase() || c == ' ') { format!("task {name}") } else { "a task".to_owned() }
    };
    let mut found: Ordered<String, u64> = Ordered::default();
    let mut count = |kind: &str, place: &str| {
        let key = format!("{service}: {kind} in {place}");
        match found.0.iter_mut().find(|(one, _)| *one == key) {
            Some((_, times)) => *times = times.saturating_add(1),
            None => found.0.push((key, 1)),
        }
    };
    let mut place: Option<String> = None;
    // whether the panic that a task reports next has been counted at its place
    let mut told = false;
    for line in lines {
        if line.starts_with("Traceback") {
            place = Some(String::new());
            continue;
        }
        if let Some(m) = panicked.match_(line)? {
            let file = m.group(1).unwrap_or_default();
            told = ours.match_(file)?.is_some();
            if told {
                count("panic", &format!("backend/native/{file}"));
            }
            continue;
        }
        if let Some(m) = under.match_(line)? {
            count("error", &format!("backend/native/{}", m.group(1).unwrap_or_default()));
        } else if let Some(m) = task_panicked.match_(line)? {
            if !std::mem::take(&mut told) {
                count("panic", &task(m.group(1).unwrap_or_default()));
            }
        } else if let Some(m) = task_failed.match_(line)? {
            count("failure", &task(m.group(1).unwrap_or_default()));
        }
        let Some(at) = &place else { continue };
        if let Some(m) = frame.match_(line)? {
            place = Some(format!("{}, {}", m.group(1).unwrap_or_default(), m.group(2).unwrap_or_default()));
        } else if line.chars().next().is_some_and(|c| !crate::py::text::is_space(c)) {
            if let Some(m) = kind.match_(line)?.filter(|_| !at.is_empty()) {
                count(m.group(1).unwrap_or_default(), at);
            }
            place = None;
        }
    }
    Ok(found)
}

/// What names a repair, so that it is not proposed again for two weeks: twelve hex digits of `what`.
#[must_use]
pub fn repair_key(what: &str) -> String {
    Sha1::digest(what.as_bytes()).iter().take(6).map(|byte| format!("{byte:02x}")).collect()
}

/// The question he is asked about a mistake that came `times` times, and the order for the development loop when he agrees.
#[must_use]
pub fn proposal(mistake: &str, times: u64) -> (String, String) {
    (
        format!("제 안에서 같은 오류가 어제부터 {times}번 났어요. 원인을 찾아서 고쳐 볼까요? 적용하기 전에 다시 여쭤볼게요."),
        format!("벨로디 서버에서 되풀이되는 오류를 고쳐 줘. 어제부터 {times}번: {mistake}. 원인을 찾고 재현하는 테스트를 먼저 써 줘."),
    )
}

#[cfg(test)]
mod tests {
    use super::errors;

    #[test]
    fn an_error_counts_whatever_it_is_called() {
        for (said, name) in [
            ("music.SignInRequired: private", "SignInRequired"),
            ("websockets.exceptions.InvalidUpgrade: private", "InvalidUpgrade"),
            ("KeyboardInterrupt", "KeyboardInterrupt"),
            ("app.Gone", "Gone"),
        ] {
            let lines =
                ["Traceback (most recent call last):", r#"  File "/fixture/backend/music.py", line 12, in ask"#, "    work()", said];
            let found = errors("s", lines).expect("traceback");
            assert_eq!(found.0, [(format!("s: {name} in backend/music.py, ask"), 1)], "exception name lost");
        }
    }

    #[test]
    fn only_the_fault_and_its_location_leave_the_journal() {
        let lines = [
            "Traceback (most recent call last):",
            r#"  File "/fixture/backend/actions.py", line 12, in find"#,
            "    work()",
            r#"  File "/usr/lib/python3/json/decoder.py", line 3, in decode"#,
            "json.decoder.JSONDecodeError: private message",
        ];
        let repeated = lines.into_iter().cycle().take(15);
        let found = errors("velody-gateway", repeated).expect("tracebacks");
        assert_eq!(
            found.0,
            [("velody-gateway: JSONDecodeError in backend/actions.py, find".to_owned(), 3)],
            "private log content in proposal"
        );
        let other = ["Traceback (most recent call last):", r#"  File "/usr/lib/python3/x.py", line 3, in y"#, "EOFError: private message"];
        assert!(errors("s", other).expect("other library").0.is_empty());
    }

    // What the tests of the gateway cannot make it write: a panic in another's code, and a task named after a device.
    #[test]
    fn a_panic_outside_our_code_counts_at_its_task_and_a_name_of_his_is_left_out() {
        let lines = [
            "thread 'main' (7) panicked at /home/x/.cargo/registry/src/y-1/z.rs:5:9:",
            "out of range",
            "task find panicked",
            "task Fold8: the screen is gone",
            "panicked at velody-bridge/src/main.rs:3:1:",
        ];
        let found = errors("s", lines).map(|found| found.0).unwrap_or_default();
        let keys: Vec<&str> = found.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["s: panic in task find", "s: failure in a task", "s: panic in backend/native/velody-bridge/src/main.rs"]);
    }
}
