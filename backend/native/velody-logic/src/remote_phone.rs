//! A phone that a job looks at and touches, from `backend/remote_phone.py`: the steps there are, and what a step would touch and whether it
//! is put to him again. That is judged by what stands on the screen of the phone, never by what the job says of it.

use crate::agent_reach::{line, refused};
use crate::py::{
    raised::{Result, re},
    text, value,
};
use crate::rex_observer::drop_secret_lines;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::net::Ipv4Addr;

/// A button says what it does in a few words; what is longer is something to read, a message for instance, unless it is named a button.
const SHORT: usize = 40;

/// A node of the screen as `uiautomator` writes it.
#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Node {
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub class: Option<String>,
    pub resource_id: Option<String>,
    pub bounds: Option<String>,
    pub clickable: Option<String>,
    pub long_clickable: Option<String>,
    pub password: Option<String>,
    pub focused: Option<String>,
    pub package: Option<String>,
    #[serde(default, rename = "node")]
    pub children: Vec<Node>,
}

/// A screen is as deep as the phone says: what is inside is let go one after the other, never a call inside a call.
impl Drop for Node {
    fn drop(&mut self) {
        let mut inside = std::mem::take(&mut self.children);
        while let Some(mut node) = inside.pop() {
            inside.append(&mut node.children);
        }
    }
}

pub type Rect = (i128, i128, i128, i128);

fn written(said: &Option<String>) -> &str {
    said.as_deref().unwrap_or_default()
}

fn yes(said: &Option<String>) -> bool {
    said.as_deref() == Some("true")
}

pub fn rect(node: &Node) -> Result<Rect> {
    let bounds = re!(r"\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]");
    let Some(found) = bounds.fullmatch(written(&node.bounds))? else { return Ok((0, 0, 0, 0)) };
    let at = |group| {
        crate::py::num::int_of(found.group(group).unwrap_or_default()).map_err(|_huge| crate::py::raised::Raised::Python("OverflowError"))
    };
    Ok((at(1)?, at(2)?, at(3)?, at(4)?))
}

/// What a node says: its text, and what it is called for those who do not see it.
pub fn words(node: &Node) -> impl Iterator<Item = &str> {
    let (text, desc) = (written(&node.text), written(&node.content_desc));
    [text, if desc == text { "" } else { desc }].into_iter().filter(|word| !word.is_empty())
}

pub fn touched(node: &Node) -> bool {
    yes(&node.clickable) || yes(&node.long_clickable)
}

pub fn field(node: &Node) -> bool {
    written(&node.class).ends_with("EditText")
}

/// Texts of the screen as they may go on: without a line that is a password or a key.
pub fn shown<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> Result<Vec<String>> {
    let mut kept: Vec<String> = Vec::new();
    for word in words {
        let word = drop_secret_lines(word.as_ref())?;
        if !word.is_empty() && !kept.contains(&word) {
            kept.push(word);
        }
    }
    Ok(kept)
}

/// The short texts of the screen, as he is to see them with a question: enough to see whom a message is for.
pub fn lines<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Result<Vec<String>> {
    let mut found = shown(nodes.into_iter().filter(|node| !yes(&node.password)).flat_map(words).map(|word| line(word, 60)))?;
    found.truncate(16);
    Ok(found)
}

pub fn typed<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Result<Vec<String>> {
    let filled = nodes.into_iter().filter(|node| field(node) && !written(&node.text).is_empty() && !yes(&node.password));
    shown(filled.map(|node| line(written(&node.text), 200)))
}

/// What is hard to take back, and other words for it.
const RISKY: &str = r"(?i)보내|보냄|보낼|전송|발송|전달|공유|업로드|통화|전화(?!번호)|발신|수신(?!함|자)|받기|걸기|삭제|지우|지울|지움|제거|휴지통|비우기|초기화|결제|결재|지불|납부|구매|구입|주문|구독|송금|입금|출금|이체|충전|기부|후원|게시(?!판)|올리기|설치|탈퇴|해지|로그아웃|차단|나가기|참여|수락|승인|동의|신청|제출|예약|\b(?:send(?:ing)?|submit(?:ting)?|share|sharing|forward(?:ing)?|upload(?:ing)?|call(?:ing)?|dial(?:l?ing)?|answer(?:ing)?|accept(?:ing)?|delet(?:e|ing)|remov(?:e|ing)|trash|discard(?:ing)?|eras(?:e|ing)|clear(?:ing)?|wip(?:e|ing)|reset(?:ting)?|pay(?:ing|ments?)?|buy(?:ing)?|purchas(?:e|ing)|order(?:ing)?|check(?:ing)? ?out|transfer(?:ring)?|withdraw(?:al|ing)?|deposit(?:ing)?|donat(?:e|ing)|(?:un)?subscrib(?:e|ing)|cancel (?:subscription|membership|booking|plan|order|reservation)|post(?:ing)?|publish(?:ing)?|(?:un)?install(?:ing)?|sign(?:ing)? ?(?:out|up)|log(?:ging)? ?out|block(?:ing)?|leav(?:e|ing)|join(?:ing)?|agree(?:ing)?|confirm(?:ing)?|reserv(?:e|ing))\b";

