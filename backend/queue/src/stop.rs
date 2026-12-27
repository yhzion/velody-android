//! Stopping (design 4.5 step 5, 6.1): only a committed cancellation stops a unit, by its
//! full recorded name; a stop that was sent proves nothing, the settle does. Here is the one
//! place that talks to `systemctl`.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::Command;
use tracing::warn;

use crate::sched::Runner;
use crate::settle::{Unit, unit_stopped};
use crate::store::reads::Unsettled;
use crate::store::rules::Now;
use crate::store::{Event, State};

/// How long an answer of `systemctl` is waited for; the loop waits with it, nothing else.
const CALL_LIMIT: Duration = Duration::from_secs(20);

/// `systemctl --user`, its standard output. `None` is no answer: it failed, it could not be
/// started, or it said nothing in time; nothing follows from that.
pub(crate) async fn systemctl(args: &[&str]) -> Option<Vec<u8>> {
    let mut call = Command::new("systemctl");
    call.arg("--user").args(args);
    call.stdin(Stdio::null()).kill_on_drop(true);
    // For the log: what was asked, without the unit names.
    let verb = args.iter().find(|a| !a.starts_with('-')).copied();
    let verb = verb.unwrap_or_default();
    match tokio::time::timeout(CALL_LIMIT, call.output()).await {
        Ok(Ok(answer)) if answer.status.success() => return Some(answer.stdout),
        Ok(Ok(answer)) => warn!("systemctl {verb}: {}", answer.status),
        Ok(Err(e)) => warn!("systemctl {verb}: {e}"),
        Err(_) => warn!("systemctl {verb}: no answer in {CALL_LIMIT:?}"),
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Stop,
    Kill,
}

/// What the loaded, not yet stopped unit of a `cancelling` attempt is due. `overdue` is the
/// time one escalation period ago: the kill follows the accepted stop (or the cancel, if
/// none was accepted), then the last kill, by that much.
fn action(item: &Unsettled, overdue: &str) -> Option<Action> {
    let sent = item.stop_sent_at.as_ref();
    let last = item.stop_escalated_at.as_ref().or(sent);
    let last = last.or(item.cancel_at.as_ref());
    // Stored times are whole seconds: strictly earlier is never too soon.
    if last.is_some_and(|at| at.as_str() < overdue) {
        Some(Action::Kill)
    } else {
        sent.is_none().then_some(Action::Stop)
    }
}

pub(crate) async fn carry_out(
    run: &Arc<Runner>,
    items: &[Unsettled],
    shown: &HashMap<String, Unit>,
) {
    let now = Now::take().0;
    let overdue = Now(now.saturating_sub(run.settings.times.stop_escalate)).text();
    for item in items.iter().filter(|i| i.state == State::Cancelling) {
        // No answer and `not-found` are nothing to send to; a unit that appears later is.
        let unit = shown.get(&item.unit);
        if matches!(unit, None | Some(Unit::Absent)) || unit_stopped(unit, false) {
            continue;
        }
        match action(item, &overdue) {
            // Accepted means queued: a plain `stop` would return only when the unit has
            // stopped, and no escalation could follow.
            Some(Action::Stop) => {
                let stop = ["--no-block", "stop", &item.unit];
                if systemctl(&stop).await.is_some() {
                    run.report(&item.job, Event::StopSent {});
                }
            }
            // Committed first; a kill that fails is followed by the next one.
            Some(Action::Kill) => {
                if run.report(&item.job, Event::StopOverdue {}).is_none() {
                    continue;
                }
                systemctl(&["kill", "-s", "KILL", "--kill-who=all", &item.unit]).await;
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancelling(sent: Option<&str>, escalated: Option<&str>) -> Unsettled {
        Unsettled {
            job: "q".into(),
            n: 1,
            state: State::Cancelling,
            strict: false,
            unit: "vqt-q-a1".into(),
            boot_id: "boot".into(),
            claim: None,
            effect_n: None,
            keyed: None,
            cancel_at: Some("2026-01-01T00:00:00Z".into()),
            stop_sent_at: sent.map(Into::into),
            stop_escalated_at: escalated.map(Into::into),
        }
    }

    #[test]
    fn a_stop_once_then_a_kill_every_period() {
        let early = "2026-01-01T00:00:00Z";
        let sent = Some("2026-01-01T00:00:10Z");
        let later = "2026-01-01T00:00:11Z";
        assert_eq!(action(&cancelling(None, None), early), Some(Action::Stop));
        assert_eq!(action(&cancelling(sent, None), early), None);
        assert_eq!(action(&cancelling(sent, None), later), Some(Action::Kill));
        // Never accepted: the period runs from the cancel.
        assert_eq!(action(&cancelling(None, None), later), Some(Action::Kill));
        let killed = cancelling(sent, Some("2026-01-01T00:00:40Z"));
        assert_eq!(action(&killed, later), None);
    }
}
