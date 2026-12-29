//! Advisory evidence and search metadata. No video or network access.
use crate::editions::{self, Manifest, PICTURES, Window, voice};
use crate::music::names::{called, run_of, tokens};
use crate::py::{num, re::ReError, text};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

const FPS: f64 = 30.;
pub type Names = BTreeSet<String>;
#[derive(Debug)]
pub enum Error {
    Key,
    Stop,
    Search,
    Invalid,
    Pattern(ReError),
}
impl From<ReError> for Error {
    fn from(e: ReError) -> Self {
        Self::Pattern(e)
    }
}
impl From<editions::Error> for Error {
    fn from(e: editions::Error) -> Self {
        match e {
            editions::Error::Key => Self::Key,
            editions::Error::Value | editions::Error::Type | editions::Error::Base64(_) | editions::Error::Refused(_) => Self::Invalid,
        }
    }
}
impl Error {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Key => "KeyError",
            Self::Stop => "StopIteration",
            Self::Search => "OSError",
            Self::Invalid => "ValueError",
            Self::Pattern(_) => "PatternError",
        }
    }
}

/// What a search result is compared with.
#[derive(Deserialize)]
pub struct Song {
    title: String,
    artist: String,
    #[serde(deserialize_with = "Option::deserialize")]
    duration_ms: Option<f64>,
}
/// A window that may be unknown.
#[derive(Clone, Copy, Deserialize, Serialize, Default)]
struct Frames {
    #[serde(rename = "from", deserialize_with = "Option::deserialize")]
    lo: Option<i64>,
    #[serde(rename = "till", deserialize_with = "Option::deserialize")]
    hi: Option<i64>,
}
impl From<Option<Window>> for Frames {
    fn from(w: Option<Window>) -> Self {
        Self { lo: w.map(|w| w.from), hi: w.map(|w| w.till) }
    }
}
#[derive(Deserialize, Serialize)]
pub struct Finding {
    id: String,
    topic: String,
    #[serde(deserialize_with = "Option::deserialize")]
    look: Option<String>,
    rule: String,
    what: String,
    #[serde(deserialize_with = "Option::deserialize")]
    member: Option<String>,
    #[serde(flatten)]
    window: Frames,
    sources: Vec<String>,
}
#[derive(Deserialize, Default)]
pub struct Summary {
    #[serde(default)]
    gaps: Vec<Gap>,
    #[serde(default)]
    conflicts: Vec<Conflict>,
    #[serde(default)]
    blockers: Vec<Blocker>,
}
#[derive(Deserialize)]
struct Gap {
    member: String,
    filled: bool,
    why: String,
    #[serde(flatten)]
    window: Frames,
}
#[derive(Deserialize)]
struct Conflict {
    kind: String,
    members: Vec<String>,
    source: String,
    against: Option<String>,
    #[serde(flatten)]
    window: Frames,
}
#[derive(Deserialize)]
struct Blocker {
    scope: String,
    id: String,
    why: String,
    from: Option<i64>,
    till: Option<i64>,
}

