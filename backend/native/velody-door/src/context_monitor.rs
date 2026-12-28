use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, said};
use velody_logic::context_monitor;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_clean" => answer(context_monitor::clean(&said(args, 0, "text")?)),
        "_doc_text" => answer(context_monitor::doc_text(
            &args.text(0, "content")?,
            args.number(1, "updated_at")?,
            &args.text(2, "session_label")?,
            &args.text(3, "title")?,
        )),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
