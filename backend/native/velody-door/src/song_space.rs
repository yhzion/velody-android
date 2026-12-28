use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use velody_logic::song_space::{self as song, Fault};

pub(crate) fn answer(result: Result<impl Serialize, Fault>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(Fault::Pattern(error)) => Ok(Answer::Says("PatternError", pattern_message(&error, ""))),
        Err(Fault::UserPattern { error, source }) => Ok(Answer::Says("PatternError", pattern_message(&error, &source))),
        Err(error) => Ok(Answer::Raises(match error {
            Fault::Pattern(_) | Fault::UserPattern { .. } => "PatternError",
            Fault::Missing(_) => "KeyError",
            Fault::InvalidNumber | Fault::EmptySelection => "ValueError",
            Fault::WrongColorDomain | Fault::ComplexLuminance(_) => "TypeError",
            Fault::NumberTooLarge => "OverflowError",
            Fault::IndexOutside => "IndexError",
            Fault::ZeroDuration => "ZeroDivisionError",
        })),
    }
}

fn pattern_message(error: &velody_logic::py::re::ReError, source: &str) -> String {
    let pos = error.pos.saturating_sub(1);
    let (msg, at) = match error.msg.as_str() {
        "nothing to repeat" => {
            let mut before = source.chars().take(pos).collect::<Vec<_>>();
            let a = before.pop();
            let b = before.pop();
            let repeated = a.is_some_and(|c| "?+".contains(c)) && b.is_some_and(|c| "*+?}".contains(c))
                || a == Some('*') && b.is_some_and(|c| !"(|".contains(c));
            (if repeated { "multiple repeat" } else { "nothing to repeat" }, pos)
        }
        "unmatched )" => ("unbalanced parenthesis", error.pos),
        "trailing backslash" => ("bad escape (end of pattern)", pos),
        "unterminated group" => ("missing ), unterminated subpattern", error.pos),
        "unterminated character set" => ("unterminated character set", error.pos),
        "invalid group reference" => {
            let chars: Vec<_> = source.chars().take(error.pos).collect();
            let n = chars.iter().rev().take_while(|c| c.is_ascii_digit()).count();
            let at = error.pos.saturating_sub(n);
            let group: String = chars.iter().skip(at).collect();
            return pattern_position(&format!("invalid group reference {group}"), source, at);
        }
        "bad hex digit" | "bad hex escape" => {
            let escape: String = source.chars().skip(error.pos).take(2).collect();
            let tail: String = source.chars().skip(error.pos.saturating_add(2)).take_while(char::is_ascii_hexdigit).collect();
            return pattern_position(&format!("incomplete escape {escape}{tail}"), source, error.pos);
        }
        "\\N{...} not supported" if source.chars().nth(error.pos) != Some('{') => ("missing {", error.pos),
        "bad group extension" if error.pos == source.chars().count() => ("unexpected end of pattern", error.pos),
        s if s.starts_with("unknown flag ") || s == "bad group extension" => {
            let before: String = source.chars().take(error.pos.saturating_add(2)).collect();
            if let Some((head, _)) = before.rsplit_once("(?") {
                let at = head.chars().count().saturating_add(1);
                let mut chars = source.chars().skip(at.saturating_add(1));
                let extension = match chars.next() {
                    Some('\\') => format!("\\{}", chars.next().unwrap_or_default()),
                    Some(c) => c.to_string(),
                    None => String::new(),
                };
                return pattern_position(&format!("unknown extension ?{extension}"), source, at);
            }
            (s, error.pos)
        }
        "bad character range" => {
            let at = error.pos.saturating_sub(3);
            let range: String = source.chars().skip(at).take(3).collect();
            return pattern_position(&format!("bad character range {range}"), source, at);
        }
        s if s.starts_with("bad escape ") => (s, error.pos.saturating_sub(2)),
        s => (s, error.pos),
    };
    pattern_position(msg, source, at)
}