pub fn findings(m: &Manifest, summary: &Summary) -> Result<Vec<Finding>, Error> {
    let mut out = Vec::new();
    let mut add = |topic: &str, look: Option<&str>, rule: &str, what: String, window, member: Option<&str>, sources: Vec<String>| {
        out.push(Finding {
            id: format!("F{}", out.len().saturating_add(1)),
            topic: topic.into(),
            look: look.map(str::to_owned),
            rule: rule.into(),
            what,
            window,
            member: member.map(str::to_owned),
            sources,
        });
    };
    let mut members: Vec<_> = m.roster.members.iter().map(|p| p.id.as_str()).collect();
    members.sort_by_key(|id| std::cmp::Reverse(id.chars().count()));
    for editions::Blocker { rule, what, time, .. } in editions::blockers(m)? {
        let mut window = Frames::from(time);
        let (topic, look) = match rule {
            "palette" => continue, // our own choice, no evidence tells it
            "roster" => ("members", "credits"),
            "no_dance" => ("members", "individual"),
            "roster_source" => ("sources", "credits"),
            "duration" => ("sources", "recording"),
            "ambiguous_name" => ("identity", "credits"),
            "weak_identity" | "uncertain_identity" => ("identity", "individual"),
            "unplaced_role" => ("facts", "recording"),
            "no_speaker" | "sung_instrumental" | "instrumental_source" => ("voice", "recording"),
            _ => match what.split(|c: char| c != '_' && !c.is_alphanumeric()).next().unwrap_or_default() {
                "dance" => ("dance", "wide"),
                "centre" => ("centre", "wide"),
                "camera" => ("camera", "broadcast"),
                role if role == "voice" || voice(role) => ("voice", "recording"),
                _ => return Err(Error::Key),
            },
        };
        let member = if matches!(rule, "no_dance" | "weak_identity" | "uncertain_identity") {
            let who = members
                .iter()
                .copied()
                .find(|id| what == *id || what.strip_prefix(id).is_some_and(|s| s.starts_with(": ")))
                .ok_or(Error::Stop)?;
            // The longest time on stage is where somebody is most easily recognised, the first of equal ones.
            let danced = m.roles.iter().map(|r| &r.role).filter(|r| r.role == "dance" && r.members.iter().any(|id| id == who));
            window = danced.map(|r| r.time).rev().max_by_key(|w| w.till.saturating_sub(w.from)).into();
            Some(who)
        } else {
            None
        };
        add(topic, Some(look), rule, what, window, member, Vec::new());
    }
    let mut told = BTreeSet::new();
    for g in summary.gaps.iter().filter(|g| !g.filled) {
        told.insert((g.member.as_str(), g.window.lo, g.window.hi));
        add("dance", Some("individual"), "not_measured", g.why.clone(), g.window, Some(&g.member), Vec::new());
    }
    for c in &summary.conflicts {
        add(
            if c.kind == "identity" { "identity" } else { "sources" },
            Some("wide"),
            &format!("conflict_{}", c.kind),
            c.members.join(", "),
            c.window,
            None,
            std::iter::once(&c.source).chain(c.against.iter()).filter(|s| !s.is_empty()).cloned().collect(),
        );
    }
    for b in &summary.blockers {
        // A missing local file has no frame range, unlike a recovery blocker.
        let window = Frames { lo: b.from, hi: b.till };
        if b.scope == "member" {
            if !told.contains(&(b.id.as_str(), b.from, b.till)) {
                add("dance", Some("individual"), "not_measured", b.why.clone(), window, Some(&b.id), Vec::new());
            }
        } else {
            let (topic, look) = if b.scope == "camera" { ("camera", Some("broadcast")) } else { ("sources", None) };
            add(
                topic,
                look,
                &format!("unusable_{}", b.scope),
                b.why.clone(),
                window,
                None,
                (!b.id.is_empty()).then(|| b.id.clone()).into_iter().collect(),
            );
        }
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct Shot<'a> {
    look: &'a str,
    member: Option<&'a str>,
    #[serde(flatten)]
    window: Frames,
    findings: Vec<&'a str>,
    #[serde(rename = "in")]
    clips: Vec<Clip<'a>>,
}
#[derive(Serialize)]
struct Clip<'a> {
    source: &'a str,
    from: f64,
    till: f64,
}
fn round2(x: f64) -> f64 {
    num::round_to(x, 2).unwrap_or(x)
}
pub fn shots<'a>(m: &'a Manifest, findings: &'a [Finding]) -> Result<Vec<Shot<'a>>, Error> {
    let mut out: Vec<Shot<'a>> = Vec::new();
    let mut previous = BTreeMap::<_, usize>::new();
    let mut rows: Vec<_> = findings.iter().filter_map(|f| Some((f.look.as_deref().filter(|s| !s.is_empty())?, f))).collect();
    rows.sort_by_key(|(_, f)| f.window.lo.unwrap_or(-1));
    for (look, f) in rows {
        let member = f.member.as_deref();
        let key = (look, member, f.window.lo.is_none());
        if let Some(shot) = previous
            .get(&key)
            .and_then(|&i| out.get_mut(i))
            .filter(|shot| f.window.lo.is_none_or(|lo| shot.window.hi.is_some_and(|hi| lo <= hi.saturating_add(30))))
        {
            shot.findings.push(&f.id);
            if f.window.lo.is_some() {
                shot.window.hi = shot.window.hi.max(f.window.hi);
            }
        } else {
            previous.insert(key, out.len());
            out.push(Shot { look, member, window: f.window, findings: vec![&f.id], clips: Vec::new() });
        }
    }
    for shot in &mut out {
        let Some(lo) = shot.window.lo else {
            continue;
        };
        for s in &m.evidence.sources {
            let fits = if let Some(who) = shot.member.filter(|s| !s.is_empty()) {
                m.roster.members.iter().find(|p| p.id == who).is_some_and(|p| p.seen.iter().any(|v| v.source == s.id))
            } else {
                s.kind == shot.look
            };
            let Some(offset) = s.offset.filter(|_| {
                fits && s.status != "rejected"
                    && (!PICTURES.contains(&s.kind.as_str()) || s.performance.as_ref() == Some(&m.evidence.edition))
            }) else {
                continue;
            };
            let hi = shot.window.hi.ok_or(Error::Invalid)?;
            let (lo, hi) = s.span.map_or((lo, hi), |there| (lo.max(there.from), hi.min(there.till)));
            if lo < hi {
                shot.clips.push(Clip { source: &s.id, from: round2(lo as f64 / FPS + offset), till: round2(hi as f64 / FPS + offset) });
            }
        }
    }
    Ok(out)
}
#[derive(Serialize)]
pub struct Apart<'a> {
    from: i64,
    till: i64,
    voice: BTreeMap<&'a str, BTreeSet<&'a str>>,
    centre: BTreeSet<&'a str>,
    camera: BTreeSet<&'a str>,
}
pub type Seconds<'a> = BTreeMap<&'a str, BTreeMap<&'a str, f64>>;
pub fn parts(m: &Manifest) -> Result<(Seconds<'_>, Vec<Apart<'_>>), Error> {
    let mut seconds: Seconds<'_> = m.roster.members.iter().map(|p| (p.id.as_str(), BTreeMap::new())).collect();
    let boundaries: BTreeSet<_> = m.roles.iter().flat_map(|r| [r.role.time.from, r.role.time.till]).collect();
    let mut apart: Vec<Apart<'_>> = Vec::new();
    for (&lo, &hi) in boundaries.iter().zip(boundaries.iter().skip(1)) {
        let mut now = BTreeMap::<&str, BTreeSet<&str>>::new();
        for r in m.roles.iter().map(|r| &r.role).filter(|r| r.time.from <= lo && hi <= r.time.till) {
            now.entry(&r.role).or_default().extend(r.members.iter().map(String::as_str));
        }
        for (&role, members) in &now {
            for who in members {
                *seconds.get_mut(who).ok_or(Error::Key)?.entry(role).or_default() += hi.saturating_sub(lo) as f64 / FPS;
            }
        }
        let centre = now.remove("centre").unwrap_or_default();
        let camera = now.remove("camera").unwrap_or_default();
        now.retain(|role, members| voice(role) && !members.is_empty());
        let singers: BTreeSet<_> = now.values().flatten().copied().collect();
        if singers.is_empty() || !(!centre.is_empty() && singers != centre || !camera.is_empty() && !singers.is_subset(&camera)) {
            continue;
        }
        if let Some(last) = apart.last_mut().filter(|r| r.till == lo && r.voice == now && r.centre == centre && r.camera == camera) {
            last.till = hi;
        } else {
            apart.push(Apart { from: lo, till: hi, voice: now, centre, camera });
        }
    }
    for roles in seconds.values_mut() {
        for s in roles.values_mut() {
            *s = round2(*s);
        }
    }
    Ok((seconds, apart))
}

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}
fn matches(re: &Option<Regex>, s: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(s))
}
pub fn line(s: &str, most: i64) -> String {
    let cleaned = s.split(|c| text::is_space(c) || matches!(c,'\x00'..='\x1f'|'\u{7f}'..='\u{9f}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}')).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    text::slice_chars(&cleaned, None, Some(most))
}
pub fn without(mut tokens: Vec<String>, names: &Names) -> Vec<String> {
    if !names.is_empty() {
        while let Some(range) = run_of(&tokens, names) {
            drop(tokens.drain(range));
        }
    }
    tokens
}
static STAGES: LazyLock<Vec<(&str, crate::py::re::Re)>> = LazyLock::new(|| {
    include_str!("premium_scout/stages.tsv")
        .lines()
        .filter_map(|s| s.split_once('\t'))
        .filter_map(|(name, r)| Some((name, crate::py::re::Re::new(r, Default::default()).ok()?)))
        .collect()
});
static DATE: LazyLock<Option<crate::py::re::Re>> = LazyLock::new(|| {
    crate::py::re::Re::new(r"(?<!\d)(?:20)?([12]\d)( ?)(0[1-9]|1[0-2])\2(0[1-9]|[12]\d|3[01])(?!\d)", Default::default()).ok()
});
pub fn stated(s: &str) -> (Names, Names) {
    let dates = DATE
        .as_ref()
        .and_then(|re| re.finditer(s).ok())
        .into_iter()
        .flatten()
        .filter_map(|m| Some(format!("{}{}{}", m.group(1)?, m.group(3)?, m.group(4)?)))
        .collect();
    (dates, STAGES.iter().filter(|(_, r)| r.search(s).is_ok_and(|m| m.is_some())).map(|(name, _)| (*name).into()).collect())
}
pub fn differ<T: Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> bool {
    !a.is_empty() && !b.is_empty() && a.is_disjoint(b)
}
pub fn asks(m: &Manifest, dates: &Names, stages: &Names) -> Result<Vec<String>, Error> {
    let plain = |s: &str| tokens(s).map(|words| words.join(" ").chars().take(60).collect::<String>());
    let (song, artist) = (plain(&m.recording.title)?, plain(&m.recording.artist)?);
    let members = m.roster.members.iter().map(|p| plain(&p.stage_name)).collect::<Result<Vec<_>, _>>()?;
    let when = stages.iter().chain(dates).map(String::as_str).collect::<Vec<_>>().join(" ");
    let mut seen = Names::new();
    Ok(["무대 stage official", "전체 풀캠 full cam", "직캠 fancam"]
        .into_iter()
        .map(|end| format!("{artist} {song} {when} {end}"))
        .chain(members.iter().map(|who| format!("{artist} {who} {song} {when} 직캠 fancam")))
        .map(|q| text::split(&q).join(" "))
        .filter(|q| seen.insert(q.clone()))
        .take(16)
        .collect())
}

