use std::time::Duration;

use super::collect::{Options, collect_with};
use super::spec::{Actor, CollectSpec, Collected, Exit, OutError, StopPolicy};
use super::sys::Process;

#[derive(Default)]
pub struct GroupSpec {
    pub collect: CollectSpec,
    pub stop: StopPolicy,
    pub pdeathsig: bool,
    pub cancel: Option<Duration>,
}

pub async fn run_group(spec: &GroupSpec) -> Result<Collected, OutError> {
    let actor = Actor::new("run.group", &spec.collect.command);
    let opts = Options { group: Some(spec.stop), pdeathsig: spec.pdeathsig, cancel: spec.cancel, ..Options::default() };
    collect_with(&spec.collect, &spec.collect.command, opts, actor).await.map_err(|e| actor.error(e))
}

pub(crate) async fn stop_group(p: &mut Process, policy: StopPolicy) -> Result<Exit, OutError> {
    if let StopPolicy::TermThenKill { grace } = policy {
        p.term()?;
        if let Ok(exited) = tokio::time::timeout(grace, p.exited()).await {
            exited?;
        }
    }
    // If TERM ended the leader, skip the rest of the grace, not cleanup of
    // surviving members. The zombie still reserves the group ID until wait.
    p.kill_and_wait().await
}
