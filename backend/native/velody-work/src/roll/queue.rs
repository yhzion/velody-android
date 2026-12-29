//! Only the release's queue executable restores a backup. The controller compares job states read-only, including after stop.
use super::build::Build;
use super::checkout::{Files, QUEUE_RUST};
use super::services::{QUEUE, QUEUE_UNIT};
use super::{Call, Controller, Error, Paths, Result, refuse};
use regex::Regex;
use rusqlite::Connection;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_store::db;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unit {
    Install,
    Remove,
    Keep,
}

pub(super) struct Queue {
    pub(super) unit: Unit,
    pub(super) on: bool,
    pub(super) present: bool,
    pub(super) back_unit: bool,
    pub(super) schema: Option<i64>,
    pub(super) back_schema: Option<i64>,
}

impl Queue {
    pub(super) fn crossing(&self, paths: &Paths) -> bool {
        self.on
            && self.unit != Unit::Install
            && self.present
            && self.schema.is_some_and(|wanted| paths.version().is_some_and(|v| v != wanted))
    }

    pub(super) fn downgrade(&self, paths: &Paths) -> Option<i64> {
        self.schema.filter(|wanted| self.on && self.present && paths.version().is_some_and(|v| v > *wanted))
    }
}

impl Controller<'_> {
    pub(super) fn has_queue(&mut self, commit: &str) -> Result<bool> {
        Ok(self.git_query(&["cat-file", "-t", &format!("{commit}:{QUEUE_UNIT}")])? == "blob")
    }

    pub(super) fn schema(&mut self, commit: &str) -> Result<Option<i64>> {
        if self.git_query(&["cat-file", "-t", &format!("{commit}:{QUEUE_RUST}")])? != "tree" {
            return Ok(None);
        }
        let text = self.git_query(&["show", &format!("{commit}:{QUEUE_RUST}/src/db.rs")])?;
        let pattern = Regex::new(r"(?m)^\s*(?:pub\s+)?const SCHEMA_VERSION\s*:\s*i64\s*=\s*([0-9]+)\s*;")?;
        let version = pattern
            .captures(&text)
            .and_then(|row| row.get(1)?.as_str().parse().ok())
            .ok_or_else(|| Error::Refused(format!("{QUEUE}: cannot read SCHEMA_VERSION at {commit}")))?;
        Ok(Some(version))
    }

    pub(super) fn restore(&mut self, build: Option<&Build>, copy: &Path, count: usize) -> Result<String> {
        let queue =
            build.and_then(|b| b.queue.as_ref()).ok_or_else(|| Error::Refused(format!("{QUEUE}: the build for restore is missing")))?;
        queue.require(self, &queue.at)?;
        let relative = Path::new("backups").join(copy.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
        let call = Call::new(&self.paths.live, &[]).arg(queue.at.join(QUEUE)).arg("restore").arg(relative);
        let output = self.raw(call)?;
        if output.code != 0 {
            return refuse(format!("{QUEUE}: restore refused (exit {})", output.code));
        }
        // Neither the queue's raw output nor a job identifier belongs in a receipt.
        let mut bytes = output.stderr;
        bytes.extend(output.stdout);
        let text = String::from_utf8_lossy(&bytes);
        let pattern = Regex::new(r"\baside-[0-9]+-[0-9]+-[0-9]+\b")?;
        let aside = pattern.find_iter(&text).last().map_or("the queue directory", |name| name.as_str());
        Ok(format!("{count} job(s) set aside in {aside}"))
    }
}

fn read_only(path: &Path) -> rusqlite::Result<Connection> {
    // db::connect accepts SQLite URIs. Escape even '?' and '#' in the home directory so mode=ro is never part of a filename.
    let mut uri = String::from("file:");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push_str("?mode=ro");
    let db = db::connect(Path::new(&uri))?;
    db.busy_timeout(Duration::from_secs(1))?;
    Ok(db)
}

fn version(path: &Path) -> Option<i64> {
    read_only(path).and_then(|db| db.query_row("PRAGMA user_version", [], |row| row.get(0))).ok()
}

fn jobs(path: &Path) -> rusqlite::Result<HashSet<(String, String)>> {
    let db = read_only(path)?;
    let mut query = db.prepare("SELECT id, state FROM jobs")?;
    query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
}

impl Paths {
    pub(super) fn version(&self) -> Option<i64> {
        version(&self.queue.join("queue.db"))
    }

    pub(super) fn runnable(&self) -> Result<bool> {
        let db = read_only(&self.queue.join("queue.db"))?;
        let sql =
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE state IN ('queued','starting','running','retry_wait','cancelling','awaiting_user'))";
        Ok(db.query_row(sql, [], |row| row.get(0))?)
    }

    pub(super) fn backups(&self) -> Result<Files> {
        let mut copies = Files::new();
        let entries = match fs::read_dir(self.queue.join("backups")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(copies),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if name.as_bytes().starts_with(b"pre-migration-") && name.as_bytes().ends_with(b".db") {
                copies.insert(entry.path());
            }
        }
        Ok(copies)
    }

    pub(super) fn backup_for(&self, wanted: i64, exclude: &Files, drop_newer: bool) -> Result<(PathBuf, usize)> {
        for copy in self.backups()?.into_iter().rev() {
            if exclude.contains(&copy) || version(&copy) != Some(wanted) {
                continue;
            }
            let before = jobs(&copy)?;
            let count = jobs(&self.queue.join("queue.db"))?.difference(&before).count();
            if count > 0 && !drop_newer {
                return refuse(format!("would forget {count} job(s); use --back --drop-newer to set them aside"));
            }
            return Ok((copy, count));
        }
        refuse(format!("{QUEUE}: no pre-migration backup for schema {wanted}"))
    }
}