#[derive(Deserialize, Serialize)]
pub struct Entry {
    id: String,
    title: String,
    channel: String,
    #[serde(default)]
    channel_id: String,
    seconds: i64,
    views: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    published: Option<String>,
    verified: bool,
}
#[derive(Serialize)]
pub struct Candidate<'a> {
    id: &'a str,
    #[serde(rename = "where")]
    location: String,
    status: &'static str,
    #[serde(rename = "type")]
    kind: Option<&'static str>,
    title: &'a str,
    channel: &'a str,
    seconds: i64,
    views: i64,
    published: Option<&'a str>,
    official: bool,
    members: Vec<&'a str>,
    dates: Names,
    stages: Names,
    matches: Vec<&'static str>,
    doubts: Vec<String>,
    may_copy: Option<&'a str>,
    same_channel: Vec<&'a str>,
}
static EDITED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\bm v\b|교차|편집|\bstage ?mix\b|\bfan ?(?:made|edit)\b|\bedit(?:ed)?\b|\bfmv\b|원곡|\boriginal(?:ly)? by\b")
});
static NOISE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(include_str!("premium_scout/noise.regex").trim_end()));
static WIDE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"full ?cam|풀 ?캠|전체|\bwide\b|full ?shot|풀 ?샷|\bpractice\b|안무 ?(?:영상|연습)"));
static ONE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"직캠|fan ?cam|\bfocus\b|포커스|단독 ?샷|face ?cam|페이스 ?캠|세로 ?캠"));
static OFFICIAL: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"hybelabels|jyp|smtown|yg|starship|1thek|mnet|m2|kbs|sbs|mbc"));
pub fn candidate<'a, 'names>(
    e: &'a Entry,
    song: &Song,
    names: impl IntoIterator<Item = (&'a str, &'names Names)>,
    dates: &Names,
    stages: &Names,
) -> Result<Option<Candidate<'a>>, Error> {
    let long = song.duration_ms.unwrap_or_default() / 1000.;
    let singer = called(&song.artist)?;
    let song = called(&song.title)?;
    let said = tokens(&e.title)?;
    if run_of(&said, &song).is_none() || run_of(&said, &singer).is_none() && run_of(&tokens(&e.channel)?, &singer).is_none() {
        return Ok(None);
    }
    let rest = without(without(said, &singer), &song);
    let words = rest.join(" ");
    let length = e.seconds as f64;
    if matches(&EDITED, &words) || matches(&NOISE, &words) || !(20. ..=420_f64.max(1.6 * long)).contains(&length) {
        return Ok(None);
    }
    let (on, at) = stated(&words);
    if differ(&on, dates) || differ(&at, stages) {
        return Ok(None);
    }
    let members: Vec<_> = names.into_iter().filter_map(|(who, called)| run_of(&rest, called).map(|_| who)).collect();
    let official = e.verified && {
        let channel = text::lower(&e.channel.chars().filter(|c| c.is_alphanumeric()).collect::<String>());
        let title = text::lower(&e.title);
        !title.contains("cover") && !title.contains("커버") && (singer.iter().any(|n| channel.contains(n)) || matches(&OFFICIAL, &channel))
    };
    let wide = matches(&WIDE, &words);
    let kind = if !members.is_empty() || matches(&ONE, &words) && !wide {
        Some("individual")
    } else if wide {
        Some("wide")
    } else if !at.is_empty() || official {
        Some("broadcast")
    } else {
        None
    };
    let (same_date, same_stage) = (!on.is_disjoint(dates), !at.is_disjoint(stages));
    let matches = [(same_date, "date"), (same_stage, "stage")].into_iter().filter_map(|(same, n)| same.then_some(n)).collect::<Vec<_>>();
    let mut doubts = Vec::new();
    if matches.is_empty() {
        doubts.push("its title does not name this performance".into());
    } else if !dates.is_empty() && !same_date {
        doubts.push("its title names no date".into());
    }
    if !official {
        doubts.push("not known to be an official channel".into());
    }
    if kind.is_none() {
        doubts.push("its title does not tell what it shows".into());
    }
    if kind == Some("individual") && members.len() != 1 {
        doubts.push(format!("its title names {} members", members.len()));
    }
    if long != 0. && length < 0.45 * long {
        doubts.push("only a part of the song".into());
    }
    Ok(Some(Candidate {
        id: &e.id,
        location: format!("https://www.youtube.com/watch?v={}", e.id),
        status: "discovered",
        kind,
        title: &e.title,
        channel: &e.channel,
        seconds: e.seconds,
        views: e.views,
        published: e.published.as_deref(),
        official,
        members,
        dates: on,
        stages: at,
        matches,
        doubts,
        may_copy: None,
        same_channel: Vec::new(),
    }))
}

