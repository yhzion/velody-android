use crate::args::{Args, Asked, NotAsked, got};
use std::sync::LazyLock;
use velody_logic::py::date::DateTime;
use velody_logic::speech::{self, Patterns, Source};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
static PHRASES: LazyLock<Result<velody_logic::phrases::Patterns, String>> = LazyLock::new(velody_logic::phrases::Patterns::load);

fn patterns() -> Result<&'static Patterns, NotAsked> {
    PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))
}

fn phrases() -> Result<&'static velody_logic::phrases::Patterns, NotAsked> {
    PHRASES.as_ref().map_err(|wrong| NotAsked(wrong.clone()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_plain" => got(speech::plain(&args.text(0, "text")?)),
        "said_by_him" => {
            let patterns = patterns()?;
            got(speech::said_by_him(patterns, &args.text(0, "text")?, &args.text(1, "words")?)?)
        }
        "likely" => got(speech::likely(patterns()?, &args.text(0, "words")?)?),
        "part" => match args.text(0, "title")? {
            title if title.contains('\n') => Err(NotAsked("a heading is one line".to_owned())),
            title => got(speech::part(&title)),
        },
        "faults" => {
            let year = DateTime::fromisoformat(&args.now).map_err(|wrong| NotAsked(format!("now: {wrong}")))?.date().year();
            let sources: Vec<Source> = args.read(1, "sources", None)?;
            let fault = speech::faults(patterns()?, phrases()?, &args.read(0, "line", None)?, &sources, &args.text(2, "known")?, year)?;
            got(fault.unwrap_or_default())
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
