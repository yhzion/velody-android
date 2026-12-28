//! Settling (design 4.5 step 4, 4.3, 4.4, 7): the fence, then the question to systemd, the
//! proof that the unit is stopped, the records, one commit. The rules that decide are pure:
//! [`stopped`], [`meaning`] and [`classify`].

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tracing::warn;

use crate::db::DegradedReason;
use crate::launch::{self, REVOKED, Step, attempt_folder};
use crate::sched::Runner;
use crate::stop;
use crate::store::reads::{self, Unsettled};
use crate::store::rules::valid_proposal;
use crate::store::table::{Exit, JsonText, Proposed, Receipt, ReceiptState, Report, Source};
use crate::store::{Event, State};
use crate::{degraded, helpers};

const CGROUPS: &str = "/sys/fs/cgroup";
/// No record of ours comes near this; a longer one says nothing.
const MAX_RECORD: u64 = 1 << 20;

/// What systemd says of a unit that answered; a loaded one with the invocation it runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Absent,
    /// `inactive` or `failed`; its processes are still to be looked for.
    Down {
        cgroup: String,
        invocation: String,
    },
    Up {
        invocation: String,
    },
}

impl Unit {
    pub(crate) fn invocation(&self) -> Option<&str> {
        match self {
            Self::Absent => None,
            Self::Up { invocation } | Self::Down { invocation, .. } => Some(invocation),
        }
    }
}

/// The blocks of `systemctl show` for the units asked, each with its attempt folder. A unit
/// without a whole block has not answered. 4.4: a loaded one that works in another folder
/// is not ours, so for the attempt it is absent.
fn read_shown(text: &str, ours: &[(&str, PathBuf)]) -> HashMap<String, Unit> {
    if !text.ends_with('\n') {
        return HashMap::new();
    }
    let block = |block: &str| {
        let line = |name: &str| {
            block
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        };
        let id = line("Id")?;
        let name = id.strip_suffix(".service").unwrap_or(id);
        let (_, folder) = ours.iter().find(|(unit, _)| *unit == name)?;
        let directory = line("WorkingDirectory")?;
        let cgroup = line("ControlGroup")?;
        let invocation = line("InvocationID")?;
        let unit = match (line("LoadState")?, line("ActiveState")?) {
            ("not-found", _) => Unit::Absent,
            _ if Path::new(directory) != folder => {
                warn!("{name} works in another folder: it is not ours and is left alone");
                Unit::Absent
            }
            (_, "inactive" | "failed") => Unit::Down {
                cgroup: cgroup.to_owned(),
                invocation: invocation.to_owned(),
            },
            _ => Unit::Up {
                invocation: invocation.to_owned(),
            },
        };
        Some((name.to_owned(), unit))
    };
    text.split("\n\n").filter_map(block).collect()
}

/// One question for all the units named; no answer leaves all of them out.
pub(crate) async fn show(ours: &[(&str, PathBuf)]) -> HashMap<String, Unit> {
    let properties = "Id,LoadState,ActiveState,ControlGroup,WorkingDirectory,InvocationID";
    let mut args = vec!["show", "--all", "-p", properties];
    args.extend(ours.iter().map(|(unit, _)| *unit));
    stop::systemctl(&args)
        .await
        .and_then(|text| {
            std::str::from_utf8(&text)
                .ok()
                .map(|text| read_shown(text, ours))
        })
        .unwrap_or_default()
}

/// Whether the cgroup or one below it holds a process; one that is gone holds none.
fn occupied(folder: &Path) -> io::Result<bool> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    match fs::read(folder.join("cgroup.procs")) {
        Ok(procs) if !procs.is_empty() => return Ok(true),
        Err(e) if !gone(&e) => return Err(e),
        _ => {}
    }
    let below = match fs::read_dir(folder) {
        Err(e) if gone(&e) => return Ok(false),
        below => below?,
    };
    for entry in below {
        let entry = entry?;
        if entry.file_type()?.is_dir() && occupied(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn cgroup_occupied(cgroup: &str) -> Option<bool> {
    if cgroup.is_empty() {
        return Some(false);
    }
    occupied(&PathBuf::from(format!("{CGROUPS}{cgroup}"))).ok()
}

/// 4.4: `not-found`, or `inactive`/`failed` with an empty cgroup. An earlier boot needs no
/// answer; otherwise no answer is neither stopped nor absent.
pub(crate) fn stopped(
    shown: Option<&Unit>,
    earlier_boot: bool,
    occupied: impl FnOnce(&str) -> Option<bool>,
) -> bool {
    match shown {
        _ if earlier_boot => true,
        Some(Unit::Absent) => true,
        Some(Unit::Down { cgroup, .. }) => occupied(cgroup) == Some(false),
        Some(Unit::Up { .. }) | None => false,
    }
}

pub(crate) fn unit_stopped(shown: Option<&Unit>, earlier_boot: bool) -> bool {
    stopped(shown, earlier_boot, cgroup_occupied)
}

/// The content of `claim`: `None` when there is none.
pub(crate) fn claim_of(folder: &Path) -> io::Result<Option<String>> {
    let Some(held) = record(folder, "claim")? else {
        return Ok(None);
    };
    let claim = std::str::from_utf8(&held)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        .trim();
    if claim.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty or invalid claim",
        ));
    }
    Ok(Some(claim.to_owned()))
}

/// 4.2: the job folder's `revoked`, linked to `claim` without replacement. It only keeps a
/// number from running; a run that was first keeps its claim.
fn fence(home: &Path, job: &str, n: i64) -> io::Result<()> {
    let (job_folder, folder) = launch::make_folders(home, job, n)?;
    match fs::hard_link(job_folder.join(REVOKED), folder.join("claim")) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    helpers::sync_dir(&folder)?;
    launch::sync_above(home, &job_folder)
}

/// What closes the number of an attempt.
#[derive(Debug, PartialEq, Eq)]
enum Closed {
    /// The fence holds the claim: the attempt never ran.
    Fenced,
    /// It ran; the run's claim, where it is known.
    Ran(Option<String>),
}

