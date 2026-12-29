//! Small decisions on words: what came of a job, when news makes no sound, and what a button or a word may do.

use super::{Patterns, Wrong};
use crate::py::re::ReError;

/// What the screen is told of a job: what became of what it wanted done outside, and never what that was, for his mail and
/// calendar are not drawn.
#[must_use]
pub fn came_of(state: &str, outcomes: &[&str]) -> String {
    let has = |one: &str| outcomes.contains(&one);
    let all = |one: &str| !outcomes.is_empty() && outcomes.iter().all(|outcome| *outcome == one);
    if state == "working" {
        // more may be asked of him yet: nothing is said of the whole
        let said = if has("unsure") {
            "아직 하는 중. 바꾸거나 보내려던 것 가운데 됐는지 확인하지 못한 것이 있다"
        } else if has("done") || has("partly") {
            "아직 하는 중. 지금까지 한 것이 있다. 남은 것이 있으면 아직 하지 않았다"
        } else {
            "아직 하는 중. 아직 바꾸거나 보낸 것은 없다"
        };
        return said.to_owned();
    }
    let what = if has("unsure") {
        "바꾸거나 보내려던 것이 됐는지 확인하지 못했다"
    } else if outcomes.is_empty() {
        "이번에 바꾸거나 보낸 것은 없다" // "this time": a job that goes on with another one has its screen
    } else if all("done") {
        "하려던 것을 했다"
    } else if all("not done") {
        "하려던 것은 하지 않았다"
    } else {
        "한 것도 있고 하지 못한 것도 있다" // true of a second try that succeeded, too
    };
    format!("{}. {what}", if state == "done" { "끝났다" } else { "끝내지 못했다" })
}

/// Whether news of the app's work that comes by itself makes no sound at this hour.
#[must_use]
pub const fn night(hour: i8) -> bool {
    hour >= 23 || hour < 8
}

/// Whether she asks him, in the very answer that would carry the order out, if she should.
#[must_use]
pub fn first_asks(patterns: &Patterns, say: &str) -> bool {
    patterns.answer.phrases.sentences(say).iter().any(|sentence| sentence.ends_with('?'))
}

/// The first buttons that the word "승인" presses, besides those that begin with a yes.
const BY_WORD: [&str; 3] = [super::offers::ALLOW, super::offers::APPLY, super::offers::UPDATE];

/// Whether "승인" said aloud presses the first button: a question of the code's own whose first button is the yes to it.
/// `of_the_code`: it is one with a button or a kind.
///
/// # Errors
/// [`Wrong::NoButton`] when there is none.
pub fn by_word(of_the_code: bool, answers: &[&str]) -> Result<bool, Wrong> {
    let first = answers.first().ok_or(Wrong::NoButton)?;
    Ok(of_the_code && answers.len() == 2 && (first.starts_with("네, ") || BY_WORD.contains(first)))
}

/// Who says that something is to be done.
pub enum Proof {
    /// A button of a question on the screen.
    Pressed,
    Words,
}

/// Stops whatever only a button may do when no button was pressed.
///
/// # Errors
/// [`Wrong::NotPressed`] without a button.
pub fn pressed_for(proof: &Proof) -> Result<(), Wrong> {
    match proof {
        Proof::Pressed => Ok(()),
        Proof::Words => Err(Wrong::NotPressed),
    }
}

/// Whether what `order` wants read is shut to the job that would read it. `allowed`: he has let it be read;
/// `company`: it is read by the way of his company.
///
/// # Errors
/// When the pattern fails.
pub fn barred(patterns: &Patterns, allowed: bool, company: bool, order: &str) -> Result<bool, ReError> {
    Ok(!allowed && (Patterns::hit(&patterns.google, order)? || !company))
}

/// Why `YouTube` gave him no song, as the mind hears it. It is not that she is stuck.
#[must_use]
pub const fn youtube_refusal(signed: bool) -> &'static str {
    if signed {
        "유튜브가 이 컴퓨터에 노래를 주지 않고 있고, 로그인한 쿠키로도 받아 오지 못했다. 맥이 켜져 있고, 맥의 ego lite 브라우저가 유튜브에 로그인되어 있어야 한다"
    } else {
        "유튜브가 이 컴퓨터에 노래를 주지 않고 있어서 받아 올 수 없다. 전에는 두 시간쯤 지나 풀렸다"
    }
}
