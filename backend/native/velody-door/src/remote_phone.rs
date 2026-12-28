use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, map, raw, said, stubbed};
use velody_logic::remote_phone::{self as phone, Node, Rect};

/// The nodes of a screen that a stub gives for `iter`, none inside another.
fn iterated(args: &Args) -> Result<Vec<Node>, NotAsked> {
    serde_json::from_value(stubbed(raw(args, 0, "root")?, "iter()")?).map_err(|wrong| NotAsked(wrong.to_string()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let node = || -> Result<Node, NotAsked> { args.read(0, "node", None) };
    match name {
        "named" => answer(phone::named(&said(args, 0, "device")?)),
        "step" => answer(phone::step(&map(args, 0, "given")?)),
        "_box" => answer(phone::rect(&node()?)),
        "_words" => got(phone::words(&node()?).collect::<Vec<_>>()),
        "_touched" => got(phone::touched(&node()?)),
        "_field" => got(phone::field(&node()?)),
        "_shown" => answer(phone::shown(args.texts(0, "words")?)),
        "_lines" => answer(phone::lines(&iterated(args)?)),
        "_typed" => answer(phone::typed(&iterated(args)?)),
        "_risky" => {
            let nodes: Vec<Node> = args.read(0, "nodes", None)?;
            answer(phone::risky(&nodes.iter().collect::<Vec<_>>()))
        }
        "_near" => got(phone::near(args.read::<Rect>(0, "at", None)?, args.read::<Rect>(1, "to", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