/// 4.5 step 4: the job stands in `running`, or `systemd-run` said yes before it was
/// cancelled. Either says that the attempt has run, its claim known or not.
fn has_run(item: &Unsettled) -> bool {
    item.state == State::Running || item.launched_at.is_some()
}

/// Closes the number, fencing it first when no call for it is to come. `held`: the claim in
/// the database; `ran`: [`has_run`]. `None`: open or not to be read, and nothing is asked
/// of systemd yet.
fn close(
    home: &Path,
    job: &str,
    n: i64,
    held: Option<String>,
    ran: bool,
    open: bool,
    flight: Option<bool>,
) -> io::Result<Option<Closed>> {
    // An attempt that has run is never fenced, whatever became of its folder.
    if held.is_some() {
        return Ok(Some(Closed::Ran(held)));
    }
    let folder = attempt_folder(home, job, n);
    if ran {
        // A claim that cannot be read stays unknown; the launch has said so in the log.
        return Ok(Some(Closed::Ran(claim_of(&folder).unwrap_or_default())));
    }
    match launch::folder_step(&folder, open, flight) {
        Step::Launch | Step::Leave => return Ok(None),
        Step::Fence => fence(home, job, n)?,
        Step::Settle => {}
    }
    Ok(claim_of(&folder)?.map(|claim| match claim.as_str() {
        REVOKED => Closed::Fenced,
        _ => Closed::Ran(Some(claim)),
    }))
}

/// A record of the folder. `None` when there is none; what is no file of a sane size reads
/// as empty, which no record is. Any other failure, a link among them, is an error:
/// unreadable is not missing.
fn record(folder: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let file = match helpers::open_record(&folder.join(name)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let mut content = Vec::new();
    if let Some(file) = file {
        file.take(MAX_RECORD + 1).read_to_end(&mut content)?;
    }
    if content.len() as u64 > MAX_RECORD {
        // 8.2: the job's id and the attempt's number, no path.
        let job = folder
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default();
        let attempt = folder.file_name().unwrap_or_default();
        warn!("{job:?} {attempt:?}: {name} is over 1 MiB and is not read");
        content.clear();
    }
    Ok(Some(content))
}

/// The codes of `failure.json` (8.2); another word is no code.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WorkerCode {
    NoLines,
    WriterFailed,
    VoicesFailed,
    FfmpegFailed,
    NothingToTell,
    PayloadChanged,
    PayloadLost,
    DiskFull,
}

/// Why an attempt did not succeed (6.4).
#[derive(Debug, Clone, Copy)]
enum Code<'a> {
    Worker(WorkerCode),
    OomKill,
    Timeout,
    Stopped,
    Killed(&'a str),
    Coredump,
    Exit(u8),
    RetryLater,
    NoResult,
    BadProposal,
    Lost,
    NotApplied,
}

impl fmt::Display for Code<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use WorkerCode as W;
        f.write_str(match self {
            Code::Worker(W::NoLines) => "no_lines",
            Code::Worker(W::WriterFailed) => "writer_failed",
            Code::Worker(W::VoicesFailed) => "voices_failed",
            Code::Worker(W::FfmpegFailed) => "ffmpeg_failed",
            Code::Worker(W::NothingToTell) => "nothing_to_tell",
            Code::Worker(W::PayloadChanged) => "payload_changed",
            Code::Worker(W::PayloadLost) => "payload_lost",
            Code::Worker(W::DiskFull) => "disk_full",
            Code::OomKill => "oom_kill",
            Code::Timeout => "timeout",
            Code::Stopped => "stopped",
            Code::Killed(signal) => return write!(f, "killed_{signal}"),
            Code::Coredump => "coredump",
            Code::Exit(status) => return write!(f, "exit_{status}"),
            Code::RetryLater => "retry_later",
            Code::NoResult => "no_result",
            Code::BadProposal => "bad_proposal",
            Code::Lost => "lost",
            Code::NotApplied => "not_applied",
        })
    }
}

/// The table of 4.3.
#[derive(Debug)]
enum Meaning<'a> {
    Done,
    Retry(Code<'a>),
    Fatal(Code<'a>),
    /// Not a record the table knows: as good as none.
    Unusable,
}

fn meaning(exit: &Exit) -> Meaning<'_> {
    use Meaning::{Done, Fatal, Retry, Unusable};
    let result = exit.result.as_deref().unwrap_or_default();
    let code = exit.code.as_deref().unwrap_or_default();
    let status = exit.status.as_deref().unwrap_or_default();
    let name = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'+';
    match (result, code, status) {
        ("oom-kill", ..) => Retry(Code::OomKill),
        (_, "exited", "75") => Retry(Code::RetryLater),
        ("success", "exited", "0") => Done,
        ("signal", "killed", s) if !s.is_empty() && s.bytes().all(name) => Retry(Code::Killed(s)),
        // Without code and status when `ExecStartPre` crashed.
        ("core-dump", ..) => Retry(Code::Coredump),
        ("timeout", ..) => Retry(Code::Timeout),
        ("success", "killed", "TERM" | "HUP" | "INT" | "PIPE" | "KILL") => Retry(Code::Stopped),
        ("exit-code", "exited", s) => s.parse().map_or(Unusable, |s| Fatal(Code::Exit(s))),
        _ => Unusable,
    }
}

/// What the attempt left. `proposal` is `Some(None)` for a file that is no proposal.
#[derive(Debug, Default)]
struct Records {
    exit: Option<Exit>,
    result: Option<Value>,
    proposal: Option<Option<Vec<Proposed>>>,
    receipt: Option<Receipt>,
    code: Option<WorkerCode>,
}

