use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use crate::helpers::{answer, map, now, raw, said};
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};
use velody_logic::agent_reach::{self as reach, Web};

/// In the judge's home nothing stands that a path could go through: its names alone say where it leads.
pub(crate) fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    Ok(out)
}

pub(crate) fn home() -> Result<PathBuf, NotAsked> {
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| NotAsked("sandbox HOME is missing".into()))
}

/// What a method left of the object it was called on.
fn after(web: &Web) -> Asked {
    Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), value(web)?)])))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let web = || -> Result<Web, NotAsked> { args.read(0, "self", None) };
    match name {
        "line" => got(reach::line(&said(args, 0, "text")?, args.integer(1, "limit", Some(60))?)),
        "as_his" => answer(reach::as_his(&args.text(0, "path")?, &home()?.to_string_lossy())),
        "told" => answer(reach::told(Path::new(&args.text(0, "path")?), &home()?)),
        "in_home" => match raw(args, 0, "path")? {
            Value::String(path) => answer(reach::in_home(&home()?, path, resolve)),
            _ => Ok(Answer::Says("Refused", "경로가 없다".to_owned())),
        },
        "seen" => answer(reach::seen(&args.text(0, "name")?, &map(args, 1, "given")?, &args.text(2, "text")?, &home()?, resolve)),
        "_number_in" => answer(reach::number_in(&args.text(0, "query")?, &args.text(1, "said")?, now(args)?.date().year())),
        "_plain" => answer(reach::plain_page(&args.text(0, "page")?)),
        "mac_path" => answer(reach::mac_path(&said(args, 0, "path")?)),
        "_program" => got(reach::program(raw(args.json_keys()?, 0, "said")?)),
        "Web._key" => answer(reach::key(&args.text(0, "url")?)),
        "Web._known" => answer(web()?.known(&map(args, 1, "given")?)),
        "Web.check" => answer(web()?.check(&args.text(1, "name")?, &map(args, 2, "given")?)),
        "Web.little" => {
            let mut web = web()?;
            match web.little() {
                Ok(()) => after(&web),
                Err(wrong) => answer::<()>(Err(wrong)),
            }
        }
        "Web._name" => {
            let mut web = web()?;
            let urls: Vec<String> = args.read(1, "urls", None)?;
            match web.name(urls.iter().map(String::as_str)) {
                Ok(()) => after(&web),
                Err(wrong) => answer::<()>(Err(wrong)),
            }
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