pub fn discover<'a>(m: &'a Manifest, lists: &'a [Option<Vec<Entry>>]) -> Result<Vec<Candidate<'a>>, Error> {
    if lists.iter().all(Option::is_none) {
        return Err(Error::Search);
    }
    let (dates, stages) = stated(&tokens(&m.evidence.edition)?.join(" "));
    let mut names = Vec::new();
    for p in &m.roster.members {
        let mut own = Names::new();
        for name in [&p.stage_name, &p.local_name].into_iter().chain(&p.aliases) {
            own.extend(called(name)?);
        }
        names.push((p.id.as_str(), own));
    }
    let kept = m.evidence.sources.iter().flat_map(|s| [s.location.as_str(), &s.origin]).collect::<Vec<_>>().join(" ");
    let song =
        Song { title: m.recording.title.clone(), artist: m.recording.artist.clone(), duration_ms: m.duration_ms().map(|ms| ms as f64) };
    let mut ids = BTreeSet::new();
    let mut seen = Vec::new();
    let rows = lists.iter().filter_map(Option::as_ref).map(Vec::len).max().unwrap_or_default();
    for i in 0..rows {
        for e in lists.iter().filter_map(|l| l.as_ref()?.get(i)) {
            if ids.insert(&e.id)
                && let Some(row) = candidate(e, &song, names.iter().map(|(who, own)| (*who, own)), &dates, &stages)?
            {
                seen.push((row, e.channel_id.as_str(), kept.contains(&e.id)));
            }
        }
    }
    seen.sort_by_key(|(r, _, known)| (!known, !r.official, std::cmp::Reverse(r.matches.len()), std::cmp::Reverse(r.views)));
    for i in 0..seen.len() {
        let Some((r, channel, _)) = seen.get(i) else {
            continue;
        };
        let same_channel = seen.iter().enumerate().filter_map(|(j, (other, c, _))| (i != j && c == channel).then_some(other.id)).collect();
        let copy = seen
            .iter()
            .take(i)
            .find(|(other, c, _)| {
                c != channel
                    && other.kind == r.kind
                    && other.members == r.members
                    && other.seconds.abs_diff(r.seconds) <= 1
                    && !differ(&other.dates, &r.dates)
                    && !differ(&other.stages, &r.stages)
            })
            .map(|(other, _, _)| other.may_copy.unwrap_or(other.id));
        if let Some((r, _, _)) = seen.get_mut(i) {
            r.same_channel = same_channel;
            r.may_copy = copy;
            if copy.is_some() {
                r.doubts.push("may be a copy".into());
            }
        }
    }
    Ok(seen.into_iter().filter_map(|(r, _, known)| (!known).then_some(r)).collect())
}