fn read_records(folder: &Path) -> io::Result<Records> {
    fn parsed<T: DeserializeOwned>(content: &Option<Vec<u8>>) -> Option<T> {
        serde_json::from_slice(content.as_deref()?).ok()
    }
    #[derive(Deserialize)]
    struct Proposal {
        effects: Vec<Proposed>,
    }
    #[derive(Deserialize)]
    struct Failure {
        code: WorkerCode,
    }
    let proposal = record(folder, "proposal.json")?;
    Ok(Records {
        exit: parsed::<Exit>(&record(folder, "exit.json")?).filter(|e| e.result.is_some()),
        result: parsed(&record(folder, "result.json")?),
        proposal: proposal
            .is_some()
            .then(|| parsed::<Proposal>(&proposal).map(|p| p.effects)),
        receipt: parsed(&record(folder, "receipt.json")?),
        code: parsed::<Failure>(&record(folder, "failure.json")?).map(|f| f.code),
    })
}

/// What of the job decides beside the records.
#[derive(Debug, Clone, Copy)]
struct Case {
    n: i64,
    cancelling: bool,
    strict: bool,
    /// Of an effect attempt: the effect's number and whether its receiver is keyed.
    effect: Option<(i64, bool)>,
}

/// The recovery event of a stopped attempt (4.3, 7). `revoked`: the fence holds the claim.
fn classify(case: Case, revoked: bool, records: Records) -> Event {
    let mut report = Report {
        attempt: case.n,
        ..Report::default()
    };
    if revoked {
        return Event::NeverRan(report);
    }
    let meaning = records.exit.as_ref().map_or(Meaning::Unusable, meaning);
    let own = records.code.map(Code::Worker);
    let code = |named: Code| Some(own.unwrap_or(named).to_string());
    // 4.3: what the attempt left stays on it, whatever its end means. 8.1: of a strict one
    // only the marker is a result; its text stays on tmpfs.
    report.exit = records.exit.clone();
    report.result = records
        .result
        .filter(|r| r.is_object() && (!case.strict || *r == json!({"location": "tmpfs"})))
        .map(|r| JsonText(r.to_string()));
    if let Some((number, keyed)) = case.effect {
        // A decisive receipt comes before the exit record.
        match records.receipt.filter(|r| r.n == number) {
            Some(r) if r.state == ReceiptState::Applied && r.source == Source::Receiver => {
                report.receipt = Some(r);
                return Event::ExitOk(report);
            }
            Some(r) if r.state == ReceiptState::NotApplied => {
                report.code = match r.source {
                    Source::Receiver => Some(Code::NotApplied.to_string()),
                    Source::Local => code(Code::Worker(WorkerCode::PayloadLost)),
                };
                report.receipt = Some(r);
                return Event::ExitFatal(report);
            }
            _ => {}
        }
        // 7: sent again only on a retryable end of a keyed receiver.
        let safe = keyed && !case.cancelling;
        return match meaning {
            Meaning::Retry(named) if safe => {
                report.code = code(named);
                Event::ExitRetryable(report)
            }
            Meaning::Unusable if safe => {
                report.code = code(Code::Lost);
                Event::AttemptLost(report)
            }
            Meaning::Done | Meaning::Retry(_) | Meaning::Fatal(_) | Meaning::Unusable => {
                report.effect = Some(number);
                Event::EffectUnknown(report)
            }
        };
    }
    match meaning {
        Meaning::Unusable if case.cancelling => Event::StopConfirmed(report),
        Meaning::Unusable => {
            report.code = code(Code::Lost);
            Event::AttemptLost(report)
        }
        Meaning::Retry(named) => {
            report.code = code(named);
            Event::ExitRetryable(report)
        }
        Meaning::Fatal(named) => {
            report.code = code(named);
            Event::ExitFatal(report)
        }
        // Exit 0 alone is never success: there is a proposal, or a result that is valid.
        Meaning::Done => match records.proposal {
            Some(Some(effects)) if valid_proposal(&effects) => {
                report.effects = Some(effects);
                Event::ExitProposal(report)
            }
            Some(_) => {
                report.code = code(Code::BadProposal);
                Event::ExitFatal(report)
            }
            None if report.result.is_some() => Event::ExitOk(report),
            None => {
                report.code = code(Code::NoResult);
                Event::ExitFatal(report)
            }
        },
    }
}

/// Reads the records and commits what they say; a record that cannot be read commits nothing.
async fn commit(run: &Arc<Runner>, item: &Unsettled, revoked: bool) {
    let folder = attempt_folder(&run.settings.home, &item.job, item.n);
    let read = move || {
        let records = read_records(&folder)?;
        // A marked call may have failed to claim because its write ran out of space,
        // even if the helper's datagram never reached us. The fence is ours, not its claim.
        let probe = if revoked {
            folder.join("launching").try_exists()?
        } else {
            records.exit.is_none()
        };
        Ok::<_, io::Error>((records, probe))
    };
    let (records, probe) = match crate::sys::blocking(read).await {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => return warn!("{} a{}: a record cannot be read: {e}", item.job, item.n),
        Err(e) => return warn!("{} a{}: reading failed: {e}", item.job, item.n),
    };
    // 4.2: before an attempt that ran is settled without its record, both filesystems are
    // probed: a full one may be why it is missing.
    if probe {
        let probing = Arc::clone(run);
        let probe = move || {
            degraded::probe_both(
                &probing.settings.home,
                &probing.settings.runtime,
                "probe-settle",
            )
            .inspect_err(|e| {
                let cause = format!("disk_full: a write does not take: {e}");
                probing.degrade(DegradedReason::DiskFull, &cause);
            })
        };
        match crate::sys::blocking(probe).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return,
            Err(e) => return warn!("{} a{}: the probe failed: {e}", item.job, item.n),
        }
    }
    let case = Case {
        n: item.n,
        cancelling: item.state == State::Cancelling,
        strict: item.strict,
        effect: item.effect_n.map(|n| (n, item.keyed == Some(1))),
    };
    match run.raise(&item.job, classify(case, revoked, records)) {
        // The slot is free and the job may be queued again: the next pass looks.
        Ok(answer) if answer.changed => run.wake(),
        Ok(_) => {}
        Err(e) => warn!("{} a{} is not settled: {e}", item.job, item.n),
    }
}

