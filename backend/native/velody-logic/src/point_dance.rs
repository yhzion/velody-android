//! The choreography rules of `backend/stage/point_dance.py`: the names a song goes by, the videos that name its dance, and the
//! parts of it that are the point. The searches, the files, the videos and the models are the caller's.

pub mod moves;

use crate::music::names::{called, run_of, scripts, tokens};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text, value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::sync::LazyLock;

const LIKE: f64 = 0.2; // two dancers who move that much alike and no further apart are in time with one song
const LATE_MS: f64 = 125.0;
const HOOK_S: f64 = 26.0; // of a hook that are watched before she knows it; the rest of the dance follows
/// It has the name of a song, and is not that song.
const ANOTHER: &str = r"remix|리믹스|\bcover(?:ed)?\b|커버|mash ?up|매시업|medley|메들리|\bsped\b|\bslowed\b|nightcore";

struct Patterns {
    id_sign: Re,
    extra: Re,
    another: Re,
    about: Re,
    worse: Re,
    better: Vec<(Re, f64)>,
    danced: Re,
    cover_by: Re,
    cover: Re,
    labels: Re,
    bracket: Re,
    signs: Re,
    together: Re,
}

static PATTERNS: LazyLock<Result<Patterns, ReError>> = LazyLock::new(|| {
    let plain = |pattern| Re::new(pattern, Flags::EMPTY);
    let insensitive = |pattern| Re::new(pattern, Flags::IGNORECASE);
    Ok(Patterns {
        id_sign: plain(r"[^\w-]")?,
        extra: Re::new(
            &format!(r"[(\[](?![^)\]]*(?:{ANOTHER})).*?[)\]]|\b(?:feat|ft)\b.*|\b(?:official|mv|m/v|audio|lyrics?)\b"),
            Flags::IGNORECASE,
        )?,
        another: insensitive(ANOTHER)?,
        about: insensitive(
            r"[(\[][^)\]]*\b(?:official|audio|video|m/?v|lyrics?|ver|version|practice|performance|live|prod|from)\b[^)\]]*[)\]]|[(\[]?\b(?:feat|ft)\b.*",
        )?,
        worse: insensitive(
            r"reaction|리액션|slowed|느리게|random (?:play )?dance|랜덤|playlist|모음|compilation|lyrics?\b|가사|karaoke|노래방|teaser|티저|remix|behind|비하인드|making|메이킹|explain|how to|배우기|배워|강좌|tutorial|튜토리얼|\bMV\b|M/V|music video|official video|mash ?up|\bAI\b|3D|roblox|zumba|just dance|줌바|다이어트|fitness|instrumental|sped|nightcore|medley|메들리|parody|audio only|kids|키즈|line dance|라인댄스|beginner|easy",
        )?,
        better: [
            (r"1인|solo ver|혼자|한 ?명", 2.6),
            (r"mirror|거울", 1.4),
            (r"fix(?:ed)?\b|고정", 1.6),
            (r"dance practice|안무 ?(?:연습|영상)|choreography (?:video|practice)", 1.5),
            (r"dance cover|커버 ?댄스|댄스 ?커버|cover dance|안무", 1.0),
            (r"직캠|fancam|focus|포커스|단독샷|full ?cam|풀캠", 1.2),
            (r"\bin public\b|챌린지|challenge", -0.6),
            (r"\b(?:4k|60fps)\b", 0.2),
        ]
        .into_iter()
        .map(|(pattern, worth)| Ok((insensitive(pattern)?, worth)))
        .collect::<Result<_, ReError>>()?,
        danced: insensitive(
            r"dance (?:practice|cover|ver)|cover dance|안무|커버 ?댄스|댄스 ?커버|choreograph|직캠|fancam|full ?cam|풀캠|1인|mirror|거울|performance video",
        )?,
        cover_by: insensitive(r"\bcover(?:ed)? by\b.*")?,
        cover: insensitive(r"cover|커버")?,
        labels: plain(r"hybelabels|jyp|smtown|yg|starship|1thek|mnet|m2|kbs|sbs|mbc")?,
        bracket: plain(r"[(\[].*?[)\]]")?,
        signs: plain(r"[\W_]+")?,
        together: plain(r"\s*[,&]\s*")?,
    })
});