/// Whether what is pressed, the first of `nodes`, or something in it says that it is hard to take back.
pub fn risky(nodes: &[&Node]) -> Result<bool> {
    let first = nodes.first().ok_or(crate::py::raised::Raised::Python("IndexError"))?;
    let button = written(&first.class).ends_with("Button");
    // The yes of a box that asks: what it does stands above it, not on it.
    let answers = re!(r"(?i)(?:확인|계속|허용|진행|계속 ?진행)(?:하기|합니다)?|예|네|ok|okay|yes|allow|continue|proceed");
    let hard = re!(RISKY);
    for node in nodes {
        for word in words(node) {
            if (button || text::len_chars(word) <= SHORT)
                && (hard.search(word)?.is_some() || answers.fullmatch(text::strip(word))?.is_some())
            {
                return Ok(true);
            }
        }
        // an icon may say it only here
        let id = written(&node.resource_id).rsplit('/').next().unwrap_or_default();
        if hard.search(&re!(r"(?<=[a-z])(?=[A-Z])").sub(" ", id)?.replace('_', " "))?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// In one row or column, with no more than half of `at` between them.
pub fn near(at: Rect, to: Rect) -> bool {
    let across = to.0.saturating_sub(at.2).max(at.0.saturating_sub(to.2));
    let down = to.1.saturating_sub(at.3).max(at.1.saturating_sub(to.3));
    down < 0 && across <= at.2.saturating_sub(at.0).div_euclid(2) || across < 0 && down <= at.3.saturating_sub(at.1).div_euclid(2)
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Step {
    Look,
    Apps,
    Open { package: String },
    Tap { x: i64, y: i64 },
    Scroll { direction: Value },
    Key { key: Value },
    Text { text: Value },
}

/// One step, checked, with nothing in it that the step does not need.
pub fn step(given: &Map<String, Value>) -> Result<Step> {
    let what = match given.get("do").filter(|what| value::truthy(what)) {
        None => Some("look"),
        Some(what) => what.as_str(),
    };
    let said = |key: &str| value::said(given, key);
    let coordinate = |key: &str| {
        let at = value::number(given.get(key)?).filter(|at| (0.0..20000.0).contains(at))?;
        // below 20000, so the whole part fits
        i64::try_from(crate::py::num::trunc(at).ok()?).ok()
    };
    let one_of = |key: &str, those: &[&str]| given.get(key).filter(|v| v.as_str().is_some_and(|v| those.contains(&v))).cloned();
    let found = match what {
        Some("look") => Some(Step::Look),
        Some("apps") => Some(Step::Apps),
        Some("open") if re!(r"(?a)[A-Za-z]\w*(\.\w+)+").fullmatch(&said("package"))?.is_some() => {
            Some(Step::Open { package: said("package") })
        }
        Some("tap") => coordinate("x").zip(coordinate("y")).map(|(x, y)| Step::Tap { x, y }),
        Some("scroll") => one_of("direction", &["up", "down"]).map(|direction| Step::Scroll { direction }),
        Some("key") => {
            if matches!(given.get("key"), Some(Value::Array(_) | Value::Object(_))) {
                return Err(crate::py::raised::Raised::Python("TypeError"));
            }
            one_of("key", &["back", "home", "recents", "wake"]).map(|key| Step::Key { key })
        }
        // `input text` types no Korean
        Some("text") if re!(r"[ -~]{1,200}").fullmatch(&said("text"))?.is_some() => {
            given.get("text").cloned().map(|text| Step::Text { text })
        }
        _ => None,
    };
    found.ok_or_else(|| {
        refused("do는 look, apps, open(package), tap(x, y), scroll(direction: up, down), key(back, home, recents, wake), text(영문과 기호 200자까지) 가운데 하나다")
    })
}

/// The name of a phone as it goes into a command.
pub fn named(device: &str) -> Result<&str> {
    let near = !device.contains(':') || address(device).is_some();
    if re!(r"(?a)[A-Za-z0-9][\w.:-]{0,63}").fullmatch(device)?.is_none() || !near {
        return Err(refused(
            "device는 phone {}가 보여 준 이름이나, 사설망·루프백·테일넷의 ip:port다. 컴퓨터 이름에 port를 붙인 것은 localhost 말고는 쓸 수 없다",
        ));
    }
    Ok(device)
}

/// Whether this is a phone he has let every job at beforehand. The model is the phone's own word: it counts only where no
/// stranger can stand, on a cable or in his tailnet. What adb has found by itself on the network has no address for a name
/// (`adb-..._adb-tls-connect._tcp`).
pub fn standing(serial: &str, model: Option<&str>) -> bool {
    let cable = !serial.contains([':', '.']);
    let trusted = cable || address(serial).is_some_and(tailnet);
    trusted && model.is_some_and(|model| STANDING.contains(&model))
}

/// By the model adb tells: phones he has said no job is to ask him about (#382, his Velvet).
const STANDING: [&str; 1] = ["VELVET"];

fn tailnet(at: Ipv4Addr) -> bool {
    matches!(at.octets(), [100, 64..=127, ..])
}

/// The address of `ip:port` in his house or his tailnet; nothing for anything else, a name above all: what is typed into a phone,
/// and the name that is asked for, would leave the house.
fn address(device: &str) -> Option<Ipv4Addr> {
    let (host, port) = device.split_once(':')?;
    // this machine's own name for itself
    let at: Ipv4Addr = if host == "localhost" { Ipv4Addr::LOCALHOST } else { host.parse().ok()? };
    let port_fits =
        (1..=5).contains(&port.len()) && port.bytes().all(|digit| digit.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0);
    (port_fits && (at.is_private() || at.is_loopback() || tailnet(at))).then_some(at)
}

/// Every node of a screen, the outer before the inner, each with where those inside it end.
pub fn walk(screen: &[Node]) -> Vec<(&Node, usize)> {
    let mut out: Vec<(&Node, usize)> = Vec::new();
    // what is still to be added, and the place of the node it is in
    let mut open = vec![(screen.iter(), None::<usize>)];
    while let Some((rest, inside)) = open.last_mut() {
        if let Some(node) = rest.next() {
            open.push((node.children.iter(), Some(out.len())));
            out.push((node, 0));
        } else {
            let inside = *inside;
            open.pop();
            let end = out.len();
            if let Some(entry) = inside.and_then(|at| out.get_mut(at)) {
                entry.1 = end;
            }
        }
    }
    out
}

/// The words right beside a picture that is pressed, which name it: not those of another thing that takes a touch.
fn beside<'a>(nodes: &[(&'a Node, usize)], pressed: usize) -> Result<Vec<&'a Node>> {
    // A way out or about, which the title beside it does not name.
    let way = re!(
        r"(?i)back|navigate up|close|more(?: options)?|menu|open navigation drawer|search(?: \w+)?|뒤로(?: 가기)?|위로(?: 이동)?|닫기|(?:옵션 )?더보기|메뉴|검색"
    );
    let Some(&(node, end)) = nodes.get(pressed) else { return Ok(Vec::new()) };
    for (inner, _) in nodes.iter().take(end).skip(pressed) {
        if !written(&inner.text).is_empty() {
            return Ok(Vec::new());
        }
        for word in words(inner) {
            if way.fullmatch(text::strip(word))?.is_some() {
                return Ok(Vec::new());
            }
        }
    }
    let mut others = vec![false; nodes.len()];
    for (at, (other, ends)) in nodes.iter().enumerate() {
        if touched(other) && !(pressed..end).contains(&at) && !(at..*ends).contains(&pressed) {
            others.iter_mut().take(*ends).skip(at).for_each(|taken| *taken = true);
        }
    }
    let here = rect(node)?;
    let mut found = Vec::new();
    for ((other, _), taken) in nodes.iter().zip(others) {
        if !written(&other.text).is_empty() && !field(other) && !taken && near(here, rect(other)?) {
            found.push(*other);
        }
    }
    Ok(found)
}