#[derive(Deserialize)]
struct Run {
    text: String,
    #[serde(default, rename = "navigationEndpoint")]
    endpoint: Option<Endpoint>,
}
#[derive(Deserialize)]
struct Endpoint {
    #[serde(rename = "browseEndpoint")]
    browse: Option<Browse>,
}
#[derive(Deserialize)]
struct Browse {
    #[serde(rename = "browseId")]
    id: Option<String>,
}
#[derive(Deserialize)]
struct Runs {
    runs: Vec<Run>,
}
#[derive(Deserialize)]
struct Simple {
    #[serde(rename = "simpleText")]
    text: Option<String>,
}
#[derive(Deserialize)]
struct Badge {
    #[serde(rename = "metadataBadgeRenderer")]
    renderer: Option<BadgeStyle>,
}
#[derive(Deserialize)]
struct BadgeStyle {
    style: Option<String>,
}
#[derive(Deserialize)]
pub struct Renderer {
    #[serde(rename = "videoId")]
    id: String,
    title: Runs,
    #[serde(rename = "ownerText")]
    owner: Runs,
    #[serde(rename = "lengthText")]
    length: Simple,
    #[serde(rename = "viewCountText")]
    views: Option<Simple>,
    #[serde(rename = "publishedTimeText")]
    published: Option<Simple>,
    #[serde(rename = "ownerBadges")]
    badges: Option<Vec<Badge>>,
}
fn entry(r: Renderer) -> Option<Entry> {
    if r.id.len() != 11 || !r.id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) {
        return None;
    }
    let owner = r.owner.runs.into_iter().next()?;
    let seconds =
        r.length.text?.split(':').try_fold(0_i64, |n, s| n.checked_mul(60)?.checked_add(i64::try_from(num::int_of(s).ok()?).ok()?))?;
    let views = r.views.and_then(|s| s.text).map_or(Some(0), |s| {
        let digits: String = s.chars().filter_map(text::decimal_digit).filter_map(|n| char::from_digit(n, 10)).collect();
        if digits.is_empty() { Some(0) } else { digits.parse().ok() }
    })?;
    let channel_id = owner.endpoint.and_then(|e| e.browse?.id).filter(|s| !s.is_empty()).unwrap_or_else(|| owner.text.clone());
    let verified = r.badges.into_iter().flatten().any(|b| b.renderer.and_then(|r| r.style).is_some_and(|s| s.contains("VERIFIED")));
    Some(Entry {
        id: r.id,
        title: line(&r.title.runs.into_iter().map(|r| r.text).collect::<String>(), 200),
        channel: line(&owner.text, 100),
        channel_id,
        seconds,
        views,
        published: r.published.and_then(|p| p.text),
        verified,
    })
}
pub fn search(response: Option<Vec<Renderer>>) -> Option<Vec<Entry>> {
    response.map(|rows| rows.into_iter().filter_map(entry).take(20).collect())
}

