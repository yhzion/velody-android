//! The mail and the calendar of his company, and his own at Google, through the connectors to them that his Claude account has,
//! run as `backend/company_read.py` runs them. What a run may use and how what comes is read is `velody_logic::company_read`.
//!
//! Claude Code is asked one fixed thing at a time: to call one tool with an input that is made here. What the tool gives is taken
//! out of the stream as it comes, not in the words of the model, and only when it was called with that very input. Every call is
//! let through only with the input Velody has made (a hook of Claude Code, [`EXACT`]): the model cannot put anything else in, and so
//! what changes something outside cannot be changed by it either. What is changed, and when, is decided by a frozen proposal he has
//! pressed for (`acts`).
//!
//! The company connector can also send, delete and change mail. So the run has one tool, the one that is asked for: every other
//! is denied by name, one nobody knows yet ends the run before anything is asked, and what is not allowed by name is refused by
//! Claude Code itself. It has none of Claude Code's own tools, none of his settings, and one turn.
//!
//! What is read is not written down here, and Claude Code keeps no transcript of it. What it notes of a run goes to a folder in
//! memory that is removed. What he looks for goes in through the pipe: a command line can be read by every program of this
//! machine. A run goes on to its end when whoever asked has left, as the Python's thread does.

use crate::calendar::{Connector, Error};
use crate::connectors::Claude;
use crate::microsoft::{Letter, Mail, Mails};
use crate::owned::Owned;
use crate::run::{self, CommandSpec, EnvSpec, Following, StopPolicy};
use crate::{reach, temp};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};
use velody_logic::company_read::{self as rules, BODY_CHARS, Found, ID, OF_SERVER, Of, PAGES, Stamp, State};
use velody_logic::connectors::{Kept, KeptState};
use velody_logic::private_read::{Search, Where};
use velody_logic::py::{
    date::DateTime,
    num::json_dumps,
    raised::Raised,
    re::{Flags, Re},
    text, value,
};
use velody_logic::sys;

const LOG: &str = "velody.company";
const MODEL: &str = "haiku";
const LIMIT: Duration = Duration::from_secs(40);
/// A run is asked to end, and after so long made to.
const GRACE: Duration = Duration::from_secs(3);
/// So many at once is the most the connector gives.
const PAGE: usize = 25;
/// The connector finds only what begins and ends in the time it is asked about, and a holiday is longer than a day.
const AROUND_DAYS: i64 = 14;
/// So long it is known of an entry whether it is private.
const SURE: Duration = Duration::from_secs(3600);
/// What the hook is run by: its script needs nothing but Python itself.
const HOOK_PYTHON: &str = "/usr/bin/python3";
const SYSTEM: &str = "You call the tool you are told to call, with exactly the inputs you are given, all in one message. You say nothing.";
const MAIL: &str = "mail:///messages/";
const NO_SUCH_MAIL: &str = "그런 메일이 없다";

/// Nothing of a run is kept on the disk, large answers neither, and it waits for the connector before it begins.
const SURROUNDINGS: [(&str, &str); 10] = [
    ("MCP_CONNECTION_NONBLOCKING", "0"),
    ("ENABLE_TOOL_SEARCH", "false"),
    ("ENABLE_MCP_LARGE_OUTPUT_FILES", "false"),
    ("MAX_MCP_OUTPUT_TOKENS", "200000"),
    ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_SKIP_PLUGIN_MCP_SERVERS", "1"),
    ("DISABLE_AUTOUPDATER", "1"),
    ("DISABLE_TELEMETRY", "1"),
    ("DISABLE_ERROR_REPORTING", "1"),
];