/// What a step would touch, and whether he is to be asked.
#[derive(Debug, Default, Serialize)]
pub struct Touches {
    pub ask: bool,
    pub label: String,
    pub app: String,
    pub bounds: String,
    pub typed: Vec<String>,
    pub shows: Vec<String>,
}

/// `screen`: what stands on the phone, none when it could not be read. A swipe needs its size, so a caller refuses that one before.
pub fn judge(screen: Option<&[Node]>, one: &Step) -> Result<Touches> {
    let free = Touches::default();
    if !matches!(one, Step::Tap { .. } | Step::Scroll { .. } | Step::Text { .. }) {
        return Ok(free);
    }
    let Some(screen) = screen else { return Ok(Touches { ask: true, ..free }) };
    let nodes = walk(screen);
    let all = || nodes.iter().map(|(node, _)| *node);
    let app = line(all().next().map_or("", |node| written(&node.package)), 60);
    let mut seen = Touches { app, typed: typed(all())?, shows: lines(all())?, ..free };
    match one {
        Step::Scroll { .. } => {
            // Where a swipe may answer a call, in the app's name or in what stands there.
            let ringing = re!(
                r"(?i)incallui|telecom|\banswer\b|\baccept\b|\bdecline\b|incoming|swipe up|(?:전화|통화)(?:를)? 받|거절|수신 (?:전화|통화)|밀어서|밀면"
            );
            for word in std::iter::once(seen.app.as_str()).chain(all().flat_map(words)) {
                seen.ask = seen.ask || text::len_chars(word) <= SHORT && ringing.search(word)?.is_some();
            }
        }
        Step::Text { .. } => seen.ask = all().any(|node| yes(&node.password) && yes(&node.focused)),
        Step::Tap { x, y } => {
            let (x, y) = (i128::from(*x), i128::from(*y));
            // The smallest that takes a touch, and of equals the one drawn last, is what is pressed; else the smallest that stands there.
            let mut under = Vec::new();
            for (at, (node, _)) in nodes.iter().enumerate() {
                let (left, top, right, bottom) = rect(node)?;
                if (left..right).contains(&x) && (top..bottom).contains(&y) {
                    under.push((
                        !touched(node),
                        right.saturating_sub(left).saturating_mul(bottom.saturating_sub(top)),
                        std::cmp::Reverse(at),
                    ));
                }
            }
            let Some(&(_, _, std::cmp::Reverse(at))) = under.iter().min() else { return Ok(Touches { ask: true, ..seen }) };
            let Some(&(pressed, end)) = nodes.get(at) else { return Ok(seen) };
            let inside: Vec<&Node> = all().take(end).skip(at).collect();
            let mut said: Vec<&str> = inside.iter().flat_map(|node| words(node)).collect();
            let mut named = Vec::new();
            for node in beside(&nodes, at)? {
                if risky(&[node])? {
                    named.push(node);
                }
            }
            // a touch of a field only puts the cursor there, whatever it is called
            seen.ask = !field(pressed) && (said.is_empty() || !named.is_empty() || risky(&inside)?);
            said.extend(named.iter().flat_map(|node| words(node)));
            let mut label = shown(said.into_iter().map(|word| line(word, 40)))?;
            label.truncate(3);
            seen.label = label.join(" · ");
            seen.bounds = written(&pressed.bounds).to_owned();
        }
        Step::Look | Step::Apps | Step::Open { .. } | Step::Key { .. } => {}
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::{Node, Step, judge};

    /// The door cannot give Python a screen, so what `test_agent_box` holds is held here.
    #[test]
    fn a_picture_is_named_by_what_stands_beside_it() {
        let screen: Vec<Node> = serde_json::from_str(
            r#"[{"class":"FrameLayout","package":"com.example","bounds":"[0,0][1000,2000]","node":[
                {"text":"메시지 보내기","bounds":"[0,100][300,200]"},
                {"class":"ImageView","clickable":"true","bounds":"[320,100][420,200]"},
                {"text":"설정","clickable":"true","bounds":"[0,1000][300,1100]"},
                {"class":"EditText","text":"안녕","bounds":"[0,1900][900,2000]"}]}]"#,
        )
        .unwrap_or_default();
        let tap = |x, y| judge(Some(&screen), &Step::Tap { x, y }).ok().map(|seen| (seen.ask, seen.label));
        assert_eq!(tap(370, 150), Some((true, "메시지 보내기".to_owned())));
        assert_eq!(tap(10, 1050), Some((false, "설정".to_owned())));
        assert_eq!(tap(2000, 500), Some((true, String::new())));
        assert_eq!(judge(None, &Step::Tap { x: 1, y: 1 }).ok().map(|seen| seen.ask), Some(true));
    }
}
