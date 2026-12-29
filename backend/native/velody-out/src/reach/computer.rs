//! What stands on the computer, what was done in his projects, and what is on his Mac and in his Rex (`agent_reach.computer`,
//! `git_log`, `mac_look`, `rex_tabs`, `rex_screen`). Nothing here changes anything.

use super::files::{deadline, in_home, py_int, told};
use super::{Error, Reach, bytes, captured, child_failed, io, told_by};
use crate::acts::files::{order, realpath};
use crate::run::{EnvSpec, OutError, StdinSpec};
use futures_util::StreamExt as _;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use velody_logic::agent_reach::{self as rules, line};
use velody_logic::py::{num, raised::Raised, text, value};
use velody_logic::rex_observer::drop_secret_lines;
use velody_logic::sys;

/// So long all folders of one are measured, and so many at once.
const SIZES: Duration = Duration::from_secs(150);
const AT_ONCE: usize = 8;

/// The programs that are asked, each as it stands.
fn fixed(what: &str) -> Option<&'static [&'static str]> {
    Some(match what {
        "disk" => &["df", "-h", "-x", "tmpfs", "-x", "devtmpfs", "-x", "overlay", "-x", "squashfs", "-x", "efivarfs"],
        "memory" => &["free", "-h"],
        "uptime" => &["uptime"],
        "processes" => &["ps", "-eo", "pid,comm,pcpu,pmem,etime", "--sort=-pmem"],
        "services" => &["systemctl", "--user", "list-units", "--type=service", "--no-pager", "--plain", "--no-legend"],
        "ports" => &["ss", "-ltnH"],
        "gpu" => &["nvidia-smi", "--query-gpu=index,name,memory.used,memory.total,utilization.gpu,temperature.gpu", "--format=csv"],
        _ => return None,
    })
}

/// A word that a table of Python is looked into with: a list or a dict cannot be one.
fn word<'a>(given: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, Error> {
    match given.get(key) {
        Some(Value::Array(_) | Value::Object(_)) => Err(Error::Failed("TypeError")),
        said => Ok(said.and_then(Value::as_str)),
    }
}

/// How much lies in every folder right below `top`. One that takes too long is named: it may be the largest of all.
async fn sizes(home: &Path, top: PathBuf) -> Result<String, Error> {
    let until = deadline(SIZES);
    let looked = top.clone();
    let scanned = sys::blocking(move || {
        let disk = fs::metadata(&looked).map_err(io)?.dev();
        let (mut own, mut folders) = (0_u64, Vec::new());
        for entry in fs::read_dir(&looked).map_err(io)? {
            let entry = entry.map_err(io)?;
            let Ok(about) = entry.metadata() else { continue };
            if !about.is_dir() {
                own = own.saturating_add(about.blocks().saturating_mul(512));
            } else if about.dev() == disk {
                folders.push(entry.path());
            }
        }
        Ok::<_, Error>((own, folders))
    });
    let (own, folders) = scanned.await.map_err(|_lost| Error::Failed("RuntimeError"))??;
    let measured = futures_util::stream::iter(folders.into_iter().map(|folder| async move {
        let patience = until.saturating_duration_since(Instant::now()).max(Duration::from_millis(100));
        let argv = vec!["du".into(), "-xsm".into(), "--".into(), folder.clone().into_os_string()];
        let done = match captured(argv, StdinSpec::Null, patience).await {
            Ok(done) => done,
            Err(why) if matches!(why.kind(), OutError::Timeout { .. }) => return Ok((folder, None)),
            Err(why) => return Err(Error::Failed(child_failed(&why))),
        };
        let out = bytes(done.stdout);
        let first = out.split(|byte| *byte == b'\t').next().unwrap_or_default();
        let mb = std::str::from_utf8(first).ok().and_then(|first| num::int_of(first).ok());
        Ok((folder, mb))
    }))
    .buffered(AT_ONCE)
    .collect::<Vec<_>>()
    .await
    .into_iter()
    .collect::<Result<Vec<_>, Error>>()?;
    let mut known = Vec::new();
    let mut missed = Vec::new();
    for (folder, mb) in measured {
        match mb {
            Some(mb) => known.push((mb, told(&folder, home)?)),
            None => missed.push(told(&folder, home)?),
        }
    }
    known.sort_by(|a, b| b.cmp(a));
    let mut lines: Vec<String> = known.iter().take(40).map(|(mb, folder)| format!("{mb}MB  {folder}")).collect();
    lines.push(format!("{}MB  {}에 바로 있는 파일들", own >> 20, told(&top, home)?));
    if known.len() > 40 {
        lines.push(format!("(폴더 {}개 가운데 큰 것 40개)", known.len()));
    }
    if !missed.is_empty() {
        let some = missed.iter().take(20).map(String::as_str).collect::<Vec<_>>().join(", ");
        lines.push(format!(
            "(재지 못한 폴더 {}개: {some}. 여기에 더 큰 것이 있을 수 있다. 제일 큰 폴더가 무엇이라고 말하지 않는다)",
            missed.len()
        ));
    }
    Ok(lines.join("\n"))
}

