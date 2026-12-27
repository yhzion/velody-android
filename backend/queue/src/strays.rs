//! Strays (design 4.4): a unit of ours without a current unsettled attempt. Looked for before
//! every start and every `stray_every`; while one is there its resource takes no start. It is
//! stopped by its full name, and only after a limit that names its invocation is committed.
//! Ours is a unit with our shape of name that works in its attempt's folder; what only looks
//! alike is left alone. A listing that cannot be had or read blocks every start.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tracing::warn;

use crate::launch::{REVOKED, attempt_folder};
use crate::sched::Runner;
use crate::settle::{self, Unit, unit_stopped};
use crate::stop;
use crate::store::rules::{Now, fits};
use crate::store::{self, reads};

const ALL: [&str; 4] = ["gpu0", "gpu1", "cpu1", "cpu2"];

/// What one pass leaves the next; the limits themselves are in the file.
pub(crate) struct Watch {
    /// When the units were last looked at, and whether a stray was there then.
    looked: Option<Instant>,
    present: bool,
    /// The invocation and time of the last accepted stop or kill of each stray.
    sent: HashMap<String, (String, Instant)>,
}

impl Watch {
    pub(crate) fn new(has_workers: bool) -> Self {
        // Also look on startup when there is a backend. A door without workers still
        // runs the periodic sweep, even though it has no new starts to check.
        Self {
            looked: (!has_workers).then(Instant::now),
            present: false,
            sent: HashMap::new(),
        }
    }
}

#[derive(Deserialize)]
struct Listed {
    unit: String,
}

struct Stray {
    unit: String,
    invocation: String,
    folder: PathBuf,
    fenced: bool,
    blocks: &'static [&'static str],
}

/// The job and number in a unit's name: exactly `<prefix>-q-<32 hex>-a<n>.service`.
fn named<'a>(prefix: &str, unit: &'a str) -> Option<(&'a str, i64)> {
    name_parts(prefix, unit.strip_suffix(".service")?)
}

fn name_parts<'a>(prefix: &str, unit: &'a str) -> Option<(&'a str, i64)> {
    let rest = unit.strip_prefix(prefix)?.strip_prefix('-')?;
    let (job, number) = rest.rsplit_once("-a")?;
    let hex = job.strip_prefix("q-")?;
    let plain = number.bytes().all(|b| b.is_ascii_digit()) && !number.starts_with('0');
    let id = hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (id && plain).then(|| number.parse().ok().map(|n| (job, n)))?
}

/// Only recover or stop attempts whose recorded unit belongs to this runner (4.4).
pub(crate) fn owns(run: &Runner, item: &reads::Unsettled) -> bool {
    name_parts(run.settings.prefix.as_str(), &item.unit) == Some((&item.job, item.n))
}

/// What a stray blocks: its attempt's resource, everything when that is not known.
fn blocks(holder: Option<(Option<i64>, bool)>) -> &'static [&'static str] {
    let known = holder.map_or(&[][..], |(gpu, effect)| fits(effect, gpu));
    if known.is_empty() { &ALL } else { known }
}

#[derive(Debug, PartialEq, Eq)]
enum Send {
    Stop,
    Kill,
}

/// `since`: this process's last send to the unit. `overdue`: the committed limit is more
/// than a period old. A stop is asked before any kill, a restart included; after that one
/// call a period.
fn to_send(since: Option<Duration>, overdue: bool, period: Duration) -> Option<Send> {
    match since {
        Some(since) if since < period => None,
        Some(_) if overdue => Some(Send::Kill),
        _ => Some(Send::Stop),
    }
}

/// The strays that are there now. `None`: it cannot be told.
async fn look(run: &Arc<Runner>) -> Option<Vec<Stray>> {
    let prefix = run.settings.prefix.as_str();
    let list = [
        "list-units",
        "--all",
        "--no-legend",
        "--output=json",
        "--type=service",
    ];
    let listing = stop::systemctl(&list).await?;
    let listed: Vec<Listed> = serde_json::from_slice(&listing)
        .inspect_err(|e| warn!("the list of units cannot be read: {e}"))
        .ok()?;
    // Read after the listing: what is current now is nobody's stray.
    let current = run.with_logged(|conn| reads::unsettled(conn))?;
    let others: Vec<(&str, &str, i64, PathBuf)> = listed
        .iter()
        .filter_map(|listed| {
            let (job, n) = named(prefix, &listed.unit)?;
            if current
                .iter()
                .any(|i| i.job == job && i.n == n && owns(run, i))
            {
                return None;
            }
            let unit = listed.unit.strip_suffix(".service")?;
            Some((unit, job, n, attempt_folder(&run.settings.home, job, n)))
        })
        .collect();
    if others.is_empty() {
        return Some(Vec::new());
    }
    let asked: Vec<(&str, PathBuf)> = others
        .iter()
        .map(|(unit, _, _, folder)| (*unit, folder.clone()))
        .collect();
    let shown = settle::show(&asked).await;
    let mut strays = Vec::new();
    for (unit, job, n, folder) in others {
        // One that did not answer is not one that is not there.
        let state = shown.get(unit)?;
        let Some(invocation) = state.invocation() else {
            continue;
        };
        if unit_stopped(Some(state), false) {
            continue;
        }
        let holder = run.with_logged(|conn| reads::holder(conn, job, n))?;
        strays.push(Stray {
            unit: unit.to_owned(),
            invocation: invocation.to_owned(),
            fenced: matches!(settle::claim_of(&folder), Ok(Some(claim)) if claim == REVOKED),
            folder,
            blocks: blocks(holder),
        });
    }
    Some(strays)
}

