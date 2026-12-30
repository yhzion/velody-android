use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::vectors;

fn measured<T: serde::Serialize>(value: Option<T>) -> Asked {
    got(value.ok_or_else(|| NotAsked("invalid vector input".to_owned()))?)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "closed" => measured(vectors::curves::closed(
            &args.read::<Vec<_>>(0, "raw", None)?,
            &args.read::<Vec<_>>(1, "loose", None)?,
            args.number(2, "tol")?,
        )),
        "path" => measured(vectors::path::path(&args.read::<Vec<_>>(0, "curves", None)?)),
        "purify" => {
            let mut lab = args.read::<Vec<_>>(1, "lab", None)?;
            let mut change = args.read::<Vec<_>>(2, "change", None)?;
            let rounds: u8 = args.read(3, "rounds", None)?;
            let result = vectors::quantize::purify(args.read(0, "width", None)?, &mut lab, &mut change, usize::from(rounds));
            measured(result.map(|()| (lab, change)))
        }
        "flood" => measured(vectors::quantize::flood(
            args.read(0, "width", None)?,
            &args.read::<Vec<_>>(1, "lab", None)?,
            args.number(2, "near2")?,
        )),
        "moments" => measured(vectors::moments::moments(
            args.read(0, "width", None)?,
            &args.read::<Vec<_>>(1, "regions", None)?,
            args.read(2, "n", None)?,
            &args.read::<Vec<_>>(3, "lab", None)?,
        )),
        "compact" => {
            let mut labels = args.read::<Vec<_>>(0, "regions", None)?;
            let old = vectors::regions::compact(&mut labels, args.read(1, "n", None)?);
            measured(old.map(|old| (labels, old)))
        }
        "boxes" => measured(vectors::regions::boxes(
            args.read(0, "width", None)?,
            &args.read::<Vec<_>>(1, "regions", None)?,
            args.read(2, "n", None)?,
        )),
        "borders" => measured(vectors::regions::borders(
            args.read(0, "width", None)?,
            &args.read::<Vec<_>>(1, "regions", None)?,
            &args.read::<Vec<_>>(2, "owner", None)?,
        )),
        "merge" => {
            let mut sums = args.read::<Vec<_>>(0, "sums", None)?;
            let roots =
                vectors::regions::merge(&mut sums, args.read(1, "edges", None)?, args.number(2, "floor")?, args.read(3, "shapes", None)?);
            measured(roots.map(|roots| (roots, sums)))
        }
        "tidy" => {
            let mut labels = args.read::<Vec<_>>(1, "regions", None)?;
            let moved = vectors::regions::tidy(
                args.read(0, "width", None)?,
                &mut labels,
                &args.read::<Vec<_>>(2, "owner", None)?,
                &args.read::<Vec<_>>(3, "sums", None)?,
                &args.read::<Vec<_>>(4, "lab", None)?,
                args.number(5, "pull")?,
                usize::from(args.read::<u8>(6, "rounds", None)?),
            );
            measured(moved.map(|()| labels))
        }
        "model" => measured(vectors::moments::model(&args.read(0, "r", None)?)),
        "error" => measured(vectors::moments::error(&args.read(0, "p", None)?, &args.read(1, "q", None)?)),
        "named" => got(vectors::named(&args.read::<String>(0, "parts", None)?)),
        "drawing_key" => {
            let parts = match args.arg(1, "parts", None) {
                Some(_) => args.read::<Vec<String>>(1, "parts", None)?,
                None => Vec::new(),
            };
            got(vectors::drawing_key(&args.read::<String>(0, "key", None)?, &parts))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
