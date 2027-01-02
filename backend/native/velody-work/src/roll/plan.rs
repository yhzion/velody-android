//! `main`, the request, and the releases in memory can all be different. Only proven running releases can supersede a request.
use super::checkout::Files;
use super::queue::{Queue, Unit};
use super::services::{CORE, ORDER, QUEUE, Service, Starts, loaded, touched, units};
use super::{Controller, Direction, Error, Options, QueueHealth, Receipt, Result, hex, refuse};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

pub(super) const PENDING: &str = "back.pending.json";

pub(super) struct Running {
    pub(super) service: Service,
    pub(super) since: u64,
    loaded: String,
}

pub(super) struct Plan {
    pub(super) old: String,
    pub(super) further: bool,
    pub(super) starts: Starts,
    pub(super) before: Vec<Running>,
    pub(super) files: Files,
    pub(super) keep: Vec<Service>,
    pub(super) resumed: bool,
    pub(super) queue: Queue,
    pub(super) ill: bool,
    pub(super) degraded: bool,
    pub(super) told: Receipt,
}

impl Options {
    pub(super) fn drop_newer(&self) -> bool {
        matches!(self.direction, Direction::Back { drop_newer: true })
    }
}

impl Controller<'_> {
    fn back_target(&self, old: &str, name: &str) -> Result<String> {
        let Some(record) = fs::read(self.paths.state.join(name)).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else {
            return refuse("no recorded roll to go --back from");
        };
        if record.get("to").and_then(Value::as_str) != Some(old) {
            return refuse("main is not at the recorded roll's destination");
        }
        let target = record.get("from").and_then(Value::as_str).unwrap_or_default();
        if target == old || !hex(target, &[40, 64]) {
            return refuse("no valid version recorded for --back");
        }
        Ok(target.to_owned())
    }

    pub(super) fn contains(&mut self, commit: &str, earlier: &str) -> Result<bool> {
        Ok(commit == earlier || self.git(&["rev-list", "-n1", &format!("{commit}..{earlier}")])?.is_empty())
    }

    fn recorded_from(&mut self, to: &str, name: &str) -> Result<Option<String>> {
        let Ok(source) = self.back_target(to, name) else { return Ok(None) };
        match self.contains(to, &source) {
            Ok(true) => Ok(Some(source)),
            Ok(false) | Err(Error::Command(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn unfinished_back(&mut self, old: &str, before: &[Running], stale: bool) -> Result<bool> {
        for running in before {
            let version = running.loaded.as_str();
            if version.is_empty() || version == old || !self.contains("origin/main", version)? || !self.contains(version, old)? {
                continue;
            }
            if stale
                || self.recorded_from(version, "back.json")?.as_deref() == Some(old)
                || self.recorded_from(version, PENDING)?.as_deref() == Some(old)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn running(&mut self, starts: &Starts, installed: bool, undo: bool) -> Result<Vec<Running>> {
        let record = self.moves()?;
        let mut before = Vec::new();
        for service in ORDER {
            if !starts.contains_key(service) || (service == QUEUE && !installed) {
                continue;
            }
            let on = match self.switched_on(service) {
                Ok(on) => on,
                Err(Error::Refused(_)) if undo => true,
                Err(e) => return Err(e),
            };
            let since = if on {
                self.started(service)?
            } else if undo && CORE.contains(&service) {
                0
            } else {
                continue;
            };
            before.push(Running { service, since, loaded: loaded(&record, since).to_owned() });
        }
        Ok(before)
    }

    fn newest<'a>(&mut self, before: &'a [Running]) -> Result<Option<&'a str>> {
        let mut newest = None;
        let mut seen = BTreeSet::new();
        for running in before {
            let commit = running.loaded.as_str();
            if commit.is_empty() || !seen.insert(commit) || !self.contains("origin/main", commit)? {
                continue;
            }
            if let Some(previous) = newest
                && !self.contains(commit, previous)?
            {
                if !self.contains(previous, commit)? {
                    return refuse("the running releases have diverged");
                }
                continue;
            }
            newest = Some(commit);
        }
        Ok(newest)
    }

    pub(super) fn plan(&mut self, options: &Options) -> Result<Plan> {
        if !options.undo() {
            self.git(&["fetch", "origin", "main", "--tags"])?;
        }
        let old = self.git(&["rev-parse", "main"])?;
        let (requested, mut new) = match &options.direction {
            Direction::Back { .. } => (String::new(), self.back_target(&old, "back.json")?),
            Direction::To { revision, .. } => {
                let requested = self.git(&["rev-parse", "--verify", "--end-of-options", &format!("{revision}^{{commit}}")])?;
                if !hex(&requested, &[40, 64]) || !self.contains("origin/main", &requested)? {
                    return refuse("the requested commit is not in origin/main");
                }
                (requested.clone(), requested)
            }
        };
        let starts = units(&self.paths.live)?;
        let installed = self.paths.units.join("velody-queue.service").try_exists()?;
        let before = self.running(&starts, installed, options.undo())?;
        let here = self.stale_units(&old)?;
        let unfinished = requested == old && self.unfinished_back(&old, &before, !here.is_empty())?;
        let mut further = false;
        let back = if options.undo() {
            old.clone()
        } else {
            if !options.dry() {
                for core in CORE {
                    if !before.iter().any(|s| s.service == core) {
                        return refuse(format!("{core} is not running"));
                    }
                }
            }
            let proven = if unfinished { None } else { self.newest(&before)? };
            if let Some(back) = proven {
                if self.contains(back, &requested)? {
                    new = back.to_owned();
                } else if !self.contains(&requested, back)? {
                    return refuse("the requested and running releases have diverged");
                }
            }
            further = old != new && self.contains(&old, &new)?;
            if further && (proven.is_none() || !self.git(&["tag", "--list", "--merged", &old, "--no-merged", &new, "v*.*.*"])?.is_empty()) {
                return refuse("a newer release is checked out but not proven running; roll that release instead");
            }
            proven.unwrap_or(&old).to_owned()
        };
        let pending = if old == new && new == back { self.recorded_from(&new, PENDING)? } else { None };
        let resumed = pending.is_some();
        let back = pending.unwrap_or(back);
        let present = self.has_queue(&new)?;
        let unit = if present && !installed {
            Unit::Install
        } else if !present && installed {
            Unit::Remove
        } else {
            Unit::Keep
        };
        let running_queue = before.iter().find(|s| s.service == QUEUE);
        let queue = Queue {
            unit,
            on: unit == Unit::Install || running_queue.is_some(),
            present,
            back_unit: self.has_queue(&back)?,
            schema: self.schema(&new)?,
            back_schema: self.schema(&back)?,
        };
        if old != new && old != back {
            self.schema(&old)?;
        }
        let mut files = Files::new();
        let mut affected = BTreeMap::new();
        let commits = [old.as_str(), back.as_str()].into_iter().chain(before.iter().map(|s| s.loaded.as_str()));
        for commit in commits {
            if !commit.is_empty() && !affected.contains_key(commit) {
                let diff = self.diff(&[commit, &new])?;
                affected.insert(commit, touched(&diff, &starts, &self.paths.live)?);
                files.extend(diff);
            }
        }
        let changed = |commit: &str, service| affected.get(commit).is_some_and(|services| services.contains(service));
        let stale = self.stale_units(&new)?;
        let adrift = |s: Service| (unfinished && CORE.contains(&s)) || here.contains_key(s) || stale.contains_key(s);
        let mut services: Vec<_> = before
            .iter()
            .filter(|s| s.loaded.is_empty() || adrift(s.service) || changed(&s.loaded, s.service))
            .map(|s| s.service)
            .collect();
        let behind: Vec<_> = services.iter().copied().filter(|s| adrift(s)).collect();
        if !behind.is_empty() {
            let short = new.get(..12).unwrap_or(&new);
            self.runner
                .notice(&format!("installed units are not those of the checkout or of {short}, to be restarted: {}", behind.join(", ")));
        }
        let keep =
            stale.keys().copied().filter(|&s| here.contains_key(s) || before.iter().any(|p| p.service == s && p.loaded == old)).collect();
        files.extend(stale.into_values());
        let degraded = queue.on && unit != Unit::Install && self.runner.queue_health() == QueueHealth::Degraded;
        let crossing = queue.crossing(self.paths);
        let ill = if let Some(running) = running_queue {
            let commit = if running.loaded.is_empty() { &back } else { &running.loaded };
            present && unit == Unit::Keep && !crossing && !self.healthy(QUEUE, true)? && !changed(commit, QUEUE)
        } else {
            false
        };
        if unit != Unit::Keep || crossing || ill {
            include_queue(&mut services);
        }
        if options.undo()
            && let Some(version) = queue.downgrade(self.paths)
        {
            self.paths.backup_for(version, &Files::new(), options.drop_newer())?;
        }
        let told = Receipt { requested, from: back, to: new, services, ok: true, ..Receipt::default() };
        Ok(Plan { old, further, starts, before, files, keep, resumed, queue, ill, degraded, told })
    }
}

pub(super) fn include_queue(services: &mut Vec<Service>) {
    if !services.contains(&QUEUE) {
        let at = services.iter().position(|s| CORE.contains(s)).unwrap_or(services.len());
        services.insert(at, QUEUE);
    }
}

impl Plan {
    pub(super) fn verify(&mut self, ctl: &mut Controller<'_>) -> Result<()> {
        let new = &self.told.to;
        if ctl.git(&["rev-parse", "HEAD"])? != *new {
            return refuse("the live checkout moved during the roll");
        }
        let stale = ctl.stale_units(new)?;
        if !stale.is_empty() {
            let services = CORE.into_iter().filter(|s| stale.contains_key(s)).collect::<Vec<_>>().join(", ");
            return refuse(format!("the installed unit of {services} is not the one {new} has"));
        }
        let dirty = touched(&ctl.diff(&[new, "--"])?, &self.starts, &ctl.paths.live)?;
        let record = ctl.moves()?;
        let mut running = BTreeMap::new();
        let installed = (self.queue.unit == Unit::Install).then_some((QUEUE, ""));
        for (service, before) in self.before.iter().map(|s| (s.service, s.loaded.as_str())).chain(installed) {
            if service == QUEUE && (self.queue.unit == Unit::Remove || self.told.queue == Some("down")) {
                continue;
            }
            let actual = loaded(&record, ctl.started(service)?);
            if dirty.contains(service)
                || actual.is_empty()
                || (actual != new && (self.told.services.contains(&service) || actual != before))
            {
                let shown = if actual.is_empty() { "unknown" } else { actual };
                return refuse(format!("{service} is not proven to be running {new} (loaded {shown})"));
            }
            ctl.require_healthy(service, self.degraded)?;
            running.insert(service, actual.to_owned());
        }
        self.told.running = Some(running);
        ctl.check()
    }
}
