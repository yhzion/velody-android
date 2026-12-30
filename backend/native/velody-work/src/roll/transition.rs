//! Stop and restore, note matching work, and move as one non-interruptible step. Recovery uses the effects that were attempted,
//! including a stop or move whose command timed out after it took effect. A failed --back never moves forward again.
use super::build::Build;
use super::checkout::{Files, names};
use super::plan::{PENDING, Plan, include_queue};
use super::queue::Unit;
use super::services::{CORE, QUEUE, STAGE, Service, touched};
use super::{Controller, Error, Options, QueueHealth, Receipt, Result, refuse};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use velody_logic::sys;

#[derive(Default, PartialEq, Eq)]
enum Movement {
    #[default]
    Waiting,
    Attempted,
    Moved,
}

#[derive(Default)]
struct Journal {
    movement: Movement,
    stopped: bool,
    pre_migration: Files,
    kept: BTreeMap<PathBuf, Vec<u8>>,
    done: Vec<Service>,
    problems: Vec<String>,
    loss: Option<String>,
}

struct Roll<'a> {
    options: &'a Options,
    plan: Plan,
    previous: Option<Build>,
    next: Option<Build>,
    members: Option<Files>,
    held: String,
    journal: Journal,
}

fn note(ctl: &Controller<'_>, told: &Receipt, name: &str) -> Result<()> {
    let record = serde_json::json!({"from": told.from, "to": told.to});
    sys::replace_file(&ctl.paths.state.join(name), 0o600, &serde_json::to_vec(&record)?)?;
    if name != PENDING {
        clear_pending(ctl)?;
    }
    Ok(())
}

