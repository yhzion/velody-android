use super::checkout::{Files, QUEUE_RUST, RUST, is_workspace, path_crates};
use super::{Call, Controller, Error, QueueHealth, Result, refuse};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::py::value::truthy;
use velody_logic::sys;

pub(super) type Service = &'static str;
pub(super) const QUEUE: Service = "velody-queue";
pub(super) const STAGE: Service = "velody-stage";
pub(super) const GATEWAY: Service = "velody-gateway";
pub(super) const CORE: [Service; 2] = [STAGE, GATEWAY];
pub(super) const ORDER: [Service; 11] = [
    "velody-senses",
    "velody-stt",
    "velody-images",
    "velody-vectors",
    "velody-solids",
    "velody-eyes",
    "velody-songs",
    "velody-bridge",
    QUEUE,
    STAGE,
    GATEWAY,
];
pub(super) const QUEUE_UNIT: &str = "deploy/systemd/velody-queue.service";
const LAUNCH: &str = "tools/native/run.sh";
const GATEWAY_HEALTH: &str = "http://127.0.0.1:8121/health";
const CASTING: &str = "http://127.0.0.1:8122/casting";

#[derive(Default)]
pub(super) struct Start {
    file: PathBuf,
    pub(super) member: Option<String>,
}

fn runs(text: &str) -> Start {
    for line in text.lines().filter(|s| s.starts_with("ExecStart=")) {
        if let Some((_, start)) = line.split_once("%h/yhzion/velody-android/") {
            let mut words = start.split_whitespace();
            let file = words.next().unwrap_or_default();
            let member = if file == LAUNCH { words.next().map(String::from) } else { None };
            return Start { file: file.into(), member };
        }
    }
    Start::default()
}

pub(super) type Starts = BTreeMap<String, Start>;

pub(super) fn units(root: &Path) -> Result<Starts> {
    let mut starts = Starts::new();
    for folder in ["deploy/systemd", "tools/systemd"] {
        let entries = match fs::read_dir(root.join(folder)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let path = entry?.path();
            if let Some(name) = path.file_name().and_then(|s| s.to_str()).and_then(|s| s.strip_suffix(".service")) {
                starts.insert(name.to_owned(), runs(&fs::read_to_string(&path)?));
            }
        }
    }
    Ok(starts)
}

fn crate_changed(files: &Files, crates: &Files) -> bool {
    files.iter().any(|file| is_workspace(file, RUST) || crates.iter().any(|dir| file.starts_with(dir)))
}

pub(super) fn touched(files: &Files, starts: &Starts, root: &Path) -> Result<BTreeSet<Service>> {
    let mut found = BTreeSet::new();
    if files.is_empty() {
        return Ok(found);
    }
    let mut queue_crates = path_crates(root, QUEUE_RUST)?;
    queue_crates.remove(Path::new(QUEUE_RUST));
    for service in ORDER {
        let Some(start) = starts.get(service) else { continue };
        let unit = format!("{service}.service");
        if files.contains(&start.file)
            || files.iter().any(|path| path.file_name().is_some_and(|f| f == unit.as_str()) && path.to_string_lossy().contains("systemd"))
        {
            found.insert(service);
        }
        if service == QUEUE {
            if files.iter().any(|file| {
                is_workspace(file, QUEUE_RUST)
                    || file.starts_with("backend/queue/src")
                    || queue_crates
                        .iter()
                        .any(|p| file.strip_prefix(p).is_ok_and(|rest| rest.starts_with("src") || rest == Path::new("Cargo.toml")))
            }) {
                found.insert(QUEUE);
            }
        } else if let Some(member) = &start.member {
            let mut crates = path_crates(root, &format!("{RUST}/{member}"))?;
            if member == GATEWAY {
                crates.extend(path_crates(root, &format!("{RUST}/velody-work"))?);
            }
            if CORE.contains(&member.as_str()) {
                crates.extend(path_crates(root, &format!("{RUST}/velody-eyes"))?);
            }
            if crate_changed(files, &crates) {
                found.insert(service);
            }
        }
    }
    let native = crate_changed(files, &path_crates(root, "backend/native/velody-native")?);
    let mut stage = false;
    let mut shared = false;
    for file in files {
        if !file.starts_with("backend")
            || ["backend/tests", RUST, QUEUE_RUST, "backend/workers"].iter().any(|dir| file.starts_with(dir))
            || queue_crates.iter().any(|dir| file.starts_with(dir))
            || starts.iter().any(|(s, start)| !CORE.contains(&s.as_str()) && start.member.is_none() && file == &start.file)
        {
            continue;
        }
        stage = true;
        if !file.starts_with("backend/stage") {
            shared = true;
            break;
        }
    }
    for service in CORE {
        if native || shared || (service == STAGE && stage) {
            found.insert(service);
        }
    }
    Ok(found)
}

