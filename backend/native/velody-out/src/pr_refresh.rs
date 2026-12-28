//! `backend/pr_refresh.py` `refresh`: brings `main` into the branch of an open pull request with git, in a worktree of its own
//! that is thrown away, when nothing but the version number, the change log and the ledger of failures collide. What may
//! collide, and how it is settled, is `velody_logic::pr_refresh`'s; anything else is left to the implementer and nothing
//! is pushed.

use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use velody_logic::pr_refresh::{self as rules, LOG};
use velody_logic::py::{date::strftime_system, os, raised::Raised, text};
use velody_logic::sys;

use crate::run::{NotRun, TextRun, text as run_text};
use crate::temp;

const NOTES: &str = "guards/updates.ko.json";
const INCIDENTS: &str = "guards/incidents";
/// The files that carry the version, and the keys that may collide in each.
const VERSIONED: [(&str, &[&str]); 2] =
    [("gradle.properties", &["VELODY_VERSION_NAME", "VELODY_VERSION_CODE"]), ("backend/protocol.py", &["SERVER_VERSION"])];
const GIT_S: u64 = 300;

/// Why main was not brought in.
#[derive(Debug)]
pub enum Refused {
    /// `Unfit`, `OSError` or `subprocess.SubprocessError`: it takes the implementer.
    Unfit(String),
    /// What no caller of the Python catches: a file or an answer of git that is no text, rules that fail.
    Broken(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unfit(words) | Self::Broken(words) => out.write_str(words),
        }
    }
}

impl std::error::Error for Refused {}

impl From<NotRun> for Refused {
    fn from(wrong: NotRun) -> Self {
        match wrong {
            NotRun::Timeout(words) | NotRun::Os(words) => Self::Unfit(words),
            NotRun::NotText(words) => Self::Broken(words),
        }
    }
}

impl From<Raised> for Refused {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Ours("Unfit", words) => Self::Unfit(words),
            Raised::Ours(_, words) => Self::Broken(words),
            Raised::Python(name) => Self::Broken(name.to_owned()),
            Raised::Pattern(wrong) => Self::Broken(wrong.to_string()),
        }
    }
}

fn unfit(words: impl Into<String>) -> Refused {
    Refused::Unfit(words.into())
}

/// `git -C at …`; with `check` a failure is `Unfit`, else its output is all there is to it.
async fn git(at: &Path, args: &[&str], check: bool) -> Result<String, Refused> {
    let at = at.to_string_lossy();
    let mut argv = vec!["git", "-C", &at];
    argv.extend_from_slice(args);
    let done = run_text(TextRun { argv: &argv, cwd: None, env: &[], input: None, timeout_s: GIT_S, label: "git" }).await?;
    if check && done.code != 0 {
        let said = if done.err.is_empty() { &done.out } else { &done.err };
        let said = text::strip(said);
        let tail = text::slice_chars(said, Some(-200), None);
        return Err(unfit(format!("git {}: {tail}", args.first().copied().unwrap_or_default())));
    }
    Ok(done.out)
}

fn read(path: &Path) -> Result<String, Refused> {
    let bytes = fs::read(path).map_err(|wrong| unfit(os::error(&wrong, path)))?;
    String::from_utf8(bytes).map(os::newlines).map_err(|wrong| Refused::Broken(os::not_utf8(wrong.as_bytes())))
}

fn write(path: &Path, content: &str) -> Result<(), Refused> {
    fs::File::create(path).and_then(|mut file| file.write_all(content.as_bytes())).map_err(|wrong| unfit(os::error(&wrong, path)))
}

/// The committed change log and translations of `at`, checked before renumbering or combining entries can hide bad input.
async fn release(tree: &Path, at: &str, version: &str) -> Result<(String, Map<String, Value>), Refused> {
    let bad = |why: &str| unfit(format!("{at}: {LOG} and {NOTES}: {why}"));
    let shown = async |name: &str| match git(tree, &["show", &format!("{at}:{name}")], true).await {
        Err(Refused::Broken(why)) => Err(bad(&why)),
        said => said,
    };
    let log = shown(LOG).await?;
    if rules::first_version(&log)? != Some(version) {
        return Err(unfit(format!("expected {version} first in {LOG}")));
    }
    let translations = shown(NOTES).await?;
    let checked = rules::bind(&log, &translations).and_then(|(notes, translated)| {
        rules::section(&log, version)?;
        rules::section(&translated, version)?;
        Ok(notes)
    });
    match checked {
        Ok(notes) => Ok((log, notes)),
        Err(Raised::Ours("ValueError", why)) => Err(bad(&why)),
        Err(wrong) => Err(wrong.into()),
    }
}

