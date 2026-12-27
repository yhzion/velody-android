use crate::args::{Answer, Args, Asked, NotAsked, got};
use std::collections::BTreeMap;
use velody_logic::type_direction::{self as td, TypeError};

fn answer(result: Result<impl serde::Serialize, TypeError>) -> Asked {
    match result {
        Ok(output) => got(output),
        Err(TypeError::Pattern(error)) => Err(NotAsked(error)),
        Err(error) => Ok(Answer::Raises(error.py_exception())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let cue = || args.read::<String>(0, "cue", None);
    let text = || args.read::<String>(0, "text", None);
    match name {
        "letters_line" => answer(td::letters_line(args.read::<Option<BTreeMap<String, String>>>(0, "sheet", None)?.as_ref())),
        "faces" => answer(td::faces(&args.read::<String>(0, "kind", None)?)),
        "is_typed" => answer(td::is_typed(&cue()?)),
        "typed" => answer(td::typed(&cue()?)),
        "_attributes" => answer(td::_attributes(&args.read::<String>(0, "tag", None)?, args.read(1, "allowed", None)?)),
        "key_word" => answer(td::key_word(&args.read::<Vec<String>>(0, "words", None)?, &args.read(1, "known", None)?)),
        "phrases" => answer(td::phrases(&text()?)),
        "verse" => answer(td::verse(
            args.read(0, "n", None)?,
            &args.read::<String>(1, "text", None)?,
            args.read::<Option<BTreeMap<String, String>>>(2, "sheet", None)?.as_ref(),
            args.read(3, "loud", None)?,
            args.read::<Option<String>>(4, "act", Some(None))?.as_deref(),
            args.read::<Option<Vec<(i64, String)>>>(5, "song", Some(None))?.as_deref(),
        )),
        "title" => {
            answer(td::title(&args.read(0, "song", None)?, args.read::<Option<BTreeMap<String, String>>>(1, "sheet", None)?.as_ref()))
        }
        "as_text" => answer(td::as_text(&cue()?)),
        "below" => got(td::below(&args.read::<String>(0, "korean", None)?)),
        "_latin" => answer(td::_latin(&text()?)),
        _ => Err(NotAsked(format!("not ported: type_direction.{name}"))),
    }
}
