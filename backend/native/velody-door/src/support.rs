use crate::args::{Answer, Args, Asked, NotAsked, got};
use std::sync::LazyLock;
use velody_logic::cards;
use velody_logic::support::{self, Rules};

static RULES: LazyLock<Result<Rules, String>> = LazyLock::new(Rules::load);

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    let rules = RULES.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let text = |place, name| args.text(place, name);
    match name {
        "wish" => got(rules.wish(&text(0, "text")?)?),
        "occasion" => got(rules.occasion(&text(0, "text")?)?),
        "asks" => got(rules.asks(&text(0, "text")?)?),
        "situation_in" => got(rules.situation_in(&text(0, "words")?)?.unwrap_or_default()),
        "from_song" => got(rules.from_song(&text(0, "text")?, &text(1, "lyrics")?)),
        "recited" => got(rules.recited(&text(0, "text")?, &text(1, "words")?)),
        // `parsed` is `cards._json` once more
        "parsed" => got(cards::json_in(&text(0, "answer")?)),
        "clock" => match support::clock(args.number(0, "at")?) {
            Ok(clock) => got(clock),
            Err(wrong) => Ok(Answer::Raises(wrong.py_exception())),
        },
        "kind_named" => got(support::kind_named(&args.read(0, "card", None)?)),
        "notes_of" => match support::notes_of(&args.read(0, "raw", None)?, args.read(1, "points", Some(7))?) {
            Some(notes) => got(notes),
            None => Ok(Answer::Raises("ValueError")),
        },
        "Support._shaped" => got(rules.shaped(&args.read(0, "card", None)?, &text(1, "asked")?)),
        _ => Err(NotAsked(format!("support.{name} is not ported"))),
    }
}
