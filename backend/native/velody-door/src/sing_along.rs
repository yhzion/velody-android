use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Serialize;
use velody_logic::sing_along::{self as sing, Fault, Ground};

pub(crate) fn answer(result: Result<impl Serialize, Fault>) -> Asked {
    match result {
        Err(Fault::Lettering(e)) => crate::song_space::answer(Err::<(), _>(e)),
        Ok(v) => got(v),
        Err(e) => Ok(Answer::Raises(match e {
            Fault::Pattern(_) => "PatternError",
            Fault::Missing(_) => "KeyError",
            Fault::MissingAttribute(_) => "AttributeError",
            Fault::Bounds => "IndexError",
            Fault::InvalidNumber => "ValueError",
            Fault::Overflow => "OverflowError",
            Fault::MissingTag | Fault::Lettering(_) => "TypeError",
        })),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |i, n| args.read::<String>(i, n, None);
    let num = |i, n| args.number(i, n);
    let ground = || args.read::<Ground>(0, "ground", None);
    match name {
        "bare" => answer(sing::bare(&text(0, "text")?)),
        "_letters" => answer(sing::_letters(&args.read(0, "line", None)?)),
        "_voices" => answer(sing::_voices(&args.read(0, "line", None)?)),
        "_mean" => answer(sing::_mean(&args.read::<Vec<_>>(0, "values", None)?, num(1, "fps")?, num(2, "a")?, num(3, "z")?)),
        "need" => answer(sing::need(&text(0, "call")?)),
        "Ground.__init__" => {
            let mut old = ground()?;
            match Ground::new(args.read(1, "lines", None)?, args.read(2, "beats", None)?) {
                Ok(mut new) => {
                    new.extra.append(&mut old.extra);
                    Ok(Answer::After(serde_json::Value::Null, [("0".into(), value(new)?)].into_iter().collect()))
                }
                Err(e) => answer(Err::<(), _>(e)),
            }
        }
        "Ground.loud" => answer(ground()?.loud(num(1, "a")?, num(2, "z")?)),
        "Ground.voiced" => answer(ground()?.voiced(num(1, "a")?, num(2, "z")?)),
        "Ground.before" => answer(ground()?.before(num(1, "t")?)),
        "read" => answer(sing::read(&text(0, "text")?)),
        "_part" => answer(sing::_part(&args.read(0, "line", None)?, &text(1, "words")?)),
        "_turn" => answer(sing::_turn(&ground()?, args.read(1, "k", None)?, &text(2, "words")?)),
        "_between" => answer(sing::_between(&ground()?, num(1, "a")?, num(2, "z")?, &text(3, "call")?, args.read(4, "late", None)?)),
        "_with_rests" => answer(sing::_with_rests(&args.read(0, "line", None)?)),
        "_roomy" => answer(sing::_roomy(&ground()?, args.read(1, "k", None)?)),
        "Ground.after" => answer(ground()?.after(num(1, "t")?)),
        "Ground.on" => answer(ground()?.on(num(1, "a")?, num(2, "z")?)),
        "question" => answer(sing::question(
            &args.read(0, "track", None)?,
            &args.read(1, "ground", None)?,
            args.read::<Option<sing::Sheet>>(2, "sheet", Some(None))?.as_ref(),
        )),
        "_moment" => answer(sing::_moment(&ground()?, &args.read(1, "chosen", None)?, args.read(2, "first", None)?)),
        "fit" => answer(sing::fit(
            args.read::<Option<sing::Choice>>(0, "chosen", None)?.as_ref(),
            args.read(1, "lines", None)?,
            args.read(2, "beats", None)?,
        )),
        "cues" => answer(sing::cues(&args.read(0, "moment", None)?, args.read::<Option<sing::Sheet>>(1, "sheet", None)?.as_ref())),
        "asked" => answer(sing::asked(&text(0, "cue")?, &text(1, "text")?, &args.read(2, "turn", None)?)),
        "told" => {
            let lines = if args.arg(1, "text", None).is_some_and(|v| v.is_object()) {
                drop(args.read::<std::collections::BTreeMap<String, String>>(1, "text", None)?);
                Vec::new()
            } else {
                args.read(1, "text", None)?
            };
            answer(sing::told(&args.read(0, "moment", None)?, &lines))
        }
        _ => Err(NotAsked(format!("sing_along.{name} is not ported"))),
    }
}