/// Commits the limit of a stray and then, when it is time, sends by the unit's full name.
async fn stop_one(run: &Arc<Runner>, stray: &Stray) {
    let unit = stray.unit.as_str();
    let limit =
        |conn: &mut _| store::limit_stray(conn, unit, &stray.invocation, &Now::take().text());
    let Some(due) = run.with_logged(limit) else {
        return;
    };
    let period = run.settings.times.stop_escalate;
    let overdue = due < Now(Now::take().0.saturating_sub(period)).text();
    // Its revoked claim will normally stop the late unit without our help.
    if stray.fenced && !overdue {
        return;
    }
    let since = run
        .strays()
        .sent
        .get(unit)
        .and_then(|(invocation, at)| (invocation == &stray.invocation).then(|| at.elapsed()));
    let Some(send) = to_send(since, overdue, Duration::from_secs(period)) else {
        return;
    };
    if run.stopping() || run.degraded() {
        return;
    }
    let shown = settle::show(&[(unit, stray.folder.clone())]).await;
    let state = shown.get(unit);
    if stray.invocation.is_empty()
        || state.and_then(Unit::invocation) != Some(stray.invocation.as_str())
        || unit_stopped(state, false)
    {
        return;
    }
    // systemctl acts by name, not invocation: replacement between this answer and the
    // send is still possible because systemd offers no conditional stop or kill here.
    if run.stopping() || run.degraded() {
        return;
    }
    warn!("{unit} is a stray: {send:?}");
    let args: &[&str] = match send {
        Send::Stop => &["--no-block", "stop", unit],
        Send::Kill => &["kill", "-s", "KILL", "--kill-who=all", unit],
    };
    if stop::systemctl(args).await.is_some() {
        run.strays()
            .sent
            .insert(unit.to_owned(), (stray.invocation.clone(), Instant::now()));
    }
}

/// 4.4: the resources no start may take; `None` blocks all of them, the listing is not to
/// be had. `wanted`: a start waits for the answer.
pub(crate) async fn blocked_resources(
    run: &Arc<Runner>,
    wanted: bool,
) -> Option<Vec<&'static str>> {
    if run.stopping() || run.degraded() {
        return None;
    }
    {
        let watch = run.strays();
        let every = run.settings.times.stray_every;
        if !wanted && !watch.present && watch.looked.is_some_and(|at| at.elapsed() < every) {
            return Some(Vec::new());
        }
    }
    let strays = look(run).await?;
    let units: Vec<&str> = strays.iter().map(|s| s.unit.as_str()).collect();
    {
        let mut watch = run.strays();
        watch.looked = Some(Instant::now());
        watch.present = !strays.is_empty();
        watch.sent.retain(|unit, _| units.contains(&unit.as_str()));
    }
    // The limit of a unit that is gone has done its work.
    run.with_logged(|conn| store::keep_strays(conn, &units));
    for stray in &strays {
        stop_one(run, stray).await;
    }
    Some(
        strays
            .iter()
            .flat_map(|s| s.blocks.iter().copied())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_shape_of_a_name_is_ours() {
        let job = format!("q-{}", "0a".repeat(16));
        let unit = format!("vqt-x-{job}-a12.service");
        assert_eq!(named("vqt-x", &unit), Some((job.as_str(), 12)));
        for other in [
            format!("vqt-x-{job}-a12"),
            format!("vqt-x-{job}-a012.service"),
            format!("vqt-x-{job}-a+1.service"),
            format!("vqt-x-{job}-a0.service"),
            format!("vqt-x-more-{job}-a1.service"),
            format!("vqt-y-{job}-a1.service"),
            format!("vqt-x-q-{}-a1.service", "g".repeat(32)),
            format!("vqt-x-q-{}-a1.service", "a".repeat(31)),
            "vqt-x-misc-1.service".to_owned(),
        ] {
            assert_eq!(named("vqt-x", &other), None, "{other}");
        }
    }

    #[test]
    fn a_stray_of_an_unknown_resource_blocks_every_one() {
        assert_eq!(blocks(Some((Some(1), false))), ["gpu1"]);
        assert_eq!(blocks(Some((Some(0), true))), ["cpu1", "cpu2"]);
        assert_eq!(blocks(Some((None, false))), ["cpu1", "cpu2"]);
        assert_eq!(blocks(Some((Some(7), false))), ALL);
        assert_eq!(blocks(None), ALL);
    }

    #[test]
    fn a_stray_is_asked_to_stop_before_it_is_killed_and_not_in_a_loop() {
        let period = Duration::from_secs(30);
        let (short, long) = (Some(Duration::from_secs(1)), Some(period));
        assert_eq!(to_send(None, true, period), Some(Send::Stop));
        assert_eq!(to_send(short, true, period), None);
        assert_eq!(to_send(long, false, period), Some(Send::Stop));
        assert_eq!(to_send(long, true, period), Some(Send::Kill));
    }
}