/// The names in `folder`, in Python's order.
fn entries(folder: &Path) -> Vec<PathBuf> {
    let Ok(found) = fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<PathBuf> = found.map_while(Result::ok).map(|entry| entry.path()).collect();
    found.sort_by_cached_key(|path| path.file_name().map(order));
    found
}

/// The repositories of `top`: itself, else those one or two folders below it that a look may go into.
fn repositories(home: &Path, top: &Path) -> Vec<PathBuf> {
    if top.join(".git").exists() {
        return vec![top.to_path_buf()];
    }
    let below = entries(top);
    let deeper = below.iter().filter(|folder| folder.is_dir()).flat_map(|folder| entries(folder));
    below.iter().cloned().chain(deeper).filter(|path| path.join(".git").is_dir() && !path.is_symlink() && open(home, path)).collect()
}

/// git as it is started in a folder of his. The settings of a repository can name programs, and one may have come as an archive
/// with its own: nothing is fetched, by no way at all, for a fetch runs what they say (`core.sshCommand`, a remote's helper,
/// `uploadpack`, a credential helper), and nothing else of them that would run a program is left to them. A file watcher, hooks,
/// a pager and the check of signatures are set here, over whatever the repository says; `log` is told to run no diff and no
/// text conversion.
async fn git(repo: &Path, words: &[&str]) -> Result<String, Error> {
    let before = [
        "git",
        "--no-lazy-fetch",
        "--no-pager",
        "-c",
        "core.fsmonitor=",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.pager=cat",
        "-c",
        "log.showSignature=false",
        "-C",
    ];
    let argv = before.iter().map(OsString::from).chain([repo.into()]).chain(words.iter().map(OsString::from)).collect();
    let set = [("GIT_ALLOW_PROTOCOL", "none"), ("GIT_NO_LAZY_FETCH", "1")].map(|(name, said)| (name.into(), said.into())).into();
    told_by(argv, EnvSpec::Overlay { set, unset: Vec::new() }, Duration::from_secs(15)).await
}

/// Whether a look may go into it: not hidden, no secret, no link on the way.
fn open(home: &Path, path: &Path) -> bool {
    path.to_str().is_some_and(|written| in_home(home, written).is_ok_and(|real| real == path))
}

/// Whether what git finds at `place` is of a folder a look may go into: `.git` and what is inside are hidden, as they should be,
/// so it is the folder that a repository's own one stands in.
fn may_read(home: &Path, place: &Path) -> bool {
    let real = realpath(place);
    let holder = match real.components().position(|part| part.as_os_str() == ".git") {
        Some(at) => real.components().take(at).collect(),
        None => real.clone(),
    };
    open(home, &holder)
}