/// The operator can offer pictures only for these sources. A discovered source is not yet analysed.
pub fn pictures(m: &Manifest) -> impl Iterator<Item = &str> {
    m.evidence.sources.iter().filter(|s| s.status != "rejected" && PICTURES.contains(&s.kind.as_str())).map(|s| s.id.as_str())
}

/// Only the date and stage of an edition are public search terms.
pub fn questions(m: &Manifest) -> Result<Vec<String>, Error> {
    let (dates, stages) = stated(&tokens(&m.evidence.edition)?.join(" "));
    asks(m, &dates, &stages)
}

/// Ignore malformed and live broadcasts independently, not the whole search.
pub fn entries(page: &Value) -> Vec<Entry> {
    crate::lookup::videos_in(page).into_iter().filter_map(|v| entry(Renderer::deserialize(v).ok()?)).take(20).collect()
}

pub const MODEL: &str = "dmvm-flash";
const ASKED: usize = 60;
const SAID: usize = 12;
const LOOKS: [&str; 5] = ["wide", "broadcast", "individual", "recording", "credits"];
static ROW: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?m)^\W*(F\d+)\s*\|\s*(\w+)\s*\|([^|\n]*)\|(.+)$"));
static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[\p{L}\p{N}_]+"));
static LINK: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?i)https?:|www\."));

