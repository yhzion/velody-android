//! Candidate-only checks. Neither a role's edge tolerance nor a short pose bridge supplies a measurement.

use super::{Actor, Manifest, Recovered, Refused, actor_of, at, refused};
use std::ops::Range;

fn coverage(who: &str, mut keys: Range<usize>, present: impl Fn(usize) -> bool, what: &str) -> Result<(), Refused> {
    if let Some(from) = keys.find(|&i| !present(i)) {
        let till = keys.find(|&i| present(i)).unwrap_or(keys.end);
        return Err(refused(format!("{who}: no {what} from {from} to {till}")));
    }
    Ok(())
}

/// A long dropout can resemble an exit in a wide shot. Check the entire declared dance, including both edges.
pub(super) fn required(manifest: &Manifest, recovered: &Recovered) -> Result<(), Refused> {
    for role in manifest.roles.iter().map(|claim| &claim.role).filter(|role| role.role == "dance") {
        let from = usize::try_from(role.time.from).unwrap_or(0);
        let till = usize::try_from(role.time.till).unwrap_or(0);
        for who in &role.members {
            let actor = actor_of(recovered, who).ok_or_else(|| refused(format!("{who}: missing dancer")))?;
            coverage(who, from..till, |i| at(&actor.track, i) > 0, "appearance")?;
        }
    }
    Ok(())
}

/// The body reader may discard a piece even though the floor and some joints were visible.
pub(super) fn supported(who: &str, actor: &Actor, known: &[bool]) -> Result<(), Refused> {
    coverage(
        who,
        0..actor.track.len(),
        |i| at(&actor.track, i) <= 0 || (at(&actor.observed, i) && !at(&actor.interpolated, i) && at(known, i)),
        "observed place and body",
    )
}