/// Having main as a parent is not evidence that this pull request still has the next release.
async fn check(tree: &Path, main: &str, head: &str) -> Result<(), Refused> {
    let (_, version, code) = rules::next(&git(tree, &["show", &format!("{main}:gradle.properties")], true).await?)?;
    let properties = git(tree, &["show", &format!("{head}:gradle.properties")], true).await?;
    if !rules::properties_carry(&properties, &version, code)?
        || !rules::server_carries(&git(tree, &["show", &format!("{head}:backend/protocol.py")], true).await?, &version)?
    {
        return Err(unfit(format!("expected {version} (code {code}) in gradle.properties and backend/protocol.py")));
    }
    release(tree, head, &version).await.map(drop)
}

/// Settles what collides in the merge under way in `tree`; returns the version the branch carries now.
async fn resolve(tree: &Path, branch_head: &str, main_head: &str, day: &str) -> Result<String, Refused> {
    let unmerged = git(tree, &["diff", "--name-only", "--diff-filter=U"], true).await?;
    let colliding: Vec<&str> = text::split(&unmerged);
    let base = git(tree, &["merge-base", branch_head, main_head], true).await?;
    let base = text::strip(&base);
    let added = git(tree, &["diff", "--name-only", "--diff-filter=AM", base, branch_head, "--", INCIDENTS], true).await?;
    let ledgers: Vec<&str> = text::split(&added).into_iter().filter(|name| name.ends_with(".toml")).collect();
    let mut other: Vec<&str> = colliding
        .iter()
        .copied()
        .filter(|name| *name != LOG && *name != NOTES && !VERSIONED.iter().any(|(file, _)| file == name) && !ledgers.contains(name))
        .collect();
    if !other.is_empty() {
        other.sort_unstable();
        other.dedup();
        return Err(unfit(format!("code collides: {}", other.join(", "))));
    }
    let (current, version, code) = rules::next(&git(tree, &["show", &format!("{main_head}:gradle.properties")], true).await?)?;
    let line = |key: &str| match key {
        "VELODY_VERSION_NAME" => format!("VELODY_VERSION_NAME={version}"),
        "VELODY_VERSION_CODE" => format!("VELODY_VERSION_CODE={code}"),
        _ => format!("SERVER_VERSION = \"{version}\""),
    };
    for (name, keys) in VERSIONED {
        let path = tree.join(name);
        let original = read(&path)?;
        if colliding.contains(&name) && !rules::collides(&original)? {
            return Err(unfit(format!("not a version-only conflict: {name}")));
        }
        let owned: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        let mut settled = rules::main_side(&original, &owned)?;
        for key in keys {
            settled = rules::set_version(&settled, key, &line(key))?;
        }
        write(&path, &settled)?;
    }
    let was = git(tree, &["show", &format!("{branch_head}:gradle.properties")], true).await?;
    let was = rules::version(&was)?;
    for name in &ledgers {
        let then = git(tree, &["show", &format!("{base}:{name}")], false).await?;
        let ours = git(tree, &["show", &format!("{branch_head}:{name}")], false).await?;
        let main = git(tree, &["show", &format!("{main_head}:{name}")], false).await?;
        let path = tree.join(name);
        let merged = if colliding.contains(name) { None } else { Some(read(&path)?) };
        write(&path, &rules::ledger(&then, &ours, &main, merged.as_deref(), was, &version)?)?;
    }
    let base_properties = git(tree, &["show", &format!("{base}:gradle.properties")], true).await?;
    let (base_log, before) = release(tree, base, rules::version(&base_properties)?).await?;
    let (branch_log, ours) = release(tree, branch_head, was).await?;
    let (main_log, mut main) = release(tree, main_head, &current).await?;
    if ours.keys().any(|key| main.contains_key(key) && !before.contains_key(key)) {
        return Err(unfit("the same update was added on both branches"));
    }
    write(&tree.join(LOG), &rules::change_log(&base_log, &branch_log, &main_log, &version, day)?)?;
    if colliding.contains(&NOTES) {
        if before.iter().any(|(key, value)| ours.get(key) != Some(value) || main.get(key) != Some(value)) {
            return Err(unfit("Korean update text conflicts"));
        }
        main.extend(ours);
        main.sort_keys();
        let written = serde_json::to_string_pretty(&main).map_err(|wrong| Refused::Broken(wrong.to_string()))?;
        write(&tree.join(NOTES), &(written + "\n"))?;
        git(tree, &["add", NOTES], true).await?;
    }
    let mut add = vec!["add", LOG];
    add.extend(VERSIONED.iter().map(|(name, _)| *name));
    add.extend(&ledgers);
    git(tree, &add, true).await?;
    Ok(version)
}

