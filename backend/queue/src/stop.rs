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

/// `systemctl --user`, its standard output. `None` is no answer: it failed, could not be
/// started, exceeded the output bound, or did not finish in time.
pub(crate) async fn systemctl(args: &[&str]) -> Option<Vec<u8>> {
    let mut call = Command::new("systemctl");
    call.arg("--user").args(args);
    call.stdin(Stdio::null());
    // For the log: what was asked, without the unit names.
    let verb = args.iter().find(|a| !a.starts_with('-')).copied();
    let verb = verb.unwrap_or_default();
    systemctl_answer(call, verb).await
}

async fn systemctl_answer(mut call: Command, verb: &str) -> Option<Vec<u8>> {
    match crate::sys::tokio_bounded_output(&mut call, CALL_LIMIT).await {
        Ok((status, stdout)) if status.success() => return Some(stdout),
        Ok((status, _)) => warn!("systemctl {verb}: {status}"),
        Err(e) => warn!("systemctl {verb}: {e}"),
    }
    None
}

/// Whether the kill is due in this pass, after the stop it asked, if it asked one: until a
/// stop is accepted every pass asks first. `accepted`: this pass's was taken, so its period
/// begins. `overdue` is the time one escalation period ago: the kill follows the accepted
/// stop (the cancel while none is accepted), then the last kill, by that much.
fn kill_due(item: &Unsettled, accepted: bool, overdue: &str) -> bool {
    let last = item.stop_escalated_at.as_ref();
    let last = last.max(item.stop_sent_at.as_ref());
    let last = last.or(item.cancel_at.as_ref());
    // Stored times are whole seconds: strictly earlier is never too soon.
    !accepted && last.is_some_and(|at| at.as_str() < overdue)
}

pub(crate) async fn carry_out(
    run: &Arc<Runner>,
    items: &[Unsettled],
    shown: &HashMap<String, Unit>,
) {
    let now = Now::take().0;
    let overdue = Now(now.saturating_sub(run.settings.times.stop_escalate)).text();
    for item in items.iter().filter(|i| i.state == State::Cancelling) {
        // 4.6, 9.6: degradation and shutdown authorize no new stops.
        if run.stopping() || run.degraded() {
            return;
        }
        if !stoppable(shown.get(&item.unit)) {
            continue;
        }
        // Accepted means queued: a plain `stop` would return only when the unit has
        // stopped, and no escalation could follow.
        let mut accepted = false;
        if item.stop_sent_at.is_none() {
            let stop = ["--no-block", "stop", &item.unit];
            accepted = systemctl(&stop).await.is_some();
            if accepted {
                run.report(&item.job, Event::StopSent {});
            }
        }
        // Committed first; a kill that fails is followed by the next one.
        if kill_due(item, accepted, &overdue)
            && run.report(&item.job, Event::StopOverdue {}).is_some()
            && !run.stopping()
            && !run.degraded()
        {
            systemctl(&["kill", "-s", "KILL", "--kill-who=all", &item.unit]).await;
        }
    }
}

/// Whether there is something to send to: not on silence, not to a unit that is absent or
/// stopped. One that appears later is.
fn stoppable(shown: Option<&Unit>) -> bool {
    !matches!(shown, None | Some(Unit::Absent)) && !unit_stopped(shown, false)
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
            launched_at: None,
            effect_n: None,
            keyed: None,
            cancel_at: Some("2026-01-01T00:00:00Z".into()),
            stop_sent_at: sent.map(Into::into),
            stop_escalated_at: escalated.map(Into::into),
        }
    }

    #[test]
    fn a_kill_follows_by_a_period_and_never_the_stop_of_its_pass() {
        let early = "2026-01-01T00:00:00Z";
        let sent = Some("2026-01-01T00:00:10Z");
        let later = "2026-01-01T00:00:11Z";
        // Never accepted: the period runs from the cancel, and this pass has asked.
        assert!(!kill_due(&cancelling(None, None), false, early));
        assert!(kill_due(&cancelling(None, None), false, later));
        // Accepted just now, however old the cancellation.
        assert!(!kill_due(&cancelling(None, None), true, later));
        assert!(!kill_due(&cancelling(sent, None), false, early));
        assert!(kill_due(&cancelling(sent, None), false, later));
        let killed = cancelling(sent, Some("2026-01-01T00:00:40Z"));
        assert!(!kill_due(&killed, false, later));
        // A stop accepted after a kill starts the period again.
        let accepted_late = cancelling(Some("2026-01-01T00:00:50Z"), Some(early));
        assert!(!kill_due(&accepted_late, false, later));
    }

    #[test]
    fn nothing_is_sent_on_silence_or_to_a_unit_that_is_not_there() {
        assert!(!stoppable(None));
        assert!(!stoppable(Some(&Unit::Absent)));
        let invocation = String::new();
        assert!(stoppable(Some(&Unit::Up { invocation })));
    }

    /// An exit status of `systemctl` that is not 0 is no answer. The verb is none it knows.
    #[tokio::test]
    async fn a_call_that_failed_is_no_answer() {
        assert_eq!(systemctl(&["vqt-no-such-verb"]).await, None);
    }

    #[tokio::test]
    async fn systemctl_rejects_stdout_past_the_four_mib_bound() {
        let at_limit = 4 * 1024 * 1024;
        let answer = |bytes: usize| {
            let mut command = Command::new("head");
            command.args(["-c", &bytes.to_string(), "/dev/zero"]);
            command
        };
        let exact = systemctl_answer(answer(at_limit), "fixture").await;
        let over = systemctl_answer(answer(at_limit + 1), "fixture").await;
        // The restore command asks without a runtime.
        let [alone, alone_over] = [at_limit, at_limit + 1].map(|bytes| {
            let mut call = std::process::Command::new("head");
            call.args(["-c", &bytes.to_string(), "/dev/zero"])
                .stdout(Stdio::piped());
            crate::sys::capture_within(&mut call, Duration::from_secs(5))
        });
        assert_eq!(
            [exact, over, alone, alone_over].map(|answer| answer.map(|bytes| bytes.len())),
            [Some(at_limit), None, Some(at_limit), None],
            "systemctl rejects stdout exceeding four MiB"
        );
    }
}