/// Findings are computed before asking. An answer can only refer to the numbered subset shown to the model.
pub struct Proposal<'a> {
    m: &'a Manifest,
    findings: Vec<Finding>,
    roles: Seconds<'a>,
    apart: Vec<Apart<'a>>,
}

fn seconds(frame: i64) -> f64 {
    let s = frame as f64 / FPS;
    num::round_to(s, 1).unwrap_or(s)
}

impl<'a> Proposal<'a> {
    pub fn new(m: &'a Manifest, summary: &Summary) -> Result<Self, Error> {
        let findings = findings(m, summary)?;
        let (roles, apart) = parts(m)?;
        Ok(Self { m, findings, roles, apart })
    }

    /// Project the checked manifest into data, never sending locations, origins or raw source IDs as the source table.
    pub fn prompt(&self, notes: impl Iterator<Item = &'a str>) -> Option<String> {
        if self.findings.is_empty() {
            return None;
        }
        let m = self.m;
        let mut numbers = BTreeMap::new();
        let sources: Vec<_> = m.evidence.sources.iter().enumerate().map(|(i, s)| {
            let id = format!("S{}", i.saturating_add(1));
            let source = json!({"id": id, "type": s.kind, "status": s.status, "this_performance": s.performance.as_ref() == Some(&m.evidence.edition)});
            numbers.insert(s.id.as_str(), id);
            source
        }).collect();
        let members: Vec<_> = m.roster.members.iter().map(|p| json!({"id": line(&p.id, 60), "name": line(&p.stage_name, 60)})).collect();
        let findings: Vec<_> = self
            .findings
            .iter()
            .take(ASKED)
            .map(|f| {
                let cited: Vec<_> = f.sources.iter().filter_map(|s| numbers.get(s.as_str())).collect();
                let mut row =
                    json!({"id": f.id, "topic": f.topic, "rule": f.rule, "what": line(&f.what, 200), "member": f.member, "sources": cited});
                if let Some(row) = row.as_object_mut() {
                    for (key, frame) in [("from", f.window.lo), ("till", f.window.hi)] {
                        if let Some(frame) = frame {
                            row.insert(key.to_owned(), json!(seconds(frame)));
                        }
                    }
                }
                row
            })
            .collect();
        let apart: Vec<_> = self
            .apart
            .iter()
            .take(40)
            .map(|a| {
                json!({"voice": a.voice, "centre": a.centre, "camera": a.camera,
            "from": seconds(a.from), "till": seconds(a.till)})
            })
            .collect();
        let notes: Vec<_> = notes.take(20).map(|note| line(note, 200)).collect();
        Some(num::json_dumps(
            &json!({"song": line(&m.recording.title, 100), "artist": line(&m.recording.artist, 100), "members": members,
            "sources": sources, "findings": findings, "voice_elsewhere": apart, "notes": notes}),
            false,
            false,
            false,
        ))
    }

