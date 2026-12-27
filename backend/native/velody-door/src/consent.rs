use super::args::{Answer, Args, NotAsked};
use std::sync::LazyLock;
use velody_logic::consent::{self, Patterns, Wrong};

static CONSENT: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

fn patterns() -> Result<&'static Patterns, DispatchError> {
    CONSENT.as_ref().map_err(|_refused| DispatchError::Patterns)
}

fn got<T: serde::Serialize>(value: T) -> Answer {
    match serde_json::to_value(value) {
        Ok(v) => Answer::Got(v),
        Err(_) => Answer::Raises("RuntimeError"),
    }
}

enum DispatchError {
    Argument(NotAsked),
    Patterns,
}

impl From<NotAsked> for DispatchError {
    fn from(error: NotAsked) -> Self {
        Self::Argument(error)
    }
}

fn result<T: serde::Serialize>(answer: consent::Result<T>) -> Answer {
    match answer {
        Ok(value) => got(value),
        Err(error) => Answer::Raises(match error {
            Wrong::Pattern(_) | Wrong::Source => "RuntimeError",
            Wrong::Place => "IndexError",
            Wrong::Value => "ValueError",
            Wrong::Kind => "KeyError",
            Wrong::Heard => "TypeError",
        }),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    match dispatch(name, args) {
        Ok(answer) => answer,
        Err(DispatchError::Argument(error)) => Answer::NotAsked(error.0),
        Err(DispatchError::Patterns) => Answer::Raises("RuntimeError"),
    }
}

fn dispatch(name: &str, args: &Args) -> Result<Answer, DispatchError> {
    macro_rules! read {
        ($ty:ty, $place:literal, $name:literal $(, $default:expr)?) => {
            args.read::<$ty>($place, $name, None $(.or(Some($default)))?)?
        };
    }
    Ok(match name {
        "_syllable" => got(consent::_syllable(read!(char, 0, "char"))),
        "infinitive" => result(consent::infinitive(&read!(String, 0, "stem"))),
        "_finished" => got(consent::_finished(&read!(String, 0, "done"))),
        "named" => result(consent::named(&read!(Vec<String>, 0, "name"), &read!(Vec<String>, 1, "tabs"))),
        "_acts" => result(
            consent::_acts(&read!(Vec<String>, 0, "words"), &read!(Vec<String>, 1, "stems"), read!(bool, 2, "tells"))
                .map(|items| items.into_iter().collect::<Vec<_>>()),
        ),
        "_glued" => match args.read::<Vec<String>>(0, "words", None) {
            Ok(words) => got(consent::_glued(&words)),
            Err(e) => Answer::NotAsked(e.0),
        },
        "known" => result(consent::known(
            &read!(String, 0, "clause"),
            &read!(String, 1, "kind"),
            &read!(Vec<String>, 2, "tabs", Vec::new()),
            read!(bool, 3, "anywhere", false),
        )),
        "known_chart" => result(consent::known_chart(&read!(String, 0, "words"))),
        "searched" => result(consent::searched(&read!(String, 0, "words"), &read!(String, 1, "order"))),
        "looks_up" => result(consent::looks_up(&read!(String, 0, "words"), &read!(String, 1, "order"))),
        "only_a_thing" => result(consent::only_a_thing(&read!(String, 0, "order"))),
        "harmless" => result(consent::harmless(&read!(String, 0, "kind"), &read!(String, 1, "order"))),
        "button_only" => result(consent::button_only(&read!(String, 0, "kind"), &read!(String, 1, "order", String::new()))),
        "asks" => result(patterns()?.asks(&read!(String, 0, "words"))),
        "wonders" => result(patterns()?.wonders(&read!(String, 0, "words"))),
        "held_back" => result(patterns()?.held_back(&read!(String, 0, "words"))),
        "several" => result(consent::several(&read!(String, 0, "words"))),
        "_all_of_it" => result(patterns()?._all_of_it(&read!(String, 0, "words"))),
        "agrees" => result(patterns()?.agrees(&read!(String, 0, "words"), read!(bool, 1, "part", false))),
        "refuses" => result(patterns()?.refuses(&read!(String, 0, "words"))),
        "approves_aloud" => result(patterns()?.approves_aloud(&read!(String, 0, "words"))),
        "quotes_approval" => got(patterns()?.quotes_approval(&read!(String, 0, "text"))),
        "_telling" => result(consent::_telling(&read!(String, 0, "text"))),
        "parts" => result(patterns()?.parts(&read!(String, 0, "words"))),
        "forbids" => result(consent::forbids(&read!(String, 0, "words"), &read!(String, 1, "deed"))),
        "points" => result(consent::points(&read!(String, 0, "text"))),
        "names_something" => result(consent::names_something(&read!(String, 0, "text"))),
        "names_object" => result(consent::names_object(&read!(String, 0, "order"))),
        "names_all" => result(consent::names_all(&read!(String, 0, "sentence"), &read!(String, 1, "thing"))),
        "says_all" => result(consent::says_all(&read!(String, 0, "order"))),
        "strange" => result(consent::strange(&read!(String, 0, "order"), &read!(String, 1, "words"))),
        "_sounds_like" => result(consent::_sounds_like(&read!(String, 0, "word"), &read!(Vec<String>, 1, "words"))),
        "requests_in" => result(patterns()?.requests_in(&read!(String, 0, "words"))),
        "_leaves_clear" => result(consent::_leaves_clear(&read!(String, 0, "beside"))),
        "about_tabs" => got(consent::about_tabs(&read!(String, 0, "text"))),
        "_pieces" => got(consent::_pieces(&read!(String, 0, "text"))),
        "_names" => result(consent::_names(&read!(String, 0, "order"), &read!(String, 1, "tab"), &read!(Vec<String>, 2, "others"))),
        "names_tab" => result(consent::names_tab(&read!(String, 0, "order"), &read!(String, 1, "tab"), &read!(Vec<String>, 2, "others"))),
        "handed_on" => result(patterns()?.handed_on(
            &read!(String, 0, "order"),
            &read!(String, 1, "tab", String::new()),
            &read!(Vec<String>, 2, "others", Vec::new()),
        )),
        "same_words" => result(patterns()?.same_words(
            &read!(String, 0, "order"),
            &read!(String, 1, "body"),
            &read!(String, 2, "tab", String::new()),
            &read!(Vec<String>, 3, "others", Vec::new()),
        )),
        "closes" => result(consent::closes(&read!(String, 0, "order"))),
        "own_search" => result(patterns()?.own_search(
            &read!(String, 0, "words"),
            &read!(String, 1, "order"),
            &read!(Vec<consent::Turn>, 2, "turns", Vec::new()),
            read!(bool, 3, "hers", true),
        )),
        "own_words" => result(patterns()?.own_words(&read!(String, 0, "words"), &read!(String, 1, "order"))),
        "same_search" => result(consent::same_search(&read!(String, 0, "one"), &read!(String, 1, "other"))),
        "_mended" => result(patterns()?._mended(&read!(String, 0, "his"), &read!(String, 1, "order"))),
        "clause_of" => result(patterns()?.clause_of(&read!(String, 0, "words"), &read!(String, 1, "order"))),
        "_same" => result(consent::_same(&read!(consent::Known, 0, "mine"), &read!(consent::Known, 1, "other"))),
        "weigh" => result(patterns()?.weigh(
            &read!(String, 0, "words"),
            &read!(String, 1, "order"),
            &read!(String, 2, "kind"),
            &read!(Vec<consent::Turn>, 3, "turns", Vec::new()),
            &read!(String, 4, "read", String::new()),
            read!(bool, 5, "part", false),
            &read!(Vec<String>, 6, "tabs", Vec::new()),
        )),
        "_remembered" => result(patterns()?._remembered(
            &read!(String, 0, "words"),
            &read!(String, 1, "clause"),
            &read!(String, 2, "order"),
            &read!(Vec<consent::Turn>, 3, "turns"),
            &read!(String, 4, "read"),
            read!(bool, 5, "part"),
        )),
        _ => Answer::NotAsked(format!("not yet ported: consent.{name}")),
    })
}