fn clear_pending(ctl: &Controller<'_>) -> Result<()> {
    match fs::remove_file(ctl.paths.state.join(PENDING)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn unchanged(ctl: &mut Controller<'_>, mut plan: Plan, options: &Options) -> Result<Receipt> {
    if !options.dry() {
        plan.verify(ctl)?;
        if plan.resumed {
            ctl.interruptible = false;
            note(ctl, &plan.told, "back.json")?;
        }
    }
    Ok(plan.told)
}

pub(super) fn roll(ctl: &mut Controller<'_>, options: &Options) -> Result<Receipt> {
    let plan = ctl.plan(options)?;
    let new = &plan.told.to;
    let back = &plan.told.from;
    let already = plan.old == *new && plan.told.services.is_empty();
    if already && !ctl.native_tree(new)? && ctl.what_holds(new, &mut None)?.is_empty() {
        return unchanged(ctl, plan, options);
    }
    let previous =
        if !options.dry() && !options.undo() && back != new && ctl.native_tree(back)? { ctl.look_at(back, false, true)? } else { None };
    let next = ctl.look_at(new, options.dry(), !options.dry() && (options.undo() || back == new))?;
    if options.dry() {
        return Ok(plan.told);
    }
    let mut members = None;
    for build in previous.iter().chain(&next) {
        members.get_or_insert_with(Files::new).extend(build.members.iter().cloned());
    }
    let mut roll = Roll { options, plan, previous, next, members, held: String::new(), journal: Journal::default() };
    let blocked = roll.hold(ctl)?;
    if already && roll.next.is_some() && !blocked {
        return unchanged(ctl, roll.plan, options);
    }
    if let Err(error) = roll.deploy(ctl, blocked) {
        ctl.interruptible = false;
        if !roll.journal.stopped && roll.journal.movement == Movement::Waiting && roll.journal.loss.is_none() {
            return Err(error);
        }
        roll.journal.problems.push(error.to_string());
        roll.recover(ctl);
    }
    let Roll { mut plan, mut journal, .. } = roll;
    plan.told.ok = journal.problems.is_empty();
    if let Some(loss) = journal.loss {
        journal.problems.push(loss);
    }
    if plan.queue.on && plan.queue.unit != Unit::Remove && ctl.runner.queue_health() == QueueHealth::Degraded {
        plan.told.queue = Some("degraded");
    }
    for problem in journal.problems {
        if !plan.told.problem.split("; ").any(|p| p == problem) {
            if !plan.told.problem.is_empty() {
                plan.told.problem.push_str("; ");
            }
            plan.told.problem.push_str(&problem);
        }
    }
    Ok(plan.told)
}

impl Roll<'_> {
    fn hold(&mut self, ctl: &mut Controller<'_>) -> Result<bool> {
        let held = ctl.what_holds(&self.plan.told.to, &mut self.members)?;
        if !held.is_empty() && held != self.held {
            ctl.runner.notice(&format!("waiting: {held}"));
        }
        self.held = held;
        Ok(!self.held.is_empty())
    }

    fn disturbs(&self, ctl: &mut Controller<'_>) -> Result<bool> {
        let services = &self.plan.told.services;
        Ok(((self.options.undo() || !services.is_empty()) && ctl.occupied(false))
            || (services.contains(&STAGE) && ctl.occupied(true))
            || (self.plan.queue.crossing(ctl.paths) && ctl.paths.runnable()?))
    }

    fn wait(&mut self, ctl: &mut Controller<'_>) -> Result<()> {
        let end = ctl.runner.now().saturating_add(self.options.wait);
        let mut quiet = None;
        while ctl.runner.now() < end {
            if self.hold(ctl)? || self.disturbs(ctl)? {
                quiet = None;
            } else if let Some(since) = quiet {
                if ctl.runner.now().saturating_sub(since) >= Duration::from_secs(20) {
                    if self.try_move(ctl)? {
                        return Ok(());
                    }
                    quiet = None;
                }
            } else {
                quiet = Some(ctl.runner.now());
            }
            ctl.sleep(Duration::from_secs(2))?;
        }
        if self.held.is_empty() { refuse("it was never quiet long enough") } else { refuse(std::mem::take(&mut self.held)) }
    }

    fn try_move(&mut self, ctl: &mut Controller<'_>) -> Result<bool> {
        for build in self.previous.iter().chain(&self.next) {
            build.require(ctl)?;
        }
        self.plan.degraded =
            self.plan.queue.on && self.plan.queue.unit != Unit::Install && ctl.runner.queue_health() == QueueHealth::Degraded;
        if !self.options.undo() {
            for running in &self.plan.before {
                if !self.plan.told.services.contains(&running.service) {
                    ctl.require_healthy(running.service, self.plan.degraded)?;
                }
            }
        }
        if self.hold(ctl)? || self.disturbs(ctl)? {
            return Ok(false);
        }
        let head = ctl.git(&["rev-parse", "HEAD"])?;
        if head != self.plan.old && head != self.plan.told.to {
            return refuse("the live checkout changed while waiting; retry with fresh evidence");
        }
        if self.plan.further {
            for running in &self.plan.before {
                if ctl.started(running.service)? != running.since {
                    return refuse("a service restarted on a newer checkout while waiting; retry with fresh evidence");
                }
            }
        }
        let work = ctl.in_the_way(&self.plan.told.to)?;
        if !work.differs.is_empty() {
            return Ok(false);
        }
        if !self.options.undo() && !self.plan.before.is_empty() {
            let mut local = ctl.diff(&["HEAD", "--"])?;
            local.retain(|name| !work.same.contains(name));
            let dirty = touched(&local, &self.plan.starts, &ctl.paths.live)?;
            for running in &self.plan.before {
                if dirty.contains(running.service) {
                    return refuse(format!("uncommitted work for {} is in the way: {}", running.service, names(&local)));
                }
            }
        }
        self.journal.kept.clear();
        for &service in &self.plan.keep {
            if ctl.healthy(service, false).unwrap_or(false) {
                let dest = ctl.paths.units.join(format!("{service}.service"));
                let bytes = fs::read(&dest)?;
                self.journal.kept.insert(dest, bytes);
            }
        }
        ctl.check()?;
        ctl.interruptible = false;
        let result = self.move_checkout(ctl, &work.same);
        ctl.interruptible = true;
        ctl.check()?;
        result
    }

    fn move_checkout(&mut self, ctl: &mut Controller<'_>, same: &Files) -> Result<bool> {
        if self.plan.queue.crossing(ctl.paths) {
            self.journal.stopped = true;
            ctl.ctl(&["stop", QUEUE])?;
            if ctl.paths.runnable()? {
                ctl.ctl(&["start", QUEUE])?;
                self.journal.stopped = false;
                return Ok(false);
            }
            if self.options.undo()
                && let Some(version) = self.plan.queue.downgrade(ctl.paths)
            {
                let (copy, count) = ctl.paths.backup_for(version, &Files::new(), self.options.drop_newer())?;
                self.journal.loss = Some(ctl.restore(self.next.as_ref(), &copy, count)?);
            }
            include_queue(&mut self.plan.told.services);
        }
        if self.plan.queue.on {
            self.journal.pre_migration = ctl.paths.backups()?;
        }
        if !self.options.undo() && self.plan.told.from != self.plan.told.to {
            note(ctl, &self.plan.told, PENDING)?;
        }
        let result = ctl.note_matching(same).and_then(|()| {
            self.journal.movement = Movement::Attempted;
            ctl.bring(&self.plan.told.to)
        });
        if let Err(error) = result {
            if matches!(error, Error::Command(_)) && !self.journal.stopped && self.hold(ctl)? {
                self.journal.movement = Movement::Waiting;
                return Ok(false);
            }
            return Err(error);
        }
        self.journal.movement = Movement::Moved;
        Ok(true)
    }

    fn deploy(&mut self, ctl: &mut Controller<'_>, blocked: bool) -> Result<()> {
        if self.options.undo() || blocked || !self.plan.told.services.is_empty() || !self.try_move(ctl)? {
            self.wait(ctl)?;
        }
        ctl.put_units(&self.plan.files)?;
        match self.plan.queue.unit {
            Unit::Install => ctl.queue_unit(true)?,
            Unit::Remove => ctl.queue_unit(false)?,
            Unit::Keep => {}
        }
        // Restart stage first, before anyone can start casting. Receipt order stays dependency order.
        let mut order = self.plan.told.services.clone();
        order.sort_by_key(|&s| s != STAGE);
        for service in order {
            if service == QUEUE && self.plan.queue.unit == Unit::Remove {
                continue;
            }
            let optional = service == QUEUE && self.plan.ill && !self.journal.stopped;
            if !optional {
                self.journal.done.push(service);
            }
            match ctl.restart(service, self.plan.degraded) {
                Ok(()) => {}
                Err(e @ Error::Interrupted(_)) => return Err(e),
                Err(_) if optional => {
                    self.plan.told.queue = Some("down");
                    self.plan.told.services.retain(|&s| s != QUEUE);
                }
                Err(_) if self.options.undo() => self.journal.problems.push(format!("{service} does not come back")),
                Err(e) => return Err(e),
            }
        }
        if self.journal.problems.is_empty()
            && let Err(error) = self.plan.verify(ctl)
        {
            if !self.options.undo() || matches!(error, Error::Interrupted(_)) {
                return Err(error);
            }
            self.journal.problems.push(error.to_string());
        }
        ctl.check()?;
        ctl.interruptible = false;
        if self.options.undo() {
            fs::remove_file(ctl.paths.state.join("back.json"))?;
        } else if self.plan.told.from != self.plan.told.to {
            note(ctl, &self.plan.told, "back.json")?;
        }
        Ok(())
    }

    fn begun(&mut self, ctl: &mut Controller<'_>) {
        for running in &self.plan.before {
            let service = running.service;
            if !self.journal.done.contains(&service)
                && !(service == QUEUE && self.plan.queue.unit == Unit::Remove)
                && ctl.started(service).ok() != Some(running.since)
            {
                self.journal.done.push(service);
            }
        }
    }

    fn newer_once_stopped(&mut self, ctl: &mut Controller<'_>) -> Result<Option<i64>> {
        self.journal.stopped = true;
        ctl.ctl(&["stop", QUEUE])?;
        Ok(self.plan.queue.back_schema.filter(|back| ctl.paths.version().is_some_and(|v| v > *back)))
    }

    fn stays(&mut self, ctl: &mut Controller<'_>) -> bool {
        for &service in &self.plan.told.services {
            let done = self.journal.done.contains(&service);
            if service == QUEUE || !done || !ctl.healthy(service, false).unwrap_or(false) {
                self.journal.attempt(ctl.restart(service, self.plan.degraded), format!("{service} does not come back"));
            }
            if !done {
                self.journal.done.push(service);
            }
        }
        CORE.into_iter().all(|service| ctl.healthy(service, false).unwrap_or(false))
    }

    fn recover_queue(&mut self, ctl: &mut Controller<'_>) -> Result<()> {
        if let Some(version) = self.newer_once_stopped(ctl)? {
            if ctl.paths.runnable()? {
                self.journal
                    .problems
                    .push(format!("{QUEUE}: left stopped, its jobs kept: the version before cannot read the new database"));
                return Ok(());
            }
            let (copy, count) = ctl.paths.backup_for(version, &self.journal.pre_migration, true)?;
            self.journal.loss = Some(ctl.restore(self.previous.as_ref(), &copy, count)?);
        }
        ctl.restart(QUEUE, self.plan.degraded)
    }

    fn recover(&mut self, ctl: &mut Controller<'_>) {
        let head = ctl.git(&["rev-parse", "HEAD"]).unwrap_or_else(|_| self.plan.told.to.clone());
        let moved = match self.journal.movement {
            Movement::Moved => true,
            Movement::Attempted => head != self.plan.old,
            Movement::Waiting => false,
        };
        if !moved {
            if self.journal.stopped {
                self.journal.attempt(
                    ctl.restart(QUEUE, self.plan.degraded),
                    format!("{QUEUE}: could not restart the queue after refusing the move"),
                );
            }
            return;
        }
        if self.options.undo() {
            self.finish_back(ctl);
            return;
        }
        if head != self.plan.told.to {
            self.journal.problems.push("the live checkout is left where somebody moved it".into());
            if self.journal.stopped {
                self.journal.attempt(ctl.restart(QUEUE, self.plan.degraded), format!("{QUEUE}: could not be restarted"));
            }
            return;
        }
        self.begun(ctl);
        if (self.journal.stopped || self.journal.done.contains(&QUEUE))
            && self.newer_once_stopped(ctl).is_ok_and(|v| v.is_some())
            && ctl.paths.runnable().unwrap_or(false)
            && self.stays(ctl)
        {
            self.journal.problems.push(format!("{QUEUE}: a job can run on the new database, so the new version stays"));
            if self.plan.told.from != self.plan.told.to {
                let remembered = note(ctl, &self.plan.told, "back.json");
                self.journal.attempt(remembered, "the way back could not be noted");
            }
            return;
        }
        let failed = self.journal.problems.len();
        self.journal.attempt(ctl.go_back(&self.plan.told.from, &self.plan.told.to), "the checkout could not go back");
        let units = ctl.stale_units(&self.plan.told.from).and_then(|stale| {
            self.plan.files.extend(stale.into_values());
            ctl.install_units(&self.plan.files, &self.journal.kept)
        });
        self.journal.attempt(units, "the old units could not be loaded");
        self.begun(ctl);
        for &service in &self.journal.done {
            if service != QUEUE && ctl.restart(service, false).is_err() {
                self.journal.problems.push(format!("{service} does not come back"));
            }
        }
        if !self.plan.queue.back_unit {
            self.journal.attempt(ctl.queue_unit(false), format!("{QUEUE}: could not remove the new unit"));
        } else if self.plan.queue.on && (self.journal.stopped || self.journal.done.contains(&QUEUE)) {
            let recovered = self.recover_queue(ctl);
            self.journal.attempt(recovered, format!("{QUEUE}: could not restore or restart the old queue"));
        } else if self.plan.queue.unit == Unit::Remove {
            let reinstalled =
                ctl.queue_unit(true).and_then(|()| if self.plan.queue.on { ctl.restart(QUEUE, self.plan.degraded) } else { Ok(()) });
            self.journal.attempt(reinstalled, format!("{QUEUE}: could not reinstate the old unit"));
        }
        if self.journal.problems.len() == failed {
            self.journal.attempt(clear_pending(ctl), format!("could not remove {PENDING}"));
        }
    }

    fn finish_back(&mut self, ctl: &mut Controller<'_>) {
        self.journal.attempt(ctl.put_units(&self.plan.files), "the units could not be loaded");
        for &service in &self.plan.told.services {
            if service == QUEUE && self.plan.queue.unit == Unit::Remove {
                self.journal.attempt(ctl.queue_unit(false), format!("{QUEUE}: could not remove the unit"));
            } else {
                self.journal.attempt(ctl.restart(service, self.plan.degraded), format!("{service} does not come back"));
            }
        }
        if let Err(e) = fs::remove_file(ctl.paths.state.join("back.json"))
            && e.kind() != io::ErrorKind::NotFound
        {
            self.journal.problems.push("could not remove back.json".into());
        }
    }
}

impl Journal {
    fn attempt(&mut self, result: Result<()>, problem: impl Into<String>) {
        if result.is_err() {
            self.problems.push(problem.into());
        }
    }
}