fn pattern_position(msg: &str, source: &str, at: usize) -> String {
    let before: String = source.chars().take(at).collect();
    let position = if source.contains('\n') {
        let (line, col) = before
            .rsplit_once('\n')
            .map_or((1, before.chars().count()), |(head, tail)| (head.matches('\n').count().saturating_add(2), tail.chars().count()));
        format!(" (line {line}, column {})", col.saturating_add(1))
    } else {
        String::new()
    };
    format!("{msg} at position {at}{position}")
}

fn lines(args: &Args, place: usize, name: &str) -> Result<song::Text, NotAsked> {
    if args.arg(place, name, None).is_some_and(|v| v.is_object()) {
        args.read::<std::collections::BTreeMap<String, String>>(place, name, None)?;
        return Ok(Vec::new());
    }
    args.read(place, name, None)
}

fn record(result: Result<Option<impl Serialize>, Fault>) -> Asked {
    match result {
        Ok(None) => got(serde_json::Map::<String, serde_json::Value>::new()),
        other => answer(other),
    }
}

fn seed(args: &Args, place: usize) -> Result<Vec<u8>, NotAsked> {
    let encoded = args.read::<String>(place, "seed", None)?;
    let mut out = Vec::with_capacity(encoded.len());
    let mut acc = 0_u16;
    let mut bits = 0_u32;
    for b in encoded.bytes().take_while(|&b| b != b'=') {
        let n = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
            .iter()
            .position(|&c| c == b)
            .ok_or_else(|| NotAsked("seed must be bytes".into()))?;
        let n = u16::try_from(n).map_err(|error| NotAsked(format!("seed must be bytes: {error}")))?;
        acc = (acc << 6) | n;
        bits = bits.saturating_add(6);
        if bits >= 8 {
            bits = bits.saturating_sub(8);
            let [low, _high] = (acc >> bits).to_le_bytes();
            out.push(low);
        }
    }
    Ok(out)
}