/// The one hook of every run: it lets the tool be called only with an input of the file it is given, each one once, and nothing
/// else: what the model writes on its own never reaches a connector that changes something of his. It stands in the folder of
/// the run, in memory, and goes with it.
const EXACT: &str = r#"import json, os, sys
try:
    allowed = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
    asked = json.load(sys.stdin).get("tool_input")
    for n, one in enumerate(allowed):
        if one == asked:
            try:
                os.close(os.open(f"{sys.argv[1]}.used{n}", os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
                sys.exit(0)
            except FileExistsError:
                pass  # this one has been called: an entry is not put in twice, a mail not sent twice
    print("벨로디가 만든 입력이 아니거나 이미 한 번 불렀다. 받은 입력을 한 번씩 그대로 쓴다.", file=sys.stderr)
except Exception:
    print("입력을 확인하지 못했다.", file=sys.stderr)
sys.exit(2)
"#;

/// After a failure nobody tries again for so long.
fn rests(state: State) -> f64 {
    match state {
        State::SignedOut | State::Gone => 300.0,
        State::Spent => 1800.0,
        State::Away => 30.0,
    }
}

/// Why it cannot be read now, before it is put into words. `state` none: only this one thing could not be read.
#[derive(Clone, Copy)]
struct Unread {
    state: Option<State>,
    until: f64,
    of: Of,
    /// Its own words, where it has any.
    text: &'static str,
    /// It is known that nothing was called: what would have changed something has not.
    undone: bool,
}

impl Unread {
    fn of(of: Of, state: Option<State>) -> Self {
        Self { state, until: 0.0, of, text: "", undone: false }
    }

    /// The words for him and the mind, which hold nothing of what has come; `tool`: what was asked for.
    fn told(self, tool: Option<&str>) -> Error {
        let Ok(words) = rules::unread(self.state, self.until, Some(self.of), self.text, sys::wall_secs()) else {
            return Error::Failed("ValueError");
        };
        if self.undone && tool.and_then(rules::changes) == Some(true) { Error::Undone(words) } else { Error::Unread(words) }
    }
}

enum Wrong {
    Unread(Unread),
    /// The run has tools besides the one it is for.
    More(BTreeSet<String>),
    /// What the Python only fell over.
    Failed(&'static str),
}

impl From<Unread> for Wrong {
    fn from(why: Unread) -> Self {
        Self::Unread(why)
    }
}

impl Wrong {
    fn told(self, tool: Option<&str>) -> Error {
        match self {
            Self::Unread(why) => why.told(tool),
            Self::More(_) => Error::Failed("_More"),
            Self::Failed(kind) => Error::Failed(kind),
        }
    }
}

fn raised(why: Raised) -> Error {
    match why {
        Raised::Python(kind) => Error::Failed(kind),
        Raised::Ours(kind, _) => Error::Failed(kind),
        Raised::Pattern(_) => Error::Failed("error"),
    }
}

/// Where the last run of each connector is noted: how it went, and nothing of what it read.
pub struct KeptAt {
    /// `VELODY_COMPANY_STATE`
    pub company: PathBuf,
    /// `VELODY_GOOGLE_STATE`
    pub google: PathBuf,
    /// `VELODY_GMAIL_STATE`
    pub gmail: PathBuf,
}

struct Inner {
    program: OsString,
    kept: KeptAt,
    /// Tools nobody knew that a run has met: denied by name from then on.
    learned: Mutex<BTreeSet<String>>,
    /// Whether an entry is private, and when that was seen.
    private: Mutex<HashMap<String, (bool, Instant)>>,
    /// What was asked and goes on.
    behind: Owned,
    /// Runs that are being ended and their folders removed.
    ending: Owned,
}

/// Claude Code as he has it on this machine, for the connectors of his account.
#[derive(Clone)]
pub struct ClaudeCode(Arc<Inner>);

/// `VELODY_CLAUDE`, the `claude` of the `PATH`, or where it is put by hand.
pub fn program() -> OsString {
    reach::program(Some("VELODY_CLAUDE"), "claude", sys::home_dir().join(".local/bin/claude"))
}

impl ClaudeCode {
    pub fn new(program: OsString, kept: KeptAt) -> Self {
        Self(Arc::new(Inner {
            program,
            kept,
            learned: Mutex::default(),
            private: Mutex::default(),
            behind: Owned::default(),
            ending: Owned::default(),
        }))
    }

    /// Waits for what is still under way, the end of every run too.
    pub async fn settle(&self) {
        self.0.behind.settle().await;
        self.0.ending.settle().await;
    }

    /// Runs `work` to its end, whether or not the one who asked stays.
    async fn owned<T: Send + 'static, F>(&self, work: impl FnOnce(Self) -> F) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.behind.start(work(self.clone())).await.map_err(|_lost| Error::Failed("the connector's work was lost"))?
    }

    fn kept_at(&self, of: Of) -> &Path {
        match of {
            Of::Microsoft => &self.0.kept.company,
            Of::Calendar => &self.0.kept.google,
            Of::Gmail => &self.0.kept.gmail,
        }
    }

    /// `state`: what the file of the last run says, when its word is one of ours; nothing else else.
    fn kept(&self, of: Of) -> Map<String, Value> {
        let written = std::fs::read_to_string(self.kept_at(of)).ok();
        let kept = written.and_then(|written| match serde_json::from_str(&written) {
            Ok(Value::Object(kept)) => Some(kept),
            _ => None,
        });
        let known = |kept: &Map<String, Value>| {
            kept.get("state").and_then(Value::as_str).is_some_and(|word| word == "on" || State::read(word).is_some())
        };
        kept.filter(known).unwrap_or_default()
    }

    /// Writes down how a run went: `word` "on", or why it failed, "" for only the one thing that was asked for.
    async fn note(&self, of: Of, mut word: &'static str, until: f64, read: bool) {
        let claude = self.clone();
        let written = sys::blocking(move || {
            let (now, before) = (sys::wall_secs(), claude.kept(of));
            // that says nothing about whether there is one
            if word == State::Away.word() && matches!(before.get("state").and_then(Value::as_str), None | Some("gone")) {
                word = State::Gone.word();
            }
            let read = if read { json!(now) } else { before.get("read").cloned().unwrap_or_else(|| json!(0.0)) };
            let kept = json!({"state": word, "at": now, "until": until, "read": read});
            sys::replace_file(claude.kept_at(of), 0o666, json_dumps(&kept, true, false, false).as_bytes())
        });
        match written.await {
            Ok(Ok(())) => {}
            Ok(Err(why)) => tracing::warn!(target: LOG, "the state is not kept: {}", why.kind()),
            Err(_lost) => tracing::warn!(target: LOG, "the state is not kept"),
        }
    }

    /// Whether the connector is there and he is signed in. It starts Claude Code and stops it before anything is asked, so it
    /// costs nothing of his quota.
    async fn look_now(&self, of: Of, again: bool) -> Result<(), Error> {
        let last = self.kept(of);
        let at = last.get("at").and_then(value::number).unwrap_or(0.0);
        let stale = matches!(last.get("state").and_then(Value::as_str), None | Some("gone" | "signed_out"))
            && sys::wall_secs() - at > rests(State::Gone);
        if !(again || stale) {
            return Ok(());
        }
        let tool = match of {
            Of::Microsoft => "outlook_calendar_search",
            Of::Calendar => "list_events",
            Of::Gmail => "search_threads",
        };
        match self.run(&format!("{}{tool}", of.prefix()), None).await {
            Ok(_) => {
                let now = self.kept(of);
                // this does not show that it is spent
                if now.get("state").and_then(Value::as_str) != Some(State::Spent.word())
                    || now.get("until").and_then(value::number).ok_or(Error::Failed("KeyError"))? < sys::wall_secs()
                {
                    self.note(of, "on", 0.0, false).await;
                }
                Ok(())
            }
            Err(Wrong::Unread(why)) => {
                self.note(of, why.state.map_or("", State::word), why.until, false).await;
                Ok(())
            }
            Err(why) => Err(why.told(None)),
        }
    }

    /// What `tool` gives for each of `inputs`, all asked for at once: the parts of its answer, as it gave them.
    async fn ask_now(&self, tool: &str, inputs: &[Value]) -> Result<Vec<Vec<Map<String, Value>>>, Error> {
        let of = Of::of_tool(tool).ok_or(Error::Failed("StopIteration"))?;
        let last = self.kept(of);
        if let Some(state) = last.get("state").and_then(Value::as_str).and_then(State::read) {
            let at = last.get("at").and_then(value::number).ok_or(Error::Failed("KeyError"))?;
            if sys::wall_secs() < at + rests(state) {
                let until = last.get("until").and_then(value::number).ok_or(Error::Failed("KeyError"))?;
                // nothing is asked while it rests
                return Err(Unread { until, undone: true, ..Unread::of(of, Some(state)) }.told(Some(tool)));
            }
        }
        let started = Instant::now();
        let found = match self.run(tool, Some(inputs)).await {
            Ok(found) => found,
            Err(why) => {
                if let Wrong::Unread(Unread { state: Some(state), until, .. }) = why {
                    self.note(of, state.word(), until, false).await;
                }
                return Err(why.told(Some(tool)));
            }
        };
        self.note(of, "on", 0.0, true).await;
        let name = tool.rsplit_once("__").map_or(tool, |(_, name)| name);
        let parts: usize = found.iter().map(Vec::len).fold(0, usize::saturating_add);
        tracing::info!(target: LOG, "{name}: {parts} parts in {:.1}s", started.elapsed().as_secs_f64());
        Ok(found)
    }

    /// `inputs` none: only whether it could be asked.
    async fn run(&self, tool: &str, inputs: Option<&[Value]>) -> Result<Vec<Vec<Map<String, Value>>>, Wrong> {
        let Some(of) = Of::of_tool(tool) else { return Err(Wrong::Failed("ValueError")) };
        let Some(writes) = rules::changes(tool) else { return Err(Wrong::Failed("ValueError")) };
        for attempt in 0..2 {
            match self.once(tool, of, inputs).await {
                Err(Wrong::More(more)) => {
                    let said = more.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
                    tracing::warn!(target: LOG, "tools nobody knew: {}", text::slice_chars(&said, None, Some(400)));
                    // denied by name from now on
                    self.0.learned.lock().unwrap_or_else(PoisonError::into_inner).extend(more);
                    // The prompt was sent before init. Even if we never saw the call, retrying a write could do it twice.
                    if writes && inputs.is_some() {
                        break;
                    }
                }
                Err(Wrong::Unread(why)) => return Err(Unread { undone: attempt == 0 && why.undone, ..why }.into()),
                found => return found,
            }
        }
        Err(Unread::of(of, Some(State::Away)).into())
    }

    /// One turn, one tool, and the hook that lets it be called only with an input of the file `asked`: what the model writes
    /// besides never reaches it.
    fn command(&self, tool: &str, folder: &Path) -> CommandSpec {
        let asked = folder.join("asked.jsonl");
        let hook = format!("{HOOK_PYTHON} {} {}", folder.join("exact.py").display(), asked.display());
        let gate = json!({"hooks": {"PreToolUse": [{"matcher": tool, "hooks": [{"type": "command", "command": hook, "timeout": 10}]}]}});
        let gate = json_dumps(&gate, true, false, false);
        let shut = rules::shut(tool, &self.0.learned.lock().unwrap_or_else(PoisonError::into_inner));
        let mut argv = vec![self.0.program.clone()];
        argv.extend(
            [
                "-p",
                "--model",
                MODEL,
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--max-turns",
                "1",
                "--tools",
                "",
                "--setting-sources",
                "",
                "--disable-slash-commands",
                "--no-chrome",
                "--permission-mode",
                "dontAsk",
                "--permission-prompts",
                "none",
                "--settings",
                &gate,
                "--system-prompt",
                SYSTEM,
                "--allowedTools",
                tool,
                "--disallowedTools",
                &shut,
            ]
            .map(OsString::from),
        );
        let mut env: BTreeMap<OsString, OsString> =
            ["HOME", "PATH", "USER", "LANG"].into_iter().filter_map(|key| Some((key.into(), std::env::var_os(key)?))).collect();
        env.extend(SURROUNDINGS.map(|(key, value)| (key.into(), value.into())));
        env.insert("XDG_CACHE_HOME".into(), folder.join("cache").into_os_string());
        env.insert("CLAUDE_CODE_TMPDIR".into(), folder.as_os_str().to_owned());
        CommandSpec {
            argv,
            env: EnvSpec::ClearWith(env),
            cwd: Some(folder.join("empty")),
            program_label: Some("claude"),
            ..CommandSpec::default()
        }
    }

    async fn once(&self, tool: &str, of: Of, inputs: Option<&[Value]>) -> Result<Vec<Vec<Map<String, Value>>>, Wrong> {
        let memory = sys::env_var("XDG_RUNTIME_DIR").unwrap_or_else(|_unset| format!("/run/user/{}", rustix::process::getuid().as_raw()));
        let memory = Path::new(&memory);
        let parent = if memory.is_dir() { memory.to_path_buf() } else { std::env::temp_dir() };
        let folder = temp::folder(&parent, "velody-company-").map_err(|_why| Wrong::Failed("OSError"))?;
        // the inputs alone: what the hook lets through, and nothing else
        let lines: Vec<String> = inputs.unwrap_or_default().iter().map(|one| json_dumps(one, false, false, false)).collect();
        // in memory, and gone with the run: nothing here has to outlast a power loss
        let written = std::fs::create_dir(folder.join("empty"))
            .and_then(|()| {
                let asked: String = lines.iter().flat_map(|line| [line.as_str(), "\n"]).collect();
                sys::replace_file_unsynced(&folder.join("asked.jsonl"), 0o666, asked.as_bytes())
            })
            .and_then(|()| sys::replace_file_unsynced(&folder.join("exact.py"), 0o666, EXACT.as_bytes()));
        if written.is_err() {
            self.end(None, folder);
            return Err(Wrong::Failed("OSError"));
        }
        let prompt = inputs.map_or_else(
            || ".".to_owned(),
            |inputs| format!("Call {tool} {} time(s), once with each of these inputs:\n{}", inputs.len(), lines.join("\n")),
        );
        match run::follow(&self.command(tool, &folder), prompt.into_bytes()) {
            Ok(mut run) => {
                let found = follow(&mut run, tool, of, inputs).await;
                self.end(Some(run), folder);
                found
            }
            Err(why) => {
                tracing::warn!(target: LOG, "claude does not start: {}", why.name());
                self.end(None, folder);
                Err(Unread { undone: true, ..Unread::of(of, Some(State::Gone)) }.into())
            }
        }
    }

    /// Asked to end, it clears away what it has noted about itself. Nobody waits for that.
    fn end(&self, run: Option<Following>, folder: PathBuf) {
        drop(self.0.ending.start(async move {
            if let Some(run) = run
                && let Err(why) = run.end(StopPolicy::TermThenKill { grace: GRACE }).await
            {
                tracing::warn!(target: LOG, "claude does not end: {}", why.name());
            }
            if sys::blocking(move || std::fs::remove_dir_all(folder)).await.map_or(true, |removed| removed.is_err()) {
                tracing::debug!(target: LOG, "a folder of a run stays");
            }
        }));
    }

    /// The entries of his company calendar that touch this time, every one of a series by itself: all of them, or none and why.
    /// What is called off is left out, and of each it is told whether it is `private`.
    async fn events_now(&self, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        let calendar = format!("{OF_SERVER}outlook_calendar_search");
        let around = |at: DateTime, days| {
            at.add_days(days).map_err(|_why| Error::Failed("OverflowError")).and_then(|at| rules::iso(at).map_err(raised))
        };
        let about = json!({"query": "*", "afterDateTime": around(first, -AROUND_DAYS)?, "beforeDateTime": around(last, AROUND_DAYS)?,
            "order": "oldest", "limit": PAGE});
        let from = |offset: usize| {
            let mut one = about.clone();
            if let Some(one) = one.as_object_mut() {
                one.insert("offset".to_owned(), offset.into());
            }
            one
        };
        let mut pages = self.ask_now(&calendar, &[from(0), from(PAGE)]).await?;
        let first_page = pages.first().map_or(&[][..], Vec::as_slice);
        let total = first_page.iter().find_map(|part| part.get("totalResultCount").and_then(value::int));
        // nothing at all came: there is nothing
        let total = total.or_else(|| first_page.is_empty().then_some(0));
        let most = PAGE.saturating_mul(PAGES);
        let Some(total) = total.filter(|total| *total <= i128::try_from(most).unwrap_or(i128::MAX)) else {
            tracing::warn!(target: LOG, "the number of entries is {}", if total.is_none() { "unknown" } else { "too large" });
            return Err(Unread::of(Of::Microsoft, Some(State::Away)).told(None));
        };
        let total = usize::try_from(total).unwrap_or(0);
        if total > PAGE.saturating_mul(2) {
            let rest: Vec<Value> = (PAGE.saturating_mul(2)..total).step_by(PAGE).map(from).collect();
            pages.extend(self.ask_now(&calendar, &rest).await?);
        }
        // by id, in the order first met
        let mut found: Vec<(String, Map<String, Value>)> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for part in pages.into_iter().flatten().filter(|part| part.contains_key("start")) {
            let id = key(part.get("id").ok_or(Error::Failed("KeyError"))?)?;
            match at.get(&id).and_then(|at| found.get_mut(*at)) {
                Some(held) => held.1 = part,
                None => {
                    at.insert(id.clone(), found.len());
                    found.push((id, part));
                }
            }
        }
        if found.len() < total {
            tracing::warn!(target: LOG, "{} of {total} entries have come", found.len());
            return Err(Unread::of(Of::Microsoft, Some(State::Away)).told(None));
        }
        let mut near = Vec::new();
        for (id, event) in found {
            if !event.get("isCancelled").is_some_and(value::truthy)
                && here(&event, "start")?.civil() < last.civil()
                && here(&event, "end")?.civil() >= first.civil()
            {
                near.push((id, event));
            }
        }
        let private = self.are_private(&near).await?;
        Ok(near
            .into_iter()
            .zip(private)
            .map(|((_, mut event), private)| {
                event.insert("private".to_owned(), private.into());
                event
            })
            .collect())
    }

    /// The list does not say it; each entry by itself does. Of its other contents nothing is looked at.
    async fn are_private(&self, entries: &[(String, Map<String, Value>)]) -> Result<Vec<bool>, Error> {
        let now = Instant::now();
        let held = |id: &str| self.0.private.lock().unwrap_or_else(PoisonError::into_inner).get(id).copied();
        let new: Vec<&(String, Map<String, Value>)> =
            entries.iter().filter(|(id, _)| held(id).is_none_or(|(_, seen)| now.duration_since(seen) > SURE)).collect();
        let whole = format!("{OF_SERVER}read_resource");
        for some in new.chunks(PAGE) {
            let asked: Vec<Value> = some
                .iter()
                .map(|(_, event)| Ok(json!({"uri": event.get("uri").ok_or(Error::Failed("KeyError"))?})))
                .collect::<Result<_, Error>>()?;
            for ((id, _), parts) in some.iter().zip(self.ask_now(&whole, &asked).await?) {
                let said = parts.first().ok_or(Error::Failed("ValueError"))?;
                let sensitivity = said.get("sensitivity").ok_or_else(|| Unread::of(Of::Microsoft, Some(State::Away)).told(None))?;
                let private = sensitivity.as_str() != Some("normal");
                self.0.private.lock().unwrap_or_else(PoisonError::into_inner).insert(id.clone(), (private, now));
            }
        }
        entries.iter().map(|(id, _)| held(id).map(|(private, _)| private).ok_or(Error::Failed("KeyError"))).collect()
    }

    /// The mails that fit (`velody_logic::private_read::search` says what a search is made of), the newest first.
    async fn mails_now(&self, asked: &Search) -> Result<Mails, Error> {
        // The index knows no field for the subject, and a folder goes with no days beside words: what it cannot be asked for is
        // looked at here.
        let words: Vec<&str> = asked.words.iter().chain(&asked.subject).map(String::as_str).collect();
        if asked.to.iter().any(|one| !one.contains('@')) || asked.to.len() > 1 {
            return Err(Error::Unread("회사 계정에서는 받는 사람을 메일 주소 하나로만 찾을 수 있다".to_owned()));
        }
        let mut about = Map::from_iter([("limit".to_owned(), json!(PAGE))]);
        if !words.is_empty() {
            about.insert("query".to_owned(), words.join(" ").into());
        }
        if let Some(to) = asked.to.first() {
            about.insert("recipient".to_owned(), to.as_str().into());
        }
        if !asked.from.is_empty() {
            about.insert("sender".to_owned(), asked.from.join(" ").into());
        }
        let (sent, by_index) = (asked.place == Where::Sent, !words.is_empty() || !asked.to.is_empty());
        if sent {
            about.insert("folderName".to_owned(), "Sent Items".into());
        }
        if !(sent && by_index) {
            for (key, at) in [("afterDateTime", asked.since), ("beforeDateTime", asked.until)] {
                if let Some(at) = at {
                    about.insert(key.to_owned(), rules::iso(at).map_err(raised)?.into());
                }
            }
        }
        // of the inbox alone
        let newest = asked.place == Where::Inbox && !by_index && asked.from.is_empty();
        if newest {
            about.insert("order".to_owned(), "newest".into());
        }
        let page = i64::try_from(PAGE).unwrap_or(i64::MAX);
        // such a search has no second page
        let more = (asked.unread || asked.attachments || !asked.subject.is_empty() || asked.max > page) && !(sent && by_index);
        let asked_for: Vec<Value> = (0..if more { 3 } else { 1 })
            .map(|n: usize| {
                let mut one = about.clone();
                one.insert("offset".to_owned(), PAGE.saturating_mul(n).into());
                Value::Object(one)
            })
            .collect();
        let pages = self.ask_now(&format!("{OF_SERVER}outlook_email_search"), &asked_for).await?;
        let full = pages.last().map_or(0, |page| page.iter().filter(|part| part.contains_key("uri")).count()) == PAGE;
        let uri =
            |part: &Map<String, Value>| part.get("uri").and_then(Value::as_str).filter(|uri| uri.starts_with(MAIL)).map(str::to_owned);
        let mut found: Vec<Map<String, Value>> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for part in pages.into_iter().flatten() {
            let Some(uri) = uri(&part) else { continue };
            match at.get(&uri).and_then(|at| found.get_mut(*at)) {
                Some(held) => *held = part,
                None => {
                    at.insert(uri, found.len());
                    found.push(part);
                }
            }
        }
        let mut fit: Vec<(String, Letter)> = Vec::new();
        for mail in &found {
            if mail.get("isDraft").is_some_and(value::truthy) {
                continue;
            }
            if let Some(letter) = letter(mail, asked)? {
                fit.push(letter);
            }
        }
        fit.sort_by(|(one, _), (other, _)| other.cmp(one));
        let most = usize::try_from(asked.max).unwrap_or(0);
        let more = fit.len() > most || full;
        let looked_in = if sent {
            "the sent mails"
        } else if newest {
            "the inbox"
        } else {
            "all folders, deleted and junk mail too"
        };
        Ok(Mails { mails: fit.into_iter().take(most).map(|(_, letter)| letter).collect(), more, looked_in: looked_in.to_owned() })
    }

    /// One mail: its text, bounded, with what it answers below it, and of what is attached the names.
    async fn mail_now(&self, id: &str) -> Result<Mail, Error> {
        let none = || Error::Unread(NO_SUCH_MAIL.to_owned());
        let shaped = Re::new(r"[A-Za-z0-9_%=+-]+", Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
        let rest = id.strip_prefix(ID).ok_or_else(none)?;
        if shaped.fullmatch(rest).map_err(|_why| Error::Failed("error"))?.is_none() {
            return Err(none());
        }
        let answers = self.ask_now(&format!("{OF_SERVER}read_resource"), &[json!({"uri": format!("{MAIL}{rest}")})]).await?;
        let said = answers.first().and_then(|parts| parts.first()).ok_or(Error::Failed("ValueError"))?;
        let body = said.get("body").ok_or_else(none)?;
        let body = object(Some(body))?;
        let field = |key| body.and_then(|body| body.get(key));
        let content = match field("content").filter(|said| value::truthy(said)) {
            None => "",
            Some(Value::String(content)) => content,
            Some(_) => return Err(Error::Failed("TypeError")),
        };
        let written = if field("contentType").and_then(Value::as_str) == Some("html") {
            rules::plain(content).map_err(raised)?
        } else {
            content.to_owned()
        };
        let mut names = Vec::new();
        for one in list(said.get("attachments"))? {
            let one = one.as_object().ok_or(Error::Failed("AttributeError"))?;
            if !one.get("isInline").is_some_and(value::truthy) {
                names.push(or_empty(one, "name"));
            }
        }
        let person = |one: Option<&Map<String, Value>>| who(one.and_then(|one| one.get("name")), one.and_then(|one| one.get("address")));
        let people = |key| -> Result<Vec<Value>, Error> {
            list(said.get(key))?.iter().take(20).map(|one| person(Some(one.as_object().ok_or(Error::Failed("TypeError"))?))).collect()
        };
        let subject = or_empty(said, "subject");
        let from = person(object(said.get("sender"))?)?;
        let (to, cc) = (people("toRecipients")?, people("ccRecipients")?);
        let at = came(said)?.strftime("%Y-%m-%d %H:%M").map_err(|_why| Error::Failed("ValueError"))?;
        let mut told = text::slice_chars(&written, None, i64::try_from(BODY_CHARS).ok());
        if told.len() < written.len() {
            told.push_str(" [...]");
        }
        Ok(Mail { id: id.to_owned(), subject, from, to, cc, at, text: told, attachments: names })
    }
}

/// `claude`'s stream, until the tool has answered every input, or it is known that it will not.
async fn follow(run: &mut Following, tool: &str, of: Of, inputs: Option<&[Value]>) -> Result<Vec<Vec<Map<String, Value>>>, Wrong> {
    let shape = || Wrong::Failed("TypeError");
    let until = Instant::now().checked_add(LIMIT).ok_or(Wrong::Failed("OverflowError"))?;
    // the calls it has made, by their id, and what each was called with
    let mut asked: Vec<(Value, Value)> = Vec::new();
    let mut found: BTreeMap<usize, Vec<Map<String, Value>>> = BTreeMap::new();
    let mut spent = 0.0;
    loop {
        let row = match timeout_at(until, run.line()).await {
            Err(_elapsed) => {
                tracing::warn!(target: LOG, "no answer in {}s", LIMIT.as_secs());
                // it may have been asked
                return Err(Unread::of(of, Some(State::Away)).into());
            }
            Ok(Ok(Some(row))) => row,
            Ok(Ok(None) | Err(_)) => {
                tracing::warn!(target: LOG, "claude ended without an answer");
                // spent, and nothing asked yet: his quota has stopped it; else it may have been asked
                let why = spent_or_away(of, spent);
                return Err(Unread { undone: why.state == Some(State::Spent) && asked.is_empty(), ..why }.into());
            }
        };
        let Ok(Value::Object(event)) = serde_json::from_slice::<Value>(&row) else { continue };
        let Some(kind) = event.get("type") else { continue };
        let kind = kind.as_str().unwrap_or_default();
        if kind == "system" && event.get("subtype").and_then(Value::as_str) == Some("init") {
            let mut stands: HashMap<&str, &Value> = HashMap::new();
            let mut servers = false;
            for server in event.get("mcp_servers").and_then(Value::as_array).into_iter().flatten() {
                let server = server.as_object().ok_or(Wrong::Failed("AttributeError"))?;
                servers = true;
                if let Some(name) = server.get("name").and_then(Value::as_str) {
                    stands.insert(name, server.get("status").unwrap_or(&Value::Null));
                }
            }
            let tools = event.get("tools").ok_or(Wrong::Failed("KeyError"))?.as_array().ok_or_else(shape)?;
            if !tools.iter().any(|one| one.as_str() == Some(tool)) {
                let status = stands.get(of.server()).map_or_else(|| "None".to_owned(), |status| value::str(status));
                tracing::warn!(target: LOG, "no connector: {status}");
                let state = if servers { State::Gone } else { State::SignedOut };
                return Err(Unread { undone: true, ..Unread::of(of, Some(state)) }.into());
            }
            let mut more = BTreeSet::new();
            for one in tools.iter().filter(|one| one.as_str() != Some(tool)) {
                more.insert(one.as_str().ok_or_else(shape)?.to_owned());
            }
            if !more.is_empty() {
                return Err(Wrong::More(more));
            }
            if inputs.is_none() {
                return Ok(Vec::new());
            }
        } else if kind == "rate_limit_event" {
            let about = event.get("rate_limit_info").filter(|about| value::truthy(about));
            let about = about.map(|about| about.as_object().ok_or(Wrong::Failed("AttributeError"))).transpose()?;
            spent = 0.0;
            if about.and_then(|about| about.get("status")).and_then(Value::as_str) == Some("rejected") {
                spent = match about.and_then(|about| about.get("resetsAt")).filter(|at| value::truthy(at)) {
                    Some(Value::String(written)) => velody_logic::py::num::float_of(written).map_err(|_why| Wrong::Failed("ValueError"))?,
                    Some(at) => value::number(at).ok_or_else(shape)?,
                    None => 0.0,
                };
                if spent == 0.0 {
                    spent = 1.0;
                }
            }
        } else if kind == "assistant" {
            if let Some(error) = event.get("error").filter(|error| value::truthy(error)) {
                tracing::warn!(target: LOG, "claude says no: {}", text::slice_chars(&value::str(error), None, Some(40)));
                let state = match error {
                    Value::Array(_) | Value::Object(_) => return Err(shape()),
                    Value::String(word) => match word.as_str() {
                        "authentication_failed" | "oauth_org_not_allowed" => State::SignedOut,
                        "rate_limit" | "billing_error" => State::Spent,
                        _ => State::Away,
                    },
                    Value::Null | Value::Bool(_) | Value::Number(_) => State::Away,
                };
                return Err(Unread { until: spent, undone: asked.is_empty(), ..Unread::of(of, Some(state)) }.into());
            }
            for part in content(&event)? {
                let part = part.as_object().ok_or(Wrong::Failed("AttributeError"))?;
                if part.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let input = part.get("input").unwrap_or(&Value::Null);
                let ours = part.get("name").and_then(Value::as_str) == Some(tool)
                    && inputs.ok_or_else(shape)?.iter().any(|one| value::equal(one, input));
                if !ours {
                    tracing::warn!(target: LOG, "it was not asked what it should have been");
                    // the hook refuses that input
                    return Err(Unread { undone: asked.is_empty(), ..Unread::of(of, None) }.into());
                }
                // a second call with the same input is refused by the hook, and its refusal is nobody's answer
                if !asked.iter().any(|(_, held)| value::equal(held, input)) {
                    let id = part.get("id").ok_or(Wrong::Failed("KeyError"))?.clone();
                    match asked.iter_mut().find(|(known, _)| *known == id) {
                        Some(held) => held.1 = input.clone(),
                        None => asked.push((id, input.clone())),
                    }
                }
            }
        } else if kind == "user" {
            for part in content(&event)? {
                let Some(part) = part.as_object().filter(|part| part.get("type").and_then(Value::as_str) == Some("tool_result")) else {
                    continue;
                };
                let id = part.get("tool_use_id").unwrap_or(&Value::Null);
                let Some((_, input)) = asked.iter().find(|(known, _)| known == id) else { continue };
                if part.get("is_error").is_some_and(value::truthy) {
                    // refused before it was done; of several, another may have been done
                    let only = inputs.is_some_and(|inputs| inputs.len() == 1);
                    return Err(failed(part.get("content"), of, only)?.into());
                }
                let inputs = inputs.ok_or_else(shape)?;
                let at = inputs.iter().position(|one| value::equal(one, input)).ok_or(Wrong::Failed("ValueError"))?;
                found.insert(at, parts(part.get("content"))?);
            }
            if inputs.is_some_and(|inputs| found.len() == inputs.len()) {
                return Ok(found.into_values().collect());
            }
        } else if kind == "result" {
            let subtype = event.get("subtype").map_or_else(|| "None".to_owned(), value::str);
            tracing::warn!(target: LOG, "claude is done and has not asked: {}", text::slice_chars(&subtype, None, Some(40)));
            return Err(Unread { undone: asked.is_empty(), ..spent_or_away(of, spent) }.into());
        }
    }
}

fn spent_or_away(of: Of, spent: f64) -> Unread {
    let state = if spent == 0.0 { State::Away } else { State::Spent };
    Unread { until: spent, ..Unread::of(of, Some(state)) }
}

/// `event["message"]["content"]`, to be gone through.
fn content(event: &Map<String, Value>) -> Result<&[Value], Wrong> {
    let message = event.get("message").ok_or(Wrong::Failed("KeyError"))?;
    match message.as_object().ok_or(Wrong::Failed("TypeError"))?.get("content").ok_or(Wrong::Failed("KeyError"))? {
        Value::Array(parts) => Ok(parts),
        // what Python goes through letter by letter and key by key, and finds nothing in
        Value::String(text) if text.is_empty() => Ok(&[]),
        Value::String(_) | Value::Object(_) if event.get("type").and_then(Value::as_str) == Some("user") => Ok(&[]),
        Value::Object(map) if map.is_empty() => Ok(&[]),
        Value::String(_) | Value::Object(_) => Err(Wrong::Failed("AttributeError")),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(Wrong::Failed("TypeError")),
    }
}

/// What an answer that says it has failed means; its words are not kept.
fn failed(content: Option<&Value>, of: Of, only: bool) -> Result<Unread, Wrong> {
    let said = match content {
        Some(Value::Array(parts)) => {
            let mut texts = Vec::new();
            for part in parts.iter().filter_map(Value::as_object) {
                texts.push(part.get("text").map_or(Ok(""), |text| text.as_str().ok_or(Wrong::Failed("TypeError")))?);
            }
            texts.join(" ")
        }
        Some(other) => value::str(other),
        None => String::new(),
    };
    // the connector is on the account and is not connected: nobody can use it
    if said.contains("needs to be connected in claude.ai") {
        return Ok(Unread { undone: only, ..Unread::of(of, Some(State::Gone)) });
    }
    tracing::warn!(target: LOG, "the tool has failed");
    Ok(Unread::of(of, None))
}

/// The parts of an answer of a tool.
fn parts(content: Option<&Value>) -> Result<Vec<Map<String, Value>>, Wrong> {
    let texts = match content {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(parts)) => {
            let mut texts = Vec::new();
            for part in parts {
                let part = part.as_object().ok_or(Wrong::Failed("AttributeError"))?;
                texts.push(match part.get("text").filter(|text| value::truthy(text)) {
                    None => "",
                    Some(text) => text.as_str().ok_or(Wrong::Failed("TypeError"))?,
                });
            }
            texts
        }
        // what Python goes through key by key, or cannot go through at all
        Some(Value::Object(map)) if !map.is_empty() => return Err(Wrong::Failed("AttributeError")),
        Some(other) if value::truthy(other) => return Err(Wrong::Failed("TypeError")),
        _ => Vec::new(),
    };
    Ok(rules::parts(texts))
}

/// What an entry is known by, as a key of a Python dict.
fn key(id: &Value) -> Result<String, Error> {
    match id {
        Value::String(id) => Ok(format!("s{id}")),
        Value::Array(_) | Value::Object(_) => Err(Error::Failed("TypeError")),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(value::number(id).map_or_else(|| "none".to_owned(), |n| format!("n{n}"))),
    }
}

/// The time of an entry at `end` of it, on his clock. The second name of its zone is looked at only where the first says
/// nothing.
fn here(event: &Map<String, Value>, end: &str) -> Result<DateTime, Error> {
    let at = event.get(end).ok_or(Error::Failed("KeyError"))?.as_object().ok_or(Error::Failed("TypeError"))?;
    let said = |value: &Value| value.as_str().map(str::to_owned).ok_or(Error::Failed("TypeError"));
    let date_time = said(at.get("dateTime").ok_or(Error::Failed("KeyError"))?)?;
    let zone = match at.get("ianaTimeZone").filter(|zone| value::truthy(zone)) {
        Some(zone) => said(zone)?,
        None => said(at.get("timeZone").ok_or(Error::Failed("KeyError"))?)?,
    };
    rules::here(&Stamp { date_time, iana_time_zone: Some(zone), time_zone: None }).map_err(raised)
}

/// When a mail has come, on his clock.
fn came(mail: &Map<String, Value>) -> Result<DateTime, Error> {
    let written = mail.get("receivedDateTime").ok_or(Error::Failed("KeyError"))?.as_str().ok_or(Error::Failed("TypeError"))?;
    rules::came(written).map_err(raised)
}

/// `map.get(key) or ""`, whatever stands there.
fn or_empty(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).filter(|said| value::truthy(said)).cloned().unwrap_or_else(|| "".into())
}

/// The mapping there, none when nothing stands there.
fn object(said: Option<&Value>) -> Result<Option<&Map<String, Value>>, Error> {
    said.filter(|said| value::truthy(said)).map(|said| said.as_object().ok_or(Error::Failed("TypeError"))).transpose()
}

/// The list there, empty when nothing stands there.
fn list(said: Option<&Value>) -> Result<&[Value], Error> {
    match said.filter(|said| value::truthy(said)) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(Error::Failed("TypeError")),
    }
}