/// A single object may be a link, too: those in the folder `part` of a store, when it is one of the folders of two letters that
/// hold them.
fn may_read_loose(home: &Path, part: &Path) -> std::io::Result<bool> {
    if part.file_name().is_none_or(|name| name.len() != 2) || !part.is_dir() {
        return Ok(true);
    }
    for entry in fs::read_dir(part)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() && !may_read(home, &entry.path()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Where git looks for what a repository keeps: the folder of its objects, what is linked in it, in its packs and among its single
/// objects, and the folders that `info/alternates` names, which may name more in turn. Each is judged before anything is read
/// of it, at its true place: git follows a link before it goes up from it.
fn may_read_stores(home: &Path, objects: PathBuf) -> std::io::Result<bool> {
    let absent = |why: std::io::Error| if why.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(why) };
    let mut left = vec![(objects, 0_u32)];
    // git takes a folder once, however often it is named
    let mut walked = HashSet::new();
    while let Some((kept, deep)) = left.pop() {
        if !may_read(home, &kept) {
            return Ok(false);
        }
        if !walked.insert(realpath(&kept)) {
            continue;
        }
        for folder in [kept.clone(), kept.join("pack")] {
            match fs::read_dir(&folder) {
                Ok(found) => {
                    for entry in found {
                        let path = entry?.path();
                        if !may_read(home, &path) || folder == kept && !may_read_loose(home, &path)? {
                            return Ok(false);
                        }
                    }
                }
                Err(why) => absent(why)?,
            }
        }
        match fs::read(kept.join("info/alternates")) {
            // as git takes it: a row ends at a newline and nowhere else, byte for byte
            Ok(said) => {
                let rows: Vec<&[u8]> = said.split(|byte| *byte == b'\n').filter(|row| !row.is_empty() && !row.starts_with(b"#")).collect();
                // not the path it looks like, or further than git goes
                if rows.iter().any(|row| row.starts_with(b"\"") || row.contains(&0) || deep > 5) {
                    return Ok(false);
                }
                // the first named is walked first
                left.extend(rows.iter().rev().map(|row| (kept.join(OsStr::from_bytes(row)), deep.saturating_add(1))));
            }
            Err(why) => absent(why)?,
        }
    }
    Ok(true)
}

/// Whether all that git reads to show the commits of `repo` is something a look may go into: what its `.git` is or names, and
/// where its commits are kept, by a link or by a line that names another place.
async fn readable(home: &Path, repo: &Path) -> Result<bool, Error> {
    let said = git(repo, &["rev-parse", "--absolute-git-dir", "--git-common-dir"]).await?;
    let own: Vec<PathBuf> = text::splitlines(&said).into_iter().map(|one| repo.join(one)).collect();
    let home = home.to_path_buf();
    let looked = sys::blocking(move || {
        let Some(common) = own.last() else { return Ok(false) };
        Ok::<_, std::io::Error>(own.iter().all(|place| may_read(&home, place)) && may_read_stores(&home, common.join("objects"))?)
    });
    looked.await.map_err(|_lost| Error::Failed("RuntimeError"))?.map_err(io)
}

/// What the job does not hear of a repository that could not be looked at.
fn unseen(why: &Error) -> bool {
    matches!(why, Error::Refused(_))
        || matches!(
            why,
            Error::Failed(
                "TimeoutExpired" | "OSError" | "FileNotFoundError" | "PermissionError" | "NotADirectoryError" | "IsADirectoryError"
            )
        )
}

impl Reach {
    /// The state of the computer, or how large the folders of one are.
    pub async fn computer(&self, home: &Path, given: &Map<String, Value>) -> Result<String, Error> {
        let what = word(given, "what")?;
        if let Some(argv) = what.and_then(fixed) {
            let said = told_by(argv.iter().map(OsString::from).collect(), EnvSpec::Inherit, Duration::from_secs(20)).await?;
            let lines = text::splitlines(&said);
            let mut out = lines.iter().take(60).map(String::as_str).collect::<Vec<_>>().join("\n");
            if lines.len() > 60 {
                out.push_str(&format!("\n({}줄 가운데 앞의 60줄)", lines.len()));
            }
            return Ok(out);
        }
        // names and sizes, no content: what is hidden counts, too
        if what == Some("folder_sizes") {
            return sizes(home, in_home(home, &value::str_or(given.get("folder"), "~"))?).await;
        }
        Err(Error::Refused("what은 disk, memory, uptime, processes, services, ports, gpu, folder_sizes 가운데 하나다".to_owned()))
    }

    /// What was done in his projects, by the messages of the commits. Nothing a repository has configured is run.
    pub async fn git_log(&self, home: &Path, given: &Map<String, Value>) -> Result<String, Error> {
        let top = in_home(home, &value::str_or(given.get("folder"), "~"))?;
        let days = match given.get("days").filter(|days| value::truthy(days)) {
            Some(days) => py_int(days)?.clamp(1, 400),
            None => 7,
        };
        let (at_home, looked) = (home.to_path_buf(), top);
        let repos = sys::blocking(move || repositories(&at_home, &looked)).await.map_err(|_lost| Error::Failed("RuntimeError"))?;
        let mut out = Vec::new();
        let mut missed = repos.iter().skip(60).map(|repo| told(repo, home)).collect::<Result<Vec<_>, _>>()?;
        let since = format!("--since={days}.days");
        let log =
            ["log", "--all", "--no-merges", &since, "--no-ext-diff", "--no-textconv", "--date=short", "--format=%ad %an: %s", "-n", "150"];
        for repo in repos.iter().take(60) {
            let looked = match readable(home, repo).await {
                Ok(true) => git(repo, &log).await.map(Some),
                Ok(false) => Ok(None),
                Err(why) => Err(why),
            };
            match looked {
                Ok(Some(said)) if !text::strip(&said).is_empty() => {
                    let newest = if said.matches('\n').count() >= 150 { " (새것부터 150개만)" } else { "" };
                    out.push(format!("## {}{newest}\n{said}", told(repo, home)?));
                }
                Ok(Some(_)) => {}
                Ok(None) => missed.push(told(repo, home)?),
                Err(why) if unseen(&why) => missed.push(told(repo, home)?),
                Err(why) => return Err(why),
            }
        }
        let said = out.join("\n");
        let mut told = if said.is_empty() {
            "본 곳에는 그 사이 커밋이 없다".to_owned()
        } else {
            text::slice_chars(&said, None, Some(40_000))
        };
        if text::len_chars(&said) > 40_000 {
            told.push_str("\n(너무 길어서 여기까지만)");
        }
        if !missed.is_empty() {
            let some = missed.iter().take(20).map(String::as_str).collect::<Vec<_>>().join(", ");
            told.push_str(&format!("\n(보지 못한 저장소 {}개: {some})", missed.len()));
        }
        Ok(told)
    }

    /// What the Mac shows: its apps, its state, or the names of a folder of it.
    pub async fn mac_look(&self, given: &Map<String, Value>) -> Result<String, Error> {
        let what = word(given, "what")?;
        let command = match what {
            Some("apps") => {
                "osascript -e 'tell application \"System Events\" to get name of every process whose background only is false'".to_owned()
            }
            Some("status") => "sw_vers -productVersion; uptime; df -h / | tail -1; pmset -g batt | tail -1".to_owned(),
            Some("files") => format!("ls -lhT {}", rules::mac_path(&value::str_or(given.get("folder"), ""))?),
            _ => return Err(Error::Refused("what은 apps, files, status 가운데 하나다".to_owned())),
        };
        let done = self.mac(&command, Duration::from_secs(20), StdinSpec::Null).await?;
        if done.exit.code == Some(255) {
            return Err(Error::Refused("맥에 닿지 않는다. 꺼져 있거나 밖에 있다".to_owned()));
        }
        let said = text::slice_chars(&String::from_utf8_lossy(&bytes(done.stdout)), None, Some(12_000));
        if !said.is_empty() {
            return Ok(said);
        }
        let why = String::from_utf8_lossy(&bytes(done.stderr)).into_owned();
        Ok(why.chars().skip(text::len_chars(&why).saturating_sub(300)).collect())
    }

    /// Every tab there is now, a line each.
    pub async fn rex_tabs(&self) -> Result<String, Error> {
        let tabs = self.tabs().await?;
        let part = |tab: &Value, key: &str, limit| line(tab.get(key).and_then(Value::as_str).unwrap_or_default(), limit);
        let lines: Vec<String> = tabs
            .iter()
            .map(|tab| {
                let block = tab.get("block").and_then(Value::as_str).unwrap_or_default();
                format!(
                    "{block}  세션 {} / 탭 {} / {} ({})",
                    part(tab, "session", 60),
                    part(tab, "tab", 60),
                    part(tab, "title", 80),
                    part(tab, "program", 40)
                )
            })
            .collect();
        Ok(if lines.is_empty() { "열린 탭이 없다".to_owned() } else { lines.join("\n") })
    }

    /// What stands on the screen of a tab, without a line that is a password or a key.
    pub async fn rex_screen(&self, given: &Map<String, Value>) -> Result<String, Error> {
        let tabs = self.tabs().await?;
        let asked = given.get("block").and_then(Value::as_str);
        let tab = tabs.iter().find(|tab| tab.get("block").and_then(Value::as_str) == asked && asked.is_some());
        let tab = tab.ok_or_else(|| Error::Refused("그런 탭이 없다. rex_tabs로 먼저 찾는다".to_owned()))?;
        let part = |key| tab.get(key).and_then(Value::as_str).unwrap_or_default();
        let captured = self.rex(&["capture", "-s", part("session_id"), "-b", part("block"), "--trim"]).await?;
        let last: String = captured.chars().skip(text::len_chars(&captured).saturating_sub(12_000)).collect();
        Ok(format!("# {} / {}\n{}", line(part("session"), 60), line(part("tab"), 60), drop_secret_lines(&last).map_err(Raised::from)?))
    }
}
