use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use velody_logic::dev_loop::{self, PullRequest, Turn};

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |place, name| args.text(place, name);
    match name {
        "_slug" => got(dev_loop::slug(&text(0, "text")?)),
        "_detail" => got(dev_loop::detail(args.integer(0, "code", None)?, &text(1, "out")?, &text(2, "err")?)),
        "_clamp_summary" => got(dev_loop::clamp_summary(&text(0, "text")?)),
        "build_brief" => {
            got(dev_loop::build_brief(&args.read(0, "task", None)?, &text(1, "title")?, &args.read(2, "open_prs", Some(String::new()))?))
        }
        "build_followup" => got(dev_loop::build_followup(&args.read(0, "task", None)?, &text(1, "reason")?)),
        "_in_words" => match dev_loop::in_words(&args.json_keys()?.read(0, "fault", None)?) {
            Some(words) => got(words),
            None => Ok(Answer::Raises("KeyError")),
        },
        "DevLoop.broken" => got(dev_loop::broken(&args.json_keys()?.read(0, "pr", None)?)),
        // by number, so it arrives as [number, pr] pairs; an empty one as an empty object
        "DevLoop.pr_files" => {
            let prs: Vec<(i64, PullRequest)> = match args.arg(0, "prs", None) {
                Some(Value::Object(none)) if none.is_empty() => Vec::new(),
                _ => args.read::<Option<_>>(0, "prs", None)?.unwrap_or_default(),
            };
            got(dev_loop::pr_files(&prs.into_iter().collect()))
        }
        // static methods: the kit records nothing of what they change, so only that they return is judged
        "DevLoop._came_to_nothing" => {
            let mut turn: Turn = args.read(0, "task", None)?;
            dev_loop::came_to_nothing(&mut turn);
            got(Value::Null)
        }
        "DevLoop._account" => {
            let mut turn: Turn = args.read(0, "task", None)?;
            dev_loop::account(&mut turn, args.arg(1, "left", None));
            got(Value::Null)
        }
        "copy_native" | "copy_sdk_path" | "_exclude_path" => Err(NotAsked("copies or reads files in a worktree".to_owned())),
        _ => Err(NotAsked(format!("dev_loop.{name} is not ported"))),
    }
}