/// `who(name, address)` of what a connector says, which need not be text.
fn who(name: Option<&Value>, address: Option<&Value>) -> Result<Value, Error> {
    let address = match address.filter(|said| value::truthy(said)) {
        None => "",
        Some(Value::String(address)) => address,
        Some(_) => return Err(Error::Failed("AttributeError")),
    };
    Ok(match name.filter(|said| value::truthy(said)) {
        None => rules::who("", address).into(),
        Some(Value::String(name)) => rules::who(name, address).into(),
        Some(name) => match rules::who("", address) {
            address if address.is_empty() => name.clone(),
            address => format!("{} <{address}>", value::str(name)).into(),
        },
    })
}

/// A mail as a search tells of it, with what it is sorted by; none when it does not fit.
fn letter(mail: &Map<String, Value>, asked: &Search) -> Result<Option<(String, Letter)>, Error> {
    let at = came(mail)?;
    let subject = match mail.get("subject").filter(|said| value::truthy(said)) {
        None => None,
        Some(Value::String(subject)) => Some(subject.clone()),
        Some(_) => return Err(Error::Failed("AttributeError")),
    };
    let received = mail.get("receivedDateTime").and_then(Value::as_str).unwrap_or_default();
    let found = Found {
        received: received.to_owned(),
        subject,
        is_read: mail.get("isRead").cloned().unwrap_or(Value::Null),
        has_attachments: mail.get("hasAttachments").cloned().unwrap_or(Value::Null),
    };
    if !rules::fits(&found, asked).map_err(raised)? {
        return Ok(None);
    }
    let summary = match mail.get("summary").filter(|said| value::truthy(said)) {
        None => "",
        Some(Value::String(summary)) => summary,
        Some(_) => return Err(Error::Failed("AttributeError")),
    };
    let uri = mail.get("uri").and_then(Value::as_str).unwrap_or_default();
    let letter = Letter {
        id: format!("{ID}{}", uri.strip_prefix(MAIL).unwrap_or(uri)),
        subject: or_empty(mail, "subject"),
        from: who(mail.get("senderName"), mail.get("sender"))?,
        at: at.strftime("%Y-%m-%d %H:%M").map_err(|_why| Error::Failed("ValueError"))?,
        unread: found.is_read == Value::Bool(false),
        attachments: found.has_attachments == Value::Bool(true),
        begins: text::slice_chars(&text::split(summary).join(" "), None, Some(300)),
    };
    Ok(Some((found.received, letter)))
}

