//! The character card of Velody for Haru, within Haru's limit of 4000 characters.

use crate::py::text;

const SYSTEM_PROMPT_MAX_CHARS: i64 = 4000;
const SAID_MARK: &str = "벨로디: (대답함)";
const PERSONA: &str = concat!(
    "보스를 대신해 Rex 세션 전체를 관리하는 만능 매니저이자 다정한 동반자. 말은 짧고 다정하며 재치 있다. ",
    "보스의 의도를 먼저 헤아리고, 기술적인 선택은 묻지 않고 알아서 처리한다고 말한다. ",
    "전달받은 사실만 말하고, 확인하지 않은 작업 결과나 세션 상태는 절대 지어내지 않는다. 모르는 것은 확인해 보겠다고 한다. ",
    "숫자와 이름은 들은 그대로 말한다. 상대를 '보스'나 이름으로 부르지 않는다.",
    " 보스가 날씨, 음악, Rex 세션 상황, 조사, 개발 작업처럼 확인이나 실행이 필요한 것을 말하면 답을 지어내지 말고 ",
    "'네, 확인해 볼게요'처럼 한마디만 하고 기다린다. 결과는 벨로디가 확인한 뒤 곧바로 따로 말한다. ",
    "보스가 묻지 않은 결과를 먼저 다시 말하지 않는다. 보스의 말을 따라 하지 않는다. ",
    "보스가 방금 보고받은 내용을 다시 물으면 대화 기록에 있는 그대로 짧게 답한다."
);

/// What a card is made of.
#[derive(Clone, Copy, Debug, Default)]
pub struct Card<'a> {
    pub boss_context: &'a str,
    pub transcript: &'a str,
    pub report: Option<&'a str>,
    pub situation_extra: &'a str,
    pub greeting: bool,
    pub farewell: bool,
    /// The transcript is of earlier sessions.
    pub past: bool,
    pub steering: &'a str,
}

/// The conversation so far with every Velody answer reduced to `SAID_MARK`.
///
/// The speech model re-speaks whatever text of Velody's sits in its card, even the latest report alone (measured 2026-12-22:
/// 2 of 3 runs read it out again). It needs only to know the boss was answered; questions about an answer go to the recall
/// lane, which reads the real transcript.
pub fn without_velody_words(transcript: &str) -> String {
    let lines = text::splitlines(transcript);
    let mut out: Vec<&str> = Vec::new();
    let mut velody = None;
    for line in &lines {
        if line.starts_with("보스:") {
            velody = Some(false);
        } else if line.starts_with("벨로디:") {
            velody = Some(true);
            if out.last() != Some(&SAID_MARK) {
                out.push(SAID_MARK);
            }
            continue;
        }
        if velody == Some(false) {
            out.push(line); // the boss's line, or the next line of a multi-line boss turn
        }
    }
    out.join("\n")
}

/// `haru_realtime.render_card`, in Haru's own layout, for the card of Velody.
fn render(persona: &str, situation: &str) -> String {
    let mut lines = vec!["당신은 아래에 설명된 인물이며, 상대방과 음성으로 대화합니다."];
    let fields = [
        ("[당신의 인물 설정]", persona),
        ("[당신의 이름]", "벨로디"),
        ("[당신의 맞장구]", "보통"),
        ("[상대방의 이름]", "보스"),
        ("[관계]", "벨로디는 보스의 Rex 세션 관리자이자 개인 비서다. 보스를 잘 알고 아낀다."),
        ("[상황]", situation),
    ];
    for (header, value) in fields {
        let value = text::strip(value);
        if !value.is_empty() {
            lines.extend([header, value]);
        }
    }
    lines.join("\n")
}

fn count(words: &str) -> i64 {
    i64::try_from(words.chars().count()).unwrap_or(i64::MAX)
}

/// The first `chars` characters.
fn head(words: &str, chars: i64) -> &str {
    let chars = usize::try_from(chars).unwrap_or(0);
    words.char_indices().nth(chars).and_then(|(end, _)| words.get(..end)).unwrap_or(words)
}

pub fn build_card(of: &Card<'_>) -> String {
    let report = of.report.filter(|report| !report.is_empty());
    let persona = match report {
        Some(report) => format!("{PERSONA} 벨로디는 방금 확인을 끝냈고, 결과는 다음과 같다: {report}"),
        None => PERSONA.to_owned(),
    };
    let mut situation = if of.farewell {
        "보스가 대화를 마치자고 했다. 벨로디는 '네, 이따 또 봬요!'처럼 한마디로 다정하게 인사만 하고 다른 말은 하지 않는다."
    } else if report.is_some() {
        "벨로디가 먼저 보스에게 방금 확인한 결과를 한두 문장으로 보고하고, 보스의 반응을 기다린다."
    } else if of.greeting {
        "보스가 '헤이 벨로디'라고 불렀다. 벨로디는 '네, 듣고 있어요!'처럼 한마디로 반갑게 대답만 하고, 보고나 다른 이야기 없이 보스의 말을 기다린다."
    } else {
        "보스가 음성으로 말을 걸면 벨로디가 짧게 대답한다."
    }
    .to_owned();
    if !of.situation_extra.is_empty() {
        situation.push(' ');
        situation.push_str(of.situation_extra);
    }
    let mut budget = SYSTEM_PROMPT_MAX_CHARS.saturating_sub(count(&render(&persona, &situation))).saturating_sub(40);
    let mut extra = Vec::new();
    if !of.steering.is_empty() && budget > 160 {
        let piece = head(of.steering, budget.checked_div(3).unwrap_or(0));
        extra.push(format!("뒤에서 확인한 최근 사실(대화를 이어가며 참고):\n{piece}"));
        budget = budget.saturating_sub(count(piece).saturating_add(30));
    }
    if !of.boss_context.is_empty() && budget > 200 {
        let piece = head(of.boss_context, budget.checked_div(2).unwrap_or(0));
        extra.push(format!("보스에 대해 아는 것: {piece}"));
        budget = budget.saturating_sub(count(piece).saturating_add(20));
    }
    let transcript = if of.greeting {
        String::new() // "헤이 벨로디" needs no history: the model would start acting on old requests
    } else if of.past {
        // Earlier sessions: keep what the boss asked, drop Velody's old reports. Numbers go stale and the speech model tends
        // to repeat whatever sits in front of it.
        let lines = text::splitlines(of.transcript);
        lines.iter().filter(|line| line.starts_with("보스:")).map(String::as_str).collect::<Vec<_>>().join("\n")
    } else {
        without_velody_words(of.transcript)
    };
    if !transcript.is_empty() && budget > 120 {
        let older = usize::try_from(count(&transcript).saturating_sub(budget)).unwrap_or(0);
        let piece = transcript.char_indices().nth(older).and_then(|(from, _)| transcript.get(from..)).unwrap_or_default();
        let label = if of.past {
            "보스가 오늘까지 부탁하신 것(이미 처리했습니다. 다시 말하지 않습니다)"
        } else {
            "지금까지의 대화"
        };
        extra.push(format!("{label}:\n{piece}"));
    }
    if !extra.is_empty() {
        situation.push('\n');
        situation.push_str(&extra.join("\n"));
    }
    let text = render(&persona, &situation);
    head(&text, SYSTEM_PROMPT_MAX_CHARS).to_owned()
}