/// `tempfile.TemporaryDirectory`; gone when this is dropped.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(wrong) = fs::remove_dir_all(&self.0)
            && wrong.kind() != std::io::ErrorKind::NotFound
        {
            sys::report(format_args!("pr_refresh: {}", os::error(&wrong, &self.0)));
        }
    }
}

/// Merges main into `branch` on the remote; returns the commit that is its head now, or `None` when main is in it already.
/// A head other than `expected_head`, a stale version or a code conflict is `Unfit`, and nothing is pushed.
///
/// Nothing here hears a cancel, as the Python's thread does not: await it bare.
///
/// # Errors
/// See [`Refused`].
pub async fn refresh(checkout: &Path, branch: &str, expected_head: Option<&str>) -> Result<Option<String>, Refused> {
    let tips = async || -> Result<Vec<String>, Refused> {
        git(checkout, &["fetch", "-q", "origin", "main", branch], true).await?;
        let said = git(checkout, &["rev-parse", "origin/main", &format!("origin/{branch}")], true).await?;
        Ok(text::split(&said).into_iter().map(str::to_owned).collect())
    };
    let pair = tips().await?;
    let [main, head] = pair.as_slice() else {
        let why = if pair.len() < 2 { "not enough" } else { "too many" };
        return Err(Refused::Broken(format!("{why} values to unpack (expected 2, got {})", pair.len())));
    };
    if expected_head.is_some_and(|expected| head != expected) {
        return Err(unfit("the pull request head changed"));
    }
    if text::strip(&git(checkout, &["merge-base", head, main], true).await?) == main {
        check(checkout, main, head).await?;
        if tips().await? != pair {
            return Err(unfit("main or the pull request changed during refresh"));
        }
        return Ok(None);
    }
    let parent = std::env::temp_dir();
    let folder = Folder(temp::folder(&parent, "velody-refresh-").map_err(|wrong| unfit(os::error(&wrong, &parent)))?);
    let tree = folder.0.join("tree");
    let tree_said = tree.to_string_lossy().into_owned();
    git(checkout, &["worktree", "add", "-q", "--detach", &tree_said, head], true).await?;
    let merged = async {
        git(&tree, &["-c", "rerere.enabled=false", "merge", "--no-commit", "--no-ff", main], false).await?;
        if text::strip(&git(&tree, &["rev-parse", "--verify", "MERGE_HEAD"], true).await?) != main {
            return Err(unfit("main was not merged"));
        }
        let today = strftime_system("%Y-%m-%d", sys::wall_secs()).map_err(|wrong| Refused::Broken(wrong.py_exception().to_owned()))?;
        let version = resolve(&tree, head, main, &today).await?;
        git(&tree, &["commit", "-q", "-m", &format!("Merge main: Velody {version}")], true).await?;
        check(&tree, main, "HEAD").await?;
        if tips().await? != pair {
            return Err(unfit("main or the pull request changed during refresh"));
        }
        git(&tree, &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")], true).await?;
        Ok(Some(text::strip(&git(&tree, &["rev-parse", "HEAD"], true).await?).to_owned()))
    }
    .await;
    git(checkout, &["worktree", "remove", "--force", &tree_said], false).await?;
    merged
}