pub(crate) fn after(result: Result<impl Serialize, Fault>, plan: impl Serialize) -> Asked {
    match result {
        Ok(value) => Ok(Answer::After(crate::args::value(value)?, [("0".to_owned(), crate::args::value(plan)?)].into_iter().collect())),
        Err(error) => answer(Err::<(), _>(error)),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |place, name| args.read::<String>(place, name, None);
    let number = |place, name| args.read::<f64>(place, name, None);
    match name {
        "hooks" => answer(song::hooks(&args.read::<Vec<_>>(0, "sections", None)?, &lines(args, 1, "text")?)),
        "scenes_of" => answer(song::scenes_of(
            &args.read::<Vec<_>>(0, "sections", None)?,
            &lines(args, 1, "text")?,
            &args.read::<Vec<_>>(2, "lyrics", None)?,
        )),
        "_spans" => got(song::_spans(&args.read::<Vec<_>>(0, "looks", None)?)),
        "journey_prompt" => answer(song::journey_prompt(
            &text(0, "song")?,
            &args.read::<Vec<_>>(1, "scenes", None)?,
            &lines(args, 2, "text")?,
            &args.read(3, "sheet", None)?,
            args.read::<Option<song::Seen>>(4, "seen", None)?.as_ref(),
            &args.read::<Vec<_>>(5, "past", None)?,
            &args.read(6, "wishes", Some(String::new()))?,
            &args.read::<Option<Vec<_>>>(7, "looks", Some(None))?.unwrap_or_default(),
        )),
        "_named" => answer(song::_named(&text(0, "text")?, &text(1, "name")?, number(2, "low")?, number(3, "high")?, number(4, "usual")?)),
        "_matter" => answer(song::_matter(&text(0, "word")?, &args.read(1, "matters", None)?)),
        "part" => answer(song::part(&text(0, "text")?, &args.read(1, "matters", None)?)),
        "_measure" => got(song::_measure(&args.read::<Vec<_>>(0, "parts", None)?)),
        "_centred" => {
            let mut parts = args.read::<Vec<_>>(0, "parts", None)?;
            if let Err(error) = song::_centred(&mut parts) {
                return answer(Err::<(), _>(error));
            }
            let parts = crate::args::value(parts)?;
            Ok(Answer::After(parts.clone(), [("0".to_owned(), parts)].into_iter().collect()))
        }
        "light_of" => match song::light_of(&text(0, "color")?) {
            Err(Fault::ComplexLuminance(parts)) => got(parts),
            other => answer(other),
        },
        "_hls" => answer(song::_hls(&text(0, "color")?)),
        "_chroma" => answer(song::_chroma(&text(0, "color")?)),
        "_apart" => got(song::_apart(number(0, "a")?, number(1, "b")?)),
        "_hue" => answer(song::_hue(number(0, "h")?, number(1, "l")?, number(2, "s")?)),
        "_against" => answer(song::_against(&text(0, "color")?)),
        "_towards" => answer(song::_towards(&text(0, "color")?, args.read(1, "dark", None)?)),
        "_ink" => answer(song::_ink(&text(0, "ink")?, &text(1, "low")?, &args.read::<Vec<_>>(2, "palette", None)?)),
        "_mixed" => answer(song::_mixed(&text(0, "color")?, &text(1, "own")?, number(2, "much")?, number(3, "light")?)),
        "colours" => answer(song::colours(&args.read(0, "sheet", None)?, &seed(args, 1)?)),
        "_sets" => answer(song::_sets(&text(0, "text")?, &args.read(1, "forms", None)?)),
        "_thing_in" => answer(song::_thing_in(&text(0, "text")?, &args.read(1, "own", None)?)),
        "_rows" => answer(song::_rows(&text(0, "text")?)),
        "_part" => got(song::_part(
            &text(0, "kind")?,
            &text(1, "matter")?,
            [number(2, "x")?, number(3, "y")?, number(4, "z")?],
            [number(5, "w")?, number(6, "h")?, number(7, "d")?],
        )),
        "read_scene" => answer(song::read_scene(&text(0, "text")?)),
        "_opened" | "_flat" => {
            let mut plan = args.read(0, "scene", None)?;
            let what = text(1, "name")?;
            let where_ = text(2, "where")?;
            let result = if name == "_opened" { song::_opened(&mut plan, &what, &where_) } else { song::_flat(&mut plan, &what, &where_) };
            after(result, plan)
        }
        "read_journey" => answer(song::read_journey(&text(0, "text")?, &args.read::<Vec<_>>(1, "scenes", None)?)),
        "scene_prompt" => answer(song::scene_prompt(
            &args.read(0, "journey", None)?,
            args.read(1, "k", None)?,
            &args.read(2, "one", None)?,
            &lines(args, 3, "text")?,
            &text(4, "wishes")?,
            &text(5, "library")?,
            &args.read(6, "matters", None)?,
        )),
        "_turned" => {
            let mut links = args.read::<Vec<_>>(0, "links", None)?;
            let result = song::_turned(&mut links, &args.read::<Vec<_>>(1, "looks", None)?, &args.read::<Vec<_>>(2, "scenes", None)?);
            after(result, links)
        }
        "_dry" => {
            let mut scene = args.read(0, "scene", None)?;
            let result = song::_dry(&mut scene, &args.read::<Vec<_>>(1, "before", None)?);
            after(result, scene)
        }
        "_under_the_sky_of" => {
            let mut scene = args.read(0, "scene", None)?;
            let result = song::_under_the_sky_of(&mut scene, &args.read(1, "before", None)?);
            after(result, scene)
        }
        "_looks_by_sheet" => answer(song::_looks_by_sheet(
            &args.read::<Vec<_>>(0, "scenes", None)?,
            &args.read(1, "sheet", None)?,
            &args.read::<Vec<_>>(2, "palette", None)?,
            &seed(args, 3)?,
        )),
        "_looks_by_video" => answer(song::_looks_by_video(
            &args.read::<Vec<_>>(0, "scenes", None)?,
            args.read::<Option<song::Seen>>(1, "seen", None)?.as_ref(),
            &args.read::<Vec<_>>(2, "palette", None)?,
            &args.read(3, "sheet", None)?,
        )),
        "looks_of" => answer(song::looks_of(
            &args.read::<Vec<_>>(0, "scenes", None)?,
            args.read::<Option<song::Seen>>(1, "seen", None)?.as_ref(),
            &args.read(2, "sheet", None)?,
            &args.read::<Vec<_>>(3, "palette", None)?,
            &seed(args, 4)?,
        )),
        "_letters" => answer(song::_letters(&args.read(0, "sheet", None)?)),
        "stuff_of" => answer(song::stuff_of(&text(0, "said")?, args.read::<Option<String>>(1, "genre", None)?.as_deref(), &seed(args, 2)?)),
        "_song_places" => answer(song::_song_places(
            &args.read(0, "track", None)?,
            &lines(args, 1, "text")?,
            &args.read(2, "sheet", None)?,
            args.read::<Option<String>>(3, "genre", None)?.as_deref(),
            &seed(args, 4)?,
        )),
        "_hero" => answer(song::_hero(
            &text(0, "words")?,
            &text(1, "everywhere")?,
            &text(2, "place")?,
            &args.read::<Vec<_>>(3, "used", None)?,
            args.read(4, "seed", None)?,
        )),
        "_mood" => answer(song::_mood(
            &text(0, "wanted")?,
            &args.read(1, "look", None)?,
            &args.read(2, "one", None)?,
            &text(3, "place")?,
            &text(4, "words")?,
            &args.read::<Vec<_>>(5, "used", None)?,
            args.read(6, "seed", None)?,
        )),
        "_dressed" | "whole" => {
            let mut plan = args.read(0, "plan", None)?;
            let result = if name == "_dressed" {
                song::_dressed(
                    &mut plan,
                    &args.read(1, "look", None)?,
                    &args.read::<Vec<_>>(2, "stuff", None)?,
                    args.read(3, "hook", None)?,
                )
            } else {
                song::whole(
                    &mut plan,
                    &text(1, "ink")?,
                    &args.read::<Vec<_>>(2, "palette", None)?,
                    &args.read(3, "look", None)?,
                    &args.read::<Vec<_>>(4, "stuff", None)?,
                    &args.read(5, "one", None)?,
                    args.read(6, "seed", Some(0))?,
                )
            };
            after(result.map(|()| &plan), &plan)
        }
        "_from_journey" => answer(song::_from_journey(
            &args.read(0, "journey", None)?,
            &args.read::<Vec<_>>(1, "scenes", None)?,
            &lines(args, 2, "text")?,
            &args.read::<Vec<_>>(3, "looks", None)?,
            &seed(args, 4)?,
        )),
        "by_rule" => {
            let track = args.read::<song::Track>(0, "track", None)?;
            let seed = song::track_seed(&track);
            answer(song::by_rule(
                &track,
                &args.read::<Vec<_>>(1, "scenes", None)?,
                &args.read(2, "sheet", None)?,
                args.read::<Option<String>>(3, "genre", None)?.as_deref(),
                &lines(args, 4, "text")?,
                &seed,
            ))
        }
        "_word" => answer(song::_word(&text(0, "text")?)),
        "_word_parts" => answer(song::_word_parts(&text(0, "text")?)),
        "_stunt" => record(song::_stunt(&text(0, "value")?)),
        "_moment" => record(song::_moment(&text(0, "words")?, &text(1, "place")?, number(2, "energy")?)),
        "_call" => answer(song::_call(&text(0, "pattern")?, &text(1, "words")?)),
        _ => Err(NotAsked(format!("song_space.{name} is not ported"))),
    }
}