pub(super) type Record = Vec<(u64, String)>;

pub(super) fn loaded(record: &Record, start: u64) -> &str {
    if record.iter().any(|(at, _)| (start..=start.saturating_add(30)).contains(at)) {
        return "";
    }
    record.iter().find(|(at, _)| *at < start).map_or("", |(_, commit)| commit)
}

impl Controller<'_> {
    pub(super) fn moves(&mut self) -> Result<Record> {
        let text = self.git_query(&["reflog", "show", "HEAD", "--date=unix", "--format=%H %gd"])?;
        Ok(text
            .lines()
            .filter_map(|line| {
                let (commit, at) = line.split_once(" HEAD@{")?;
                if commit.is_empty() || !commit.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
                    return None;
                }
                Some((at.strip_suffix('}')?.parse().ok()?, commit.to_owned()))
            })
            .collect())
    }

    pub(super) fn ctl(&mut self, args: &[&str]) -> Result<()> {
        self.checked(Call::new(&self.paths.live, &["systemctl", "--user"]).args(args))?;
        Ok(())
    }

    fn state(&mut self, args: &[&str]) -> Result<String> {
        self.raw(Call::new(&self.paths.live, &["systemctl", "--user"]).args(args))?.text()
    }

    pub(super) fn switched_on(&mut self, service: Service) -> Result<bool> {
        let state = self.state(&["is-active", service])?;
        match state.as_str() {
            "active" | "activating" => Ok(true),
            "inactive" | "failed" if service == QUEUE => {
                let mut call = Call::new(&self.paths.live, &["systemctl", "--user", "is-enabled", service]);
                call.timeout = Duration::from_secs(10);
                Ok(self.raw(call)?.code == 0)
            }
            "inactive" => Ok(false),
            "" => refuse(format!("{service} is of unknown state")),
            _ => refuse(format!("{service} is {state}")),
        }
    }

    pub(super) fn started(&mut self, service: Service) -> Result<u64> {
        let text = self.state(&["show", service, "-p", "ExecMainStartTimestamp", "--value", "--timestamp=unix"])?;
        Ok(text.strip_prefix('@').and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    fn restarts(&mut self, service: Service) -> Result<String> {
        self.state(&["show", service, "-p", "NRestarts", "--value"])
    }

    pub(super) fn occupied(&mut self, stage: bool) -> bool {
        let (url, key) = if stage { (CASTING, "casting") } else { (GATEWAY_HEALTH, "busy") };
        self.runner
            .fetch(url)
            .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
            .is_some_and(|row| row.get(key).is_some_and(truthy))
    }

    pub(super) fn healthy(&mut self, service: Service, allow_degraded: bool) -> Result<bool> {
        if self.state(&["is-active", service])? != "active" {
            return Ok(false);
        }
        let url = match service {
            QUEUE => {
                return Ok(match self.runner.queue_health() {
                    QueueHealth::Ok => true,
                    QueueHealth::Degraded => allow_degraded,
                    QueueHealth::Down => false,
                });
            }
            GATEWAY => GATEWAY_HEALTH,
            STAGE => "http://127.0.0.1:8122/",
            "velody-senses" => "http://127.0.0.1:8131/health",
            "velody-stt" => "http://127.0.0.1:8130/health",
            "velody-solids" => "http://127.0.0.1:8189/system_stats",
            "velody-eyes" => "http://127.0.0.1:8132/health",
            "velody-bridge" => "http://127.0.0.1:8120/health",
            _ => return Ok(true),
        };
        let Some(body) = self.runner.fetch(url) else { return Ok(false) };
        Ok(if url.ends_with("/health") {
            serde_json::from_slice::<Value>(&body).is_ok_and(|row| row.get("ok") == Some(&Value::Bool(true)))
        } else {
            !body.is_empty()
        })
    }

    pub(super) fn require_healthy(&mut self, service: Service, degraded: bool) -> Result<()> {
        if !self.healthy(service, degraded)? {
            return refuse(format!("{service} is not healthy"));
        }
        Ok(())
    }

    pub(super) fn restart(&mut self, service: Service, degraded: bool) -> Result<()> {
        // Reflog times are in whole seconds. A start in the second of the move proves nothing.
        self.sleep(Duration::from_secs(1))?;
        self.ctl(&["restart", service])?;
        let end = self.runner.now().saturating_add(Duration::from_secs(90));
        while !self.healthy(service, degraded)? {
            if self.runner.now() > end {
                return refuse(format!("{service} does not come back"));
            }
            self.sleep(Duration::from_millis(500))?;
        }
        let before = self.restarts(service)?;
        self.sleep(Duration::from_secs(6))?;
        if self.state(&["is-active", service])? != "active"
            || self.restarts(service)? != before
            || (service == QUEUE && !self.healthy(service, degraded)?)
        {
            return refuse(format!("{service} falls over again"));
        }
        Ok(())
    }

    pub(super) fn stale_units(&mut self, commit: &str) -> Result<BTreeMap<Service, PathBuf>> {
        let mut stale = BTreeMap::new();
        for service in CORE {
            let installed = self.paths.units.join(format!("{service}.service"));
            if !installed.is_file() {
                continue;
            }
            for folder in ["tools/systemd", "deploy/systemd"] {
                let file = format!("{folder}/{service}.service");
                let entry = self.git(&["ls-tree", commit, "--", &file])?;
                if !entry.starts_with("100") {
                    continue;
                }
                let blob = entry.split_whitespace().nth(2).ok_or_else(|| Error::Refused(format!("invalid unit entry for {service}")))?;
                let hash =
                    self.checked(Call::new(&self.paths.live, &["git", "hash-object", "--no-filters", "--"]).arg(&installed))?.text()?;
                if hash != blob {
                    stale.insert(service, file.into());
                }
                break;
            }
        }
        Ok(stale)
    }

    pub(super) fn put_units(&mut self, files: &Files) -> Result<()> {
        self.install_units(files, &BTreeMap::new())
    }

    pub(super) fn install_units(&mut self, files: &Files, kept: &BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
        for file in files {
            if file.to_string_lossy().contains("systemd/")
                && let Some(name) = file.file_name()
            {
                let source = self.paths.live.join(file);
                let dest = self.paths.units.join(name);
                if !kept.contains_key(&dest) && source.is_file() && dest.is_file() {
                    sys::replace_file(&dest, 0o644, &fs::read(source)?)?;
                }
            }
        }
        for (dest, bytes) in kept {
            if dest.is_file() {
                sys::replace_file(dest, 0o644, bytes)?;
            }
        }
        self.ctl(&["daemon-reload"])
    }

    pub(super) fn queue_unit(&mut self, install: bool) -> Result<()> {
        let dest = self.paths.units.join("velody-queue.service");
        if install {
            sys::replace_file(&dest, 0o644, &fs::read(self.paths.live.join(QUEUE_UNIT))?)?;
            self.ctl(&["daemon-reload"])?;
            self.ctl(&["enable", QUEUE])?;
        } else if dest.try_exists()? {
            self.ctl(&["stop", QUEUE])?;
            self.ctl(&["disable", QUEUE])?;
            match fs::remove_file(&dest) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Error::Io(e)),
                _ => {}
            }
            self.ctl(&["daemon-reload"])?;
        }
        Ok(())
    }
}