/// 4.5 step 4 for every attempt without an outcome. Returns what systemd said, for the stops.
pub(crate) async fn settle(run: &Arc<Runner>, items: &[Unsettled]) -> HashMap<String, Unit> {
    // (a) The fence, before systemd is asked: a unit found absent may still begin.
    let found: Vec<_> = items
        .iter()
        .map(|i| {
            let open = launch::may_launch(run, i);
            let (held, flight) = (i.claim.clone(), run.flight(&i.job, i.n));
            (i.job.clone(), i.n, held, has_run(i), open, flight)
        })
        .collect();
    let home = run.settings.home.clone();
    let fenced = Arc::clone(run);
    let closing = crate::sys::blocking(move || {
        found
            .into_iter()
            .map(|(job, n, held, ran, open, flight)| {
                if fenced.stopping() || fenced.degraded() {
                    return None;
                }
                close(&home, &job, n, held, ran, open, flight)
                    .inspect_err(|e| {
                        degraded::on_write_error(&fenced, e);
                        warn!("{job} a{n}: claim or fence: {e}");
                    })
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
    });
    let closed = match closing.await {
        Ok(closed) => closed,
        Err(e) => {
            warn!("fencing failed: {e}");
            return HashMap::new();
        }
    };
    let asked: Vec<(&str, PathBuf)> = items
        .iter()
        .zip(&closed)
        .filter(|(i, closed)| to_ask(i, closed.is_some(), &run.boot_id))
        .map(|(i, _)| {
            let folder = attempt_folder(&run.settings.home, &i.job, i.n);
            (i.unit.as_str(), folder)
        })
        .collect();
    let shown = if asked.is_empty() {
        HashMap::new()
    } else {
        show(&asked).await
    };
    for (item, closed) in items.iter().zip(closed) {
        let Some(closed) = closed else {
            continue;
        };
        let fenced = closed == Closed::Fenced;
        // (b) A run holds the number: it is `running` if still `starting`; never a stop.
        if let Closed::Ran(Some(claim)) = closed
            && item.claim.as_ref() != Some(&claim)
        {
            let observed = Event::LaunchOk {
                attempt: item.n,
                claim: Some(claim),
                answered: false,
            };
            run.report(&item.job, observed);
        }
        // (c) Without the proof of the stop the slot stays.
        if unit_stopped(shown.get(&item.unit), item.boot_id != run.boot_id) {
            commit(run, item, fenced).await;
        }
    }
    shown
}

/// The units systemd is asked about: closed numbers, and every cancelled one, which may
/// need its stop before it is closed; only of this boot.
fn to_ask(item: &Unsettled, closed: bool, boot_id: &str) -> bool {
    (closed || item.state == State::Cancelling) && item.boot_id == boot_id
}

/// The `a<n>` folders of the strict jobs on tmpfs.
fn tmp_folders(runtime: &Path) -> Vec<(String, i64, PathBuf)> {
    // The type is the entry's own: a link is no folder, and nothing is reached through one.
    let folders = |folder: &Path| {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries.filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
    };
    let mut found = Vec::new();
    if !fs::symlink_metadata(runtime).is_ok_and(|md| md.is_dir()) {
        return found;
    }
    for job in folders(runtime) {
        let Ok(name) = job.file_name().into_string() else {
            continue;
        };
        for attempt in folders(&job.path()) {
            let number = attempt.file_name().into_string().ok();
            if let Some(n) = number.and_then(|a| a.strip_prefix('a')?.parse().ok()) {
                found.push((name.clone(), n, attempt.path()));
            }
        }
    }
    found
}

/// Crash entry 71: the strict `tmp/` of a settled attempt goes, whoever committed it, at
/// the pass that sees it. An attempt that may still run keeps its own.
pub(crate) async fn sweep_tmp(run: &Arc<Runner>) {
    let runtime = run.settings.runtime.clone();
    let Ok(mut found) = crate::sys::blocking(move || tmp_folders(&runtime)).await else {
        return;
    };
    found.retain(|(job, n, _)| run.with_logged(|conn| reads::open(conn, job, *n)) == Some(false));
    if found.is_empty() {
        return;
    }
    let run = Arc::clone(run);
    let removal = crate::sys::blocking(move || {
        for (job, n, folder) in found {
            if run.stopping() || run.degraded() {
                return;
            }
            if let Err(e) = fs::remove_dir_all(folder) {
                warn!("{job} a{n}: its tmp folder stays: {e}");
            }
        }
    });
    if let Err(e) = removal.await {
        warn!("removing tmp folders failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exit(result: &str, code: &str, status: &str) -> Exit {
        Exit {
            result: Some(result.into()),
            code: Some(code.into()),
            status: Some(status.into()),
        }
    }

    /// The event's name and code.
    fn told(event: Event) -> (&'static str, Option<String>) {
        match event {
            Event::NeverRan(r) => ("never_ran", r.code),
            Event::ExitOk(r) => ("exit_ok", r.code),
            Event::ExitProposal(r) => ("exit_proposal", r.code),
            Event::ExitRetryable(r) => ("exit_retryable", r.code),
            Event::ExitFatal(r) => ("exit_fatal", r.code),
            Event::AttemptLost(r) => ("attempt_lost", r.code),
            Event::EffectUnknown(r) => ("effect_unknown", r.code),
            Event::StopConfirmed(r) => ("stop_confirmed", r.code),
            Event::Enqueue { .. }
            | Event::Merge { .. }
            | Event::Replace { .. }
            | Event::UserRetry { .. }
            | Event::Cancel { .. }
            | Event::Approve { .. }
            | Event::Decline { .. }
            | Event::ResolveApplied { .. }
            | Event::ResolveNotApplied { .. }
            | Event::ResolveDismiss { .. }
            | Event::Told { .. }
            | Event::Start { .. }
            | Event::RetryDue { .. }
            | Event::LaunchOk { .. }
            | Event::LaunchUnconfirmed { .. }
            | Event::ApprovalDeadline { .. }
            | Event::AgeDeadline { .. }
            | Event::UncertainDeadline { .. }
            | Event::StopOverdue { .. }
            | Event::StopSent { .. } => ("other", None),
        }
    }

    const WORK: Case = Case {
        n: 1,
        cancelling: false,
        strict: false,
        effect: None,
    };

    fn ran(exit: Exit) -> Records {
        Records {
            exit: Some(exit),
            ..Records::default()
        }
    }

    #[test]
    fn stopped_takes_an_answer_and_an_empty_cgroup() {
        let down = Unit::Down {
            cgroup: "/u".into(),
            invocation: "i".into(),
        };
        let up = Unit::Up {
            invocation: "i".into(),
        };
        assert!(stopped(Some(&Unit::Absent), false, |_| None));
        assert!(stopped(Some(&down), false, |_| Some(false)));
        assert!(!stopped(Some(&down), false, |_| Some(true)));
        assert!(!stopped(Some(&down), false, |_| None));
        assert!(!stopped(Some(&up), false, |_| Some(false)));
        assert!(!stopped(None, false, |_| Some(false)));
        assert!(stopped(None, true, |_| None));
        let ours = [("a", PathBuf::from("/a")), ("b", PathBuf::from("/b"))];
        let shown = read_shown(
            "Id=a.service\nLoadState=loaded\nActiveState=deactivating\nWorkingDirectory=/a\n\
             ControlGroup=\nInvocationID=i\n\nId=b.service\n",
            &ours,
        );
        assert_eq!(shown.get("a"), Some(&up));
        assert_eq!(shown.get("b"), None);
    }

    #[test]
    fn incomplete_answers_prove_nothing_even_for_foreign_and_missing_units() {
        let ours = [("vqt-a", PathBuf::from("/our/attempt"))];
        let complete = "Id=vqt-a.service\nLoadState=loaded\nActiveState=active\nControlGroup=/cg\nInvocationID=i\nWorkingDirectory=/foreign\n";
        assert_eq!(read_shown(complete, &ours)["vqt-a"], Unit::Absent);
        assert!(read_shown(complete.trim_end(), &ours).is_empty());
        for field in complete.lines() {
            assert!(
                read_shown(&complete.replace(&format!("{field}\n"), ""), &ours).is_empty(),
                "{field}"
            );
        }
        let absent = "Id=vqt-a.service\nLoadState=not-found\nActiveState=inactive\nWorkingDirectory=\nInvocationID=\n";
        assert!(
            read_shown(absent, &ours).is_empty(),
            "missing empty ControlGroup"
        );
    }

    #[test]
    fn a_unit_that_is_not_there_or_is_down_is_told_apart() {
        let ours = [("a", PathBuf::from("/a")), ("b", PathBuf::from("/b"))];
        let shown = read_shown(
            "Id=a.service\nLoadState=not-found\nActiveState=inactive\nWorkingDirectory=\n\
             ControlGroup=\nInvocationID=\n\n\
             Id=b.service\nLoadState=loaded\nActiveState=failed\nWorkingDirectory=/b\n\
             ControlGroup=/made-up\nInvocationID=i\n",
            &ours,
        );
        assert_eq!(shown.get("a"), Some(&Unit::Absent));
        let down = Unit::Down {
            cgroup: "/made-up".into(),
            invocation: "i".into(),
        };
        assert_eq!(shown.get("b"), Some(&down));
        assert_eq!(cgroup_occupied(""), Some(false));
        assert_eq!(cgroup_occupied("/vqt-made-up-cgroup"), Some(false));
    }

    #[test]
    fn a_cgroup_that_cannot_be_read_is_not_empty() {
        use std::os::unix::fs::PermissionsExt;
        let top = helpers::test_folder("cg-unread");
        let procs = top.join("cgroup.procs");
        fs::create_dir(&procs).unwrap();
        assert!(occupied(&top).is_err(), "its own list");
        fs::remove_dir(&procs).unwrap();
        crate::sys::write_file(&procs, "").unwrap();
        let mode = |mode| fs::set_permissions(&top, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o100);
        let below = occupied(&top);
        mode(0o700);
        assert!(below.is_err(), "what is below it");
    }

    #[test]
    fn a_fence_stands_over_a_claim_and_one_that_cannot_be_linked_is_told() {
        let home = helpers::test_folder("fence");
        let folder = attempt_folder(&home, "q", 1);
        fence(&home, "q", 1).unwrap();
        assert_eq!(claim_of(&folder).unwrap().as_deref(), Some(REVOKED));
        fence(&home, "q", 1).unwrap();
        launch::make_folders(&home, "q", 2).unwrap();
        let run = attempt_folder(&home, "q", 2);
        crate::sys::write_file(run.join("claim"), "inv-made-up").unwrap();
        fence(&home, "q", 2).unwrap();
        assert_eq!(claim_of(&run).unwrap().as_deref(), Some("inv-made-up"));
        // A folder cannot be hard-linked.
        launch::make_folders(&home, "r", 1).unwrap();
        let revoked = home.join("work").join("r").join(REVOKED);
        fs::remove_file(&revoked).unwrap();
        fs::create_dir(&revoked).unwrap();
        assert!(fence(&home, "r", 1).is_err());
    }

    #[test]
    fn an_invalid_claim_is_neither_absent_nor_a_holder() {
        use std::os::unix::fs::PermissionsExt;
        let folder = helpers::test_folder("claim-input");
        let claim = folder.join("claim");
        assert_eq!(claim_of(&folder).unwrap(), None);
        for bytes in [b"".as_slice(), b" \n\t", b"\xff"] {
            crate::sys::write_file(&claim, bytes).unwrap();
            assert!(claim_of(&folder).is_err(), "invalid claim: {bytes:?}");
        }
        fs::File::create(&claim)
            .unwrap()
            .set_len(MAX_RECORD + 1)
            .unwrap();
        assert!(claim_of(&folder).is_err());
        fs::remove_file(&claim).unwrap();
        assert!(
            crate::sys::status(std::process::Command::new("mkfifo").arg(&claim))
                .unwrap()
                .success()
        );
        assert!(claim_of(&folder).is_err());
        fs::remove_file(&claim).unwrap();
        crate::sys::write_file(&claim, "held\n").unwrap();
        fs::set_permissions(&claim, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            claim_of(&folder).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&claim, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(claim_of(&folder).unwrap().as_deref(), Some("held"));
    }

    #[test]
    fn a_record_of_the_greatest_size_is_read_and_a_longer_one_says_nothing() {
        const LIMIT: usize = 1 << 20;
        let home = helpers::test_folder("size");
        let folder = home.join("q-example/a7");
        helpers::make_dir(&folder).unwrap();
        let log = home.join("warnings");
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(
                helpers::create_private(&log).unwrap(),
            ))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let read = |length| {
                let mut data = b"private-marker".to_vec();
                data.resize(length, b'x');
                crate::sys::write_file(folder.join("result.json"), data).unwrap();
                record(&folder, "result.json").unwrap().map(|r| r.len())
            };
            assert_eq!(read(LIMIT), Some(LIMIT));
            assert_eq!(fs::metadata(&log).unwrap().len(), 0);
            assert_eq!(read(LIMIT + 1), Some(0));
            assert_eq!(read(LIMIT + 2), Some(0));
        });
        let warnings = fs::read_to_string(&log).unwrap();
        assert_eq!(warnings.lines().count(), 2);
        for line in warnings.lines() {
            for field in ["q-example", "a7", "result.json", "1 MiB"] {
                assert!(line.contains(field), "missing {field}");
            }
            assert!(!line.contains("private-marker") && !line.contains(&*home.to_string_lossy()));
        }
    }

    #[test]
    fn a_signal_is_named_as_systemd_names_it_or_the_record_is_none() {
        let code = |status| {
            let record = ran(exit("signal", "killed", status));
            told(classify(WORK, false, record)).1.unwrap()
        };
        assert_eq!(code("USR1"), "killed_USR1");
        assert_eq!(code("RTMIN+3"), "killed_RTMIN+3");
        for other in ["", "made up", "kill"] {
            assert_eq!(code(other), "lost", "{other:?}");
        }
    }

    #[test]
    fn only_a_receivers_applied_and_a_not_applied_decide_and_only_a_keyed_one_is_resent() {
        let effect = |keyed, cancelling| Case {
            effect: Some((1, keyed)),
            cancelling,
            ..WORK
        };
        let name = |case, records| told(classify(case, false, records)).0;
        let local = Records {
            receipt: Some(Receipt {
                n: 1,
                state: ReceiptState::Applied,
                source: Source::Local,
            }),
            ..ran(exit("exit-code", "exited", "75"))
        };
        assert_eq!(name(effect(true, false), local), "exit_retryable");
        let nothing = Records::default;
        assert_eq!(name(effect(false, false), nothing()), "effect_unknown");
        assert_eq!(name(effect(true, true), nothing()), "effect_unknown");
    }

    #[test]
    fn a_cancelled_number_is_asked_about_while_it_is_open() {
        let item = |state| Unsettled {
            job: "q".into(),
            n: 1,
            state,
            strict: false,
            unit: "vqt-q-a1".into(),
            boot_id: "boot".into(),
            claim: None,
            launched_at: None,
            effect_n: None,
            keyed: None,
            cancel_at: None,
            stop_sent_at: None,
            stop_escalated_at: None,
        };
        assert!(to_ask(&item(State::Cancelling), false, "boot"));
        assert!(!to_ask(&item(State::Running), false, "boot"));
        assert!(to_ask(&item(State::Running), true, "boot"));
        assert!(!to_ask(&item(State::Cancelling), true, "another"));
    }

    fn job_of(run: &Runner, job: &str) -> Value {
        run.with(|conn| crate::store::get(conn, job)).unwrap()["job"].clone()
    }

    /// A started job of `run` with its attempt folder.
    fn started(run: &Runner, key: &str, gpu: i64) -> (Unsettled, PathBuf) {
        let job = crate::sched::test_job(run, key, gpu);
        let resource = format!("gpu{gpu}");
        run.raise(&job, Event::Start { resource }).unwrap();
        let items = run.with(|conn| reads::unsettled(conn)).unwrap();
        let item = items.into_iter().find(|i| i.job == job).unwrap();
        let (_, folder) = launch::make_folders(&run.settings.home, &job, item.n).unwrap();
        (item, folder)
    }

    #[tokio::test]
    async fn a_refused_proposal_keeps_what_the_attempt_left_and_wakes_once() {
        let (run, _home) = crate::sched::test_runner("commit");
        let (item, folder) = started(&run, "a", 0);
        let ok = r#"{"result":"success","code":"exited","status":"0"}"#;
        crate::sys::write_file(folder.join("exit.json"), ok).unwrap();
        crate::sys::write_file(folder.join("result.json"), r#"{"made":"up"}"#).unwrap();
        // The numbers of a proposal begin at 1.
        let hash = "0".repeat(64);
        let proposal = format!(r#"{{"effects":[{{"n":2,"payload_hash":"{hash}","keyed":true}}]}}"#);
        crate::sys::write_file(folder.join("proposal.json"), proposal).unwrap();
        assert!(!run.take_wake().await);
        commit(&run, &item, false).await;
        let job = job_of(&run, &item.job);
        assert_eq!(job["state"], "failed");
        assert_eq!(job["last_code"], "bad_proposal");
        assert_eq!(job["attempts"][0]["exit_result"], "success");
        assert_eq!(job["attempts"][0]["result"]["made"], "up");
        assert!(run.take_wake().await, "the slot is free");
        commit(&run, &item, false).await;
        assert!(!run.take_wake().await, "nothing changed");
    }

    #[test]
    fn an_invalid_proposal_is_fatal_before_the_store_is_called() {
        let records = Records {
            proposal: Some(Some(Vec::new())),
            ..ran(exit("success", "exited", "0"))
        };
        assert_eq!(
            told(classify(WORK, false, records)),
            ("exit_fatal", Some("bad_proposal".into()))
        );
    }

    #[tokio::test]
    async fn a_missing_record_settles_nothing_on_a_filesystem_that_takes_no_write() {
        let (run, _home) = crate::sched::test_runner("noroom");
        let (item, _) = started(&run, "a", 0);
        crate::sys::write_file(&run.settings.runtime, "no folder").unwrap();
        commit(&run, &item, false).await;
        assert!(run.degraded(), "nothing was settled");
    }

    #[tokio::test]
    async fn fenced_mark_waits_for_writes_on_both_filesystems() {
        for on_runtime in [false, true] {
            let (run, home) = crate::sched::test_runner("marked-full");
            let (item, folder) = started(&run, "a", 0);
            crate::sys::write_file(folder.join("launching"), "launching\n").unwrap();
            fence(&home, &item.job, item.n).unwrap();
            let blocked = if on_runtime {
                run.settings.runtime.clone()
            } else {
                home.join("probe-settle")
            };
            if on_runtime {
                crate::sys::write_file(&blocked, "not a folder").unwrap();
            } else {
                fs::create_dir(&blocked).unwrap();
            }
            commit(&run, &item, true).await;
            assert!(
                run.degraded(),
                "marked attempt settled without a write on {blocked:?}"
            );
            let conn = crate::db::open(&home.join("queue.db")).unwrap();
            assert_eq!(reads::unsettled(&conn).unwrap()[0].n, item.n);
            assert_eq!(reads::taken(&conn).unwrap(), ["gpu0"]);
        }
    }

    #[tokio::test]
    async fn the_tmp_folder_of_a_settled_attempt_goes_and_an_open_one_stays() {
        let (run, _home) = crate::sched::test_runner("sweep");
        let (open, _) = started(&run, "a", 0);
        let (settled, _) = started(&run, "b", 1);
        run.raise(&settled.job, Event::Cancel {}).unwrap();
        let report = Report {
            attempt: settled.n,
            ..Report::default()
        };
        run.raise(&settled.job, Event::StopConfirmed(report))
            .unwrap();
        let tmp = |item: &Unsettled| run.settings.runtime.join(&item.job).join("a1");
        for item in [&open, &settled] {
            fs::create_dir_all(tmp(item).join("tmp")).unwrap();
        }
        sweep_tmp(&run).await;
        assert!(tmp(&open).exists() && !tmp(&settled).exists());
    }

    #[test]
    fn a_cgroup_is_empty_only_with_everything_below_it() {
        let top = helpers::test_folder("cg");
        let below = top.join("a").join("b");
        fs::create_dir_all(&below).unwrap();
        for folder in [top.as_ref(), &top.join("a"), &below] {
            crate::sys::write_file(folder.join("cgroup.procs"), "").unwrap();
        }
        assert!(!occupied(&top).unwrap());
        crate::sys::write_file(below.join("cgroup.procs"), "4711\n").unwrap();
        assert!(occupied(&top).unwrap());
        fs::remove_dir_all(&top).unwrap();
        assert!(!occupied(&top).unwrap());
        // This test's own cgroup holds at least this process.
        let own = fs::read_to_string("/proc/self/cgroup").unwrap();
        let own = own.trim().strip_prefix("0::").unwrap();
        assert_eq!(cgroup_occupied(own), Some(true));
    }

    #[test]
    fn exit_records_mean_what_the_table_says() {
        let oom_under_a_parent_that_exits_0 = exit("oom-kill", "exited", "0");
        for (record, event, code) in [
            (
                oom_under_a_parent_that_exits_0,
                "exit_retryable",
                "oom_kill",
            ),
            (exit("success", "exited", "0"), "exit_fatal", "no_result"),
            (exit("exit-code", "exited", "7"), "exit_fatal", "exit_7"),
            (
                exit("exit-code", "exited", "75"),
                "exit_retryable",
                "retry_later",
            ),
            (
                exit("signal", "killed", "KILL"),
                "exit_retryable",
                "killed_KILL",
            ),
            (
                exit("core-dump", "dumped", "ABRT"),
                "exit_retryable",
                "coredump",
            ),
            (
                exit("timeout", "killed", "TERM"),
                "exit_retryable",
                "timeout",
            ),
            (
                exit("success", "killed", "TERM"),
                "exit_retryable",
                "stopped",
            ),
            (exit("resources", "", ""), "attempt_lost", "lost"),
        ] {
            let found = told(classify(WORK, false, ran(record.clone())));
            assert_eq!(found, (event, Some(code.into())), "{record:?}");
        }
    }

    #[test]
    fn records_beside_the_fence_say_nothing() {
        let records = ran(exit("success", "exited", "0"));
        assert_eq!(told(classify(WORK, true, records)).0, "never_ran");
    }

    #[test]
    fn a_strict_result_is_the_marker_alone() {
        let strict = Case {
            strict: true,
            ..WORK
        };
        let done = |result| Records {
            result: Some(result),
            ..ran(exit("success", "exited", "0"))
        };
        let marker = done(json!({"location": "tmpfs"}));
        assert_eq!(told(classify(strict, false, marker)).0, "exit_ok");
        let text = done(json!({"text": "made up"}));
        assert_eq!(told(classify(strict, false, text)).0, "exit_fatal");
    }

    #[test]
    fn an_effect_is_sent_again_only_when_that_is_safe() {
        let effect = |keyed, cancelling| Case {
            effect: Some((1, keyed)),
            cancelling,
            ..WORK
        };
        let later = || ran(exit("exit-code", "exited", "75"));
        let name = |case, records| told(classify(case, false, records)).0;
        assert_eq!(name(effect(true, false), later()), "exit_retryable");
        assert_eq!(name(effect(false, false), later()), "effect_unknown");
        assert_eq!(name(effect(true, true), later()), "effect_unknown");
        assert_eq!(
            name(effect(true, false), Records::default()),
            "attempt_lost"
        );
        let done = ran(exit("success", "exited", "0"));
        assert_eq!(name(effect(true, false), done), "effect_unknown");
        let receipt = |n, state| Records {
            receipt: Some(Receipt {
                n,
                state,
                source: Source::Receiver,
            }),
            ..later()
        };
        let applied = receipt(1, ReceiptState::Applied);
        assert_eq!(name(effect(false, true), applied), "exit_ok");
        // A receipt of another effect answers nothing.
        let other = receipt(2, ReceiptState::Applied);
        assert_eq!(name(effect(false, false), other), "effect_unknown");
    }

    #[test]
    fn what_an_attempt_left_stays_on_it_whatever_its_end() {
        let left = |exit| Records {
            result: Some(json!({"text": "made up"})),
            ..ran(exit)
        };
        let evidence = |case, records| {
            if let Event::ExitRetryable(r) | Event::AttemptLost(r) = classify(case, false, records)
            {
                (r.result.map(|r| r.0), r.exit.and_then(|e| e.result))
            } else {
                panic!("unexpected event");
            }
        };
        let text = Some(r#"{"text":"made up"}"#.to_owned());
        let later = left(exit("exit-code", "exited", "75"));
        assert_eq!(
            evidence(WORK, later),
            (text.clone(), Some("exit-code".into()))
        );
        // A record the table does not know is kept as read.
        let unknown = left(exit("resources", "", ""));
        assert_eq!(evidence(WORK, unknown), (text, Some("resources".into())));
        let strict = Case {
            strict: true,
            ..WORK
        };
        let later = left(exit("exit-code", "exited", "75"));
        assert_eq!(evidence(strict, later).0, None);
    }

    #[test]
    fn a_core_dump_needs_no_code() {
        let record = Exit {
            result: Some("core-dump".into()),
            code: None,
            status: None,
        };
        let found = told(classify(WORK, false, ran(record)));
        assert_eq!(found, ("exit_retryable", Some("coredump".into())));
    }

    #[test]
    fn a_claim_in_the_database_is_never_fenced_and_a_gone_folder_is_lost() {
        let home = helpers::test_folder("held");
        let held = Some("inv-made-up".to_owned());
        let claim = close(&home, "q", 1, held.clone(), false, false, None).unwrap();
        assert_eq!(claim, Some(Closed::Ran(held)));
        assert!(
            !home.join("work").exists(),
            "nothing is made, nothing fenced"
        );
        let records = read_records(&attempt_folder(&home, "q", 1)).unwrap();
        let found = told(classify(WORK, false, records));
        assert_eq!(found, ("attempt_lost", Some("lost".into())));
        // Without it the number is closed by the fence.
        let claim = close(&home, "q", 1, None, false, false, None).unwrap();
        assert_eq!(claim, Some(Closed::Fenced));
    }

    #[test]
    fn a_running_attempt_is_never_fenced_though_its_claim_is_unknown() {
        let item = |state, launched_at: Option<&str>| Unsettled {
            job: "q".into(),
            n: 1,
            state,
            strict: false,
            unit: "vqt-q-a1".into(),
            boot_id: "boot".into(),
            claim: None,
            launched_at: launched_at.map(Into::into),
            effect_n: None,
            keyed: None,
            cancel_at: None,
            stop_sent_at: None,
            stop_escalated_at: None,
        };
        assert!(has_run(&item(State::Running, None)));
        // A cancellation that follows does not undo it.
        let answered = Some("2026-01-01T00:00:00Z");
        assert!(has_run(&item(State::Cancelling, answered)));
        assert!(!has_run(&item(State::Cancelling, None)));
        assert!(!has_run(&item(State::Starting, None)));
        let home = helpers::test_folder("running");
        let closed = close(&home, "q", 1, None, true, false, None).unwrap();
        assert_eq!(closed, Some(Closed::Ran(None)));
        assert!(!home.join("work").exists(), "nothing is fenced");
        let records = read_records(&attempt_folder(&home, "q", 1)).unwrap();
        let found = told(classify(WORK, false, records));
        assert_eq!(found, ("attempt_lost", Some("lost".into())));
    }

    #[test]
    fn a_unit_that_works_elsewhere_is_absent() {
        let ours = [
            ("a", PathBuf::from("/q/work/j/a1")),
            ("b", PathBuf::from("/q/work/j/a2")),
        ];
        let shown = read_shown(
            "Id=a.service\nLoadState=loaded\nActiveState=active\nWorkingDirectory=/elsewhere\n\
             ControlGroup=\nInvocationID=j\n\n\
             Id=b.service\nLoadState=loaded\nActiveState=active\nWorkingDirectory=/q//work/j/a2\n\
             ControlGroup=\nInvocationID=i\n",
            &ours,
        );
        assert_eq!(shown.get("a"), Some(&Unit::Absent));
        let up = Unit::Up {
            invocation: "i".into(),
        };
        assert_eq!(shown.get("b"), Some(&up));
    }

    #[test]
    fn a_link_is_no_record_no_claim_and_no_tmp_folder() {
        use std::os::unix::fs::symlink;
        let top = helpers::test_folder("links");
        let folder = top.join("a1");
        fs::create_dir(&folder).unwrap();
        let claim = folder.join("claim");
        symlink(top.join("nowhere"), &claim).unwrap();
        assert_eq!(launch::folder_step(&folder, true, None), Step::Settle);
        assert!(claim_of(&folder).is_err(), "unreadable, not open");
        fs::remove_file(&claim).unwrap();
        fs::create_dir(&claim).unwrap();
        assert!(claim_of(&folder).is_err(), "no regular file");

        crate::sys::write_file(
            top.join("forged"),
            r#"{"result":"success","code":"exited","status":"0"}"#,
        )
        .unwrap();
        symlink(top.join("forged"), folder.join("exit.json")).unwrap();
        assert!(read_records(&folder).is_err());

        let runtime = top.join("runtime");
        fs::create_dir_all(runtime.join("own")).unwrap();
        fs::create_dir_all(top.join("victim").join("a1")).unwrap();
        symlink(top.join("victim"), runtime.join("linked")).unwrap();
        symlink(top.join("victim"), runtime.join("own").join("a2")).unwrap();
        assert!(tmp_folders(&runtime).is_empty());
        symlink(&runtime, top.join("runtime-link")).unwrap();
        fs::create_dir(runtime.join("own").join("a3")).unwrap();
        assert_eq!(tmp_folders(&runtime).len(), 1);
        assert!(tmp_folders(&top.join("runtime-link")).is_empty());
    }
}