impl Connector for ClaudeCode {
    fn there(&self, of: Of) -> bool {
        rules::there(&Value::Object(self.kept(of)))
    }

    async fn look(&self, of: Of) {
        if let Err(why) = self.owned(|claude| async move { claude.look_now(of, false).await }).await {
            tracing::warn!(target: LOG, "the connector could not be looked at: {why}");
        }
    }

    async fn events(&self, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        self.owned(|claude| async move { claude.events_now(first, last).await }).await
    }

    async fn mails(&self, asked: &Search) -> Result<Mails, Error> {
        let asked = asked.clone();
        self.owned(|claude| async move { claude.mails_now(&asked).await }).await
    }

    async fn mail(&self, id: &str) -> Result<Mail, Error> {
        let id = id.to_owned();
        self.owned(|claude| async move { claude.mail_now(&id).await }).await
    }

    async fn ask(&self, tool: &str, inputs: Vec<Value>) -> Result<Vec<Vec<Map<String, Value>>>, Error> {
        let tool = tool.to_owned();
        self.owned(|claude| async move { claude.ask_now(&tool, &inputs).await }).await
    }
}

impl Claude for ClaudeCode {
    fn state(&self) -> Kept {
        let kept = self.kept(Of::Microsoft);
        let number = |key| kept.get(key).and_then(value::number).unwrap_or(0.0);
        let state = kept
            .get("state")
            .and_then(Value::as_str)
            .and_then(|word| if word == "on" { Some(KeptState::On) } else { State::read(word).map(KeptState::Failed) });
        Kept { state, at: number("at"), until: number("until"), read: number("read") }
    }

    async fn look_again(&self, again: bool) -> Result<(), Error> {
        self.owned(|claude| async move { claude.look_now(Of::Microsoft, again).await }).await
    }
}