    fn suggestions(&self, said: &str) -> Result<Vec<Value>, Error> {
        let mut out = Vec::new();
        if said.is_empty() {
            return Ok(out);
        }
        let row = ROW.as_ref().ok_or(Error::Invalid)?;
        let word = WORD.as_ref().ok_or(Error::Invalid)?;
        let link = LINK.as_ref().ok_or(Error::Invalid)?;
        let mut taken = BTreeSet::new();
        for captures in row.captures_iter(said) {
            let (_, [id, look, cited, why]) = captures.extract();
            let Some(f) = self.findings.iter().take(ASKED).find(|f| f.id == id) else { continue };
            let look = text::lower(look);
            let why = line(why, 200);
            if taken.contains(id) || !LOOKS.contains(&look.as_str()) || why.is_empty() || link.is_match(&why) {
                continue;
            }
            let mut cited: Vec<_> = word.find_iter(cited).map(|w| w.as_str()).collect();
            if matches!(cited.as_slice(), [only] if only.eq_ignore_ascii_case("none")) {
                cited.clear();
            }
            let mut seen = BTreeSet::new();
            let Some(sources) = cited
                .into_iter()
                .filter(|s| seen.insert(*s))
                .map(|s| {
                    let number = s.strip_prefix('S')?;
                    if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    let i = number.parse::<usize>().ok()?.checked_sub(1)?;
                    Some(self.m.evidence.sources.get(i)?.id.as_str())
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            taken.insert(id);
            out.push(json!({"finding": id, "look": look, "member": f.member, "from": f.window.lo, "till": f.window.hi,
                "sources": sources, "why": why, "certainty": "uncertain"}));
            if out.len() == SAID {
                break;
            }
        }
        Ok(out)
    }

    pub fn finish(self, said: &str) -> Result<Value, Error> {
        let mut topics = BTreeMap::<&str, Vec<&str>>::new();
        for finding in &self.findings {
            topics.entry(&finding.topic).or_default().push(&finding.id);
        }
        let (recording, edition) = self.m.key();
        let answered = !self.findings.is_empty() && !said.is_empty();
        let suggestions = if answered { self.suggestions(said)? } else { Vec::new() };
        Ok(json!({"advisory": true, "recording": recording, "edition": edition, "findings": self.findings, "topics": topics,
            "roles": self.roles, "apart": self.apart, "shots": shots(self.m, &self.findings)?, "suggestions": suggestions,
            "model": answered.then_some(MODEL), "asked": if answered { self.findings.len().min(ASKED) } else { 0 }}))
    }
}