fn patterns() -> Result<&'static Patterns, ReError> {
    PATTERNS.as_ref().map_err(Clone::clone)
}

fn hit(pattern: &Re, words: &str) -> Result<bool, ReError> {
    Ok(pattern.search(words)?.is_some())
}

/// `words` without signs, in small letters.
fn tight(p: &Patterns, words: &str) -> Result<String, ReError> {
    Ok(text::lower(&p.signs.sub("", words)?))
}

/// The file a dance is kept in: the recording id, signs replaced.
pub fn file_name(track_id: &str) -> Result<String, ReError> {
    Ok(format!("{}.jsonl", patterns()?.id_sign.sub("_", track_id)?))
}

/// A song by whatever name: without brackets, `feat.` and signs. A remix or a cover keeps the brackets that say so.
pub fn name(title: &str, artist: &str) -> Result<(String, String), ReError> {
    let p = patterns()?;
    Ok((tight(p, &p.extra.sub(" ", title)?)?, tight(p, artist)?))
}

/// Whether the title of a video calls one thing by both of these names: they share one, or are written in different scripts,
/// 뉴진스 and `NewJeans`. Two names in one script are two songs, or one who sings and one who dances.
#[must_use]
pub fn stands(
    names: &BTreeSet<String>,
    others: &BTreeSet<String>,
    script: &BTreeSet<&str>,
    other: &BTreeSet<&str>,
    said: &[String],
) -> bool {
    let shown = |names| run_of(said, names).is_some();
    if !names.is_disjoint(others) {
        return shown(names);
    }
    !script.is_empty() && !other.is_empty() && script.is_disjoint(other) && shown(names) && shown(others)
}

/// The first line of a kept dance: the song it is of, and the video it was read from.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Head {
    pub song: Named,
    pub source: Named,
}

#[derive(Default, Deserialize)]
pub struct Named {
    pub title: Option<String>,
    pub artist: Option<String>,
}

/// Whether the video of a kept dance names this song, too: the chart says 뉴진스 where he has played `NewJeans`.
pub fn also_called(title: &str, artist: &str, head: &Head) -> Result<bool, ReError> {
    let p = patterns()?;
    let of = |name: &Option<String>| name.clone().unwrap_or_default();
    let said = tokens(&p.cover_by.sub("", &of(&head.source.title))?)?;
    let (theirs, singer) = (of(&head.song.title), of(&head.song.artist));
    if hit(&p.another, &format!("{title} {theirs}"))? {
        return Ok(false);
    }
    let song = |title: &str| {
        let bare = p.about.sub("", title)?;
        called(if bare.is_empty() { title } else { &bare })
    };
    let sung = |artist: &str| {
        let mut names = called(artist)?;
        for one in p.together.split(artist)?.into_iter().flatten() {
            names.extend(called(&one)?);
        }
        Ok::<_, ReError>(names)
    };
    Ok(stands(&sung(artist)?, &sung(&singer)?, &scripts(artist), &scripts(&singer), &said)
        && stands(&song(title)?, &song(&theirs)?, &scripts(title), &scripts(&theirs), &said))
}

/// What is noted of a song that was not learned.
pub struct Failure {
    pub title: String,
    pub artist: String,
    pub why: String,
    /// When it is worth another try.
    pub again: f64,
}

/// The notes, by recording id, that say a song is not worth another try now: those still due of this recording or this name.
pub fn failed<'a>(
    notes: &'a [(String, Failure)],
    id: &str,
    title: &str,
    artist: &str,
    now: f64,
) -> Result<Vec<&'a (String, Failure)>, ReError> {
    let want = name(title, artist)?;
    let mut due = Vec::new();
    for note in notes {
        let (of, failure) = note;
        if failure.again > now && (of == id || name(&failure.title, &failure.artist)? == want) {
            due.push(note);
        }
    }
    Ok(due)
}

