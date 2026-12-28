use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, said};
use velody_logic::context_monitor;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_clean" => answer(context_monitor::clean(&said(args, 0, "text")?).map_err(Into::into)),
        "_doc_text" => {
            let (content, label, title) = (args.text(0, "content")?, args.text(2, "session_label")?, args.text(3, "title")?);
            answer(context_monitor::doc_text(&content, args.number(1, "updated_at")?, &label, &title).map_err(Into::into))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