/// What the video search says of one video.
#[derive(Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: Option<String>,
    pub channel: Option<String>,
    pub duration: Option<f64>,
    pub view_count: Option<i64>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub seconds: f64,
    pub worth: f64,
    /// The second of the video at which the song begins.
    pub offset: f64,
    #[serde(rename = "match")]
    pub match_: f64,
    /// The seconds of the song that it has.
    pub spans: Vec<(f64, f64)>,
    pub views: i64,
    /// Milliseconds by which its sound parts from the song.
    pub drift: f64,
    /// The share of the places at which the very waves of the song were found.
    pub waves: f64,
    pub mirrored: bool,
    /// What the survey of its pictures says, what that is worth from 0 to 100, and what the judge says.
    pub seen: Map<String, Value>,
    pub points: f64,
    pub said: Map<String, Value>,
}

fn popularity(views: i64) -> f64 {
    (views as f64 + 1.0).log10() / 5.0
}

/// Whether Python reckons the worth of a video with so many views in numpy's numbers: `np.log10` makes it one unless the views
/// are so many that 1.5 takes its place.
#[must_use]
pub fn numpy_worth(views: i64) -> bool {
    popularity(views) < 1.5
}

/// The videos that name a dance, the most promising first. Titles alone tell.
pub fn rank(entries: &[Entry], title: &str, artist: &str, seconds: f64) -> Result<Vec<Video>, ReError> {
    let p = patterns()?;
    let singers = called(artist)?;
    let mut sung = tokens(&p.bracket.sub("", title)?)?;
    if sung.is_empty() {
        sung = tokens(title)?;
    }
    let mut out: Vec<Video> = Vec::new();
    for (place, entry) in entries.iter().enumerate() {
        let name = entry.title.as_deref().unwrap_or_default();
        let long = entry.duration.unwrap_or(0.0);
        let bare = tight(p, name)?;
        if out.iter().any(|video| video.id == entry.id)
            || !(20.0..=420.0_f64.max(seconds * 1.6)).contains(&long)
            || !sung.iter().all(|token| bare.contains(token.as_str()))
        {
            continue;
        }
        let mut better = Vec::new();
        for (pattern, worth) in &p.better {
            if hit(pattern, name)? {
                better.push(*worth);
            }
        }
        let worse: BTreeSet<String> = p.worse.finditer(name)?.into_iter().filter_map(|found| found.group(0).map(text::lower)).collect();
        let mut worth = num::sum(better) - 2.5 * worse.len() as f64;
        worth += if singers.iter().any(|singer| bare.contains(singer.as_str())) { 0.8 } else { -1.5 };
        if seconds != 0.0 && (long - seconds).abs() < 25.0 {
            worth += 1.2;
        } else if seconds != 0.0 && long < 0.45 * seconds {
            worth -= 0.8;
        }
        let views = entry.view_count.unwrap_or(0);
        let numpy = numpy_worth(views);
        worth += if numpy { popularity(views) } else { 1.5 } - 0.02 * place as f64;
        out.push(Video {
            id: entry.id.clone(),
            title: name.to_owned(),
            channel: entry.channel.clone().unwrap_or_default(),
            seconds: long,
            // no worth is so large that rounding it fails
            worth: if numpy { num::round_numpy(worth, 2) } else { num::round_to(worth, 2).unwrap_or(worth) },
            views,
            ..Video::default()
        });
    }
    out.sort_by(|a, b| b.worth.partial_cmp(&a.worth).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

/// Whether the title of any video worth a look names a dance. Of a song without one there are only singers and players to be seen.
pub fn danced(videos: &[Video]) -> Result<bool, ReError> {
    let p = patterns()?;
    for video in videos.iter().filter(|video| video.worth > 0.0) {
        if hit(&p.danced, &video.title)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a video is the artist's own: no cover, and the channel names him or one of the labels.
pub fn theirs(video: &Video, artist: &str) -> Result<bool, ReError> {
    let p = patterns()?;
    if hit(&p.cover, &video.title)? {
        return Ok(false);
    }
    let channel = tight(p, &video.channel)?;
    Ok(called(artist)?.iter().any(|name| channel.contains(name.as_str())) || hit(&p.labels, &channel)?)
}

/// Eight counts of the dance that may be the point.
#[derive(Serialize, Deserialize)]
pub struct Phrase {
    pub count: i64,
    /// Counts at which the same is danced.
    pub again: Vec<i64>,
    /// How much the best of them differs, 1 is as much as she moves.
    pub far: f64,
    pub moves: f64,
    pub seen: f64,
    #[serde(default)]
    pub lines: String,
    /// How often it is watched again, 0 to 1.
    #[serde(default)]
    pub heat: f64,
    #[serde(default)]
    pub worth: f64,
}

/// The best of them that show different things: none lies over another, and what comes back is there once.
#[must_use]
pub fn apart(rows: &[Phrase], most: usize, long: u64) -> Vec<&Phrase> {
    let mut out: Vec<&Phrase> = Vec::new();
    for row in rows {
        if out.len() < most && out.iter().all(|kept| row.count.abs_diff(kept.count) >= long && !kept.again.contains(&row.count)) {
            out.push(row);
        }
    }
    out
}

/// How alike a second dancer moves and how far behind.
#[derive(Deserialize)]
pub struct Proof {
    pub like: f64,
    pub late_ms: f64,
}

/// How many more of those who dance the same are in time with a dance than are not.
#[must_use]
pub fn agreed(proofs: &[Proof]) -> i64 {
    proofs.iter().filter(|proof| proof.like >= LIKE).map(|proof| if proof.late_ms.abs() <= LATE_MS { 1 } else { -1 }).sum()
}

/// The part of a long hook that people go back to; its beginning when nobody tells. `heat` is how often each second is watched
/// again. `None`: it tells of no second in the hook (Python's `ValueError`).
#[must_use]
pub fn middle(a: f64, z: f64, heat: Option<&[(f64, f64)]>) -> Option<(f64, f64)> {
    if z - a <= HOOK_S {
        return Some((a, z));
    }
    let Some(heat) = heat else {
        return Some((a, a + HOOK_S));
    };
    // numpy takes the first of the highest, and a number that is none for the highest of all
    let (top, _) = heat
        .iter()
        .copied()
        .filter(|(at, _)| *at >= a && *at < z)
        .reduce(|best, next| if !best.1.is_nan() && (next.1 > best.1 || next.1.is_nan()) { next } else { best })?;
    let begin = a.max(top - 9.0).min(z - HOOK_S);
    Some((begin, begin + HOOK_S))
}

/// The parts of `spans` between `a` and `z` that are longer than `least`.
#[must_use]
pub fn within(a: f64, z: f64, spans: &[(f64, f64)], least: f64) -> Vec<(f64, f64)> {
    spans.iter().filter(|(s, e)| z.min(*e) - a.max(*s) > least).map(|(s, e)| (a.max(*s), z.min(*e))).collect()
}

/// What `spans` have beside the `windows`, where it is longer than a second.
#[must_use]
pub fn besides(windows: &[(f64, f64)], spans: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut windows = windows.to_vec();
    windows.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    for &(mut s, e) in spans {
        for &(a, z) in &windows {
            if a > s && z > s {
                out.push((s, a.min(e)));
            }
            if z > s {
                s = z;
            }
        }
        out.push((s, e));
    }
    out.retain(|(a, z)| z - a > 1.0);
    out
}

/// What the ear for the beat says of a song.
#[derive(Deserialize)]
pub struct Beats {
    /// The second at which each part begins.
    pub sections: Vec<f64>,
    pub duration: f64,
    pub fps: f64,
    /// How loud it is, `fps` times a second.
    pub energy: Vec<f64>,
}

/// A line of the lyrics, and the second at which it is sung.
#[derive(Deserialize)]
pub struct Line {
    pub t: f64,
    pub text: String,
}

/// The parts that come back and are loud: where the point is looked for, the likeliest first.
pub fn hooks(beats: &Beats, lines: &[Line]) -> Result<Vec<(f64, f64)>, ReError> {
    struct Part<'a> {
        span: (f64, f64),
        words: BTreeSet<&'a str>,
        level: f64,
    }
    let p = patterns()?;
    let lines = lines.iter().map(|line| Ok((line.t, text::lower(&p.signs.sub(" ", &line.text)?)))).collect::<Result<Vec<_>, ReError>>()?;
    // no analysis of beats gives a second that is not finite, with which Python would fall over
    let frame = |second: f64| num::trunc(second * beats.fps).unwrap_or(0);
    let ends = beats.sections.iter().skip(1).chain([&beats.duration]);
    let parts: Vec<Part<'_>> = beats
        .sections
        .iter()
        .zip(ends)
        .map(|(&a, &z)| {
            let loud = value::slice(&beats.energy, frame(a), frame(z));
            Part {
                span: (a, z),
                words: lines.iter().filter(|(t, _)| a - 0.6 <= *t && *t < z - 0.6).flat_map(|(_, words)| text::split(words)).collect(),
                level: if loud.is_empty() { 0.0 } else { num::sum(loud.iter().copied()) / loud.len() as f64 },
            }
        })
        .collect();
    let mean = num::sum(parts.iter().map(|part| part.level * (part.span.1 - part.span.0))) / beats.duration.max(1.0);
    let worth = |index: usize, part: &Part<'_>| {
        let again = if part.words.is_empty() {
            0.2
        } else {
            parts
                .iter()
                .enumerate()
                .filter(|(other, them)| *other != index && !them.words.is_empty())
                .map(|(_, them)| part.words.intersection(&them.words).count() as f64 / part.words.len().min(them.words.len()).max(1) as f64)
                .fold(0.0, f64::max)
        };
        again + (part.level / mean.max(1e-6) - 1.0) * 1.5
    };
    let mut long: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| part.span.1 - part.span.0 > 5.0)
        .map(|(index, part)| (part.span, worth(index, part)))
        .collect();
    long.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Ok(long.into_iter().map(|(span, _)| span).collect())
}

/// What the ear for styles says of a song (`taste.py`).
#[derive(Default, Deserialize)]
pub struct Taste {
    /// How danceable it is: 0.7 and more for the songs that are danced.
    pub dance: Option<f64>,
    /// The kinds of music that it hears, the likeliest first.
    pub genre: Option<Vec<(String, f64)>>,
}

/// A dance song has a point choreography, a ballad none. `asked`: he has asked to see its dance. When the ear for styles is
/// away, the kind of music has to do.
#[must_use]
pub fn is_danced(taste: &Taste, sheet_genre: &str, asked: bool) -> bool {
    if asked {
        return true;
    }
    if let Some(dance) = taste.dance {
        return dance >= 0.5;
    }
    let heard = taste.genre.as_ref().and_then(|genre| genre.first()).map(|(kind, _)| kind.as_str());
    let kind = heard.filter(|kind| !kind.is_empty()).unwrap_or(sheet_genre);
    !matches!(text::lower(kind).as_str(), "ballad" | "ambient" | "classical" | "blues" | "country")
}

#[cfg(test)]
mod tests {
    use super::{Failure, failed, file_name};

    #[test]
    fn a_song_waits_for_its_next_try_by_recording_or_by_name_until_the_note_is_due() -> Result<(), super::ReError> {
        let note = |id: &str, title: &str, again| {
            (id.to_owned(), Failure { title: title.to_owned(), artist: "A".to_owned(), why: String::new(), again })
        };
        let notes =
            [note("same", "Other", 20.0), note("x", "Song (Official Audio)", 20.0), note("y", "Song", 5.0), note("z", "Else", 20.0)];
        let due: Vec<&str> = failed(&notes, "same", "Song", "A", 10.0)?.into_iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(due, ["same", "x"]);
        assert_eq!(file_name("yt:a/b-c")?, "yt_a_b-c.jsonl");
        Ok(())
    }
}
