//! O12: `velody_out::queue`, asked as `W3/outside/queue/ops.py` asks the Python. Its other end, `up.py`, is started by both sides
//! alike: the tree's own `velody-queue`, or a made-up one.

use serde_json::{Map, Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep};
use velody_logic::job_queue::{self, Book, Changes, Summary, Table};
use velody_logic::sys;
use velody_out::queue::{self, Desk, Line, Lost, Why};
use velody_out::run::{CollectSpec, CommandSpec, OutputData, StdinSpec, collect};

/// What one case holds: the other end of the line, and the queue's ids in the order they were seen in.
#[derive(Default)]
pub(crate) struct Case {
    server: Option<Child>,
    port: u16,
    room: PathBuf,
    jobs: Vec<String>,
}

enum Failed {
    /// The line failed; only the words about the proof are told apart.
    Line(&'static str),
    Kit(String),
}

impl From<io::Error> for Failed {
    fn from(why: io::Error) -> Self {
        Self::Kit(why.to_string())
    }
}

impl From<Why> for Failed {
    fn from(why: Why) -> Self {
        Self::Line(if matches!(why, Why::Unproven) { "queue proof missing or invalid" } else { "" })
    }
}

impl From<Lost> for Failed {
    fn from(lost: Lost) -> Self {
        lost.why.into()
    }
}

impl From<queue::DiskError> for Failed {
    fn from(_: queue::DiskError) -> Self {
        Self::Line("")
    }
}

fn kit(why: impl ToString) -> Failed {
    Failed::Kit(why.to_string())
}

/// What the product could not do: the line or the disk failed.
fn failed<E>(_why: E) -> Failed {
    Failed::Line("")
}

/// The tree that is judged.
fn tree() -> io::Result<PathBuf> {
    sys::env_var("VELODY_WORLD_TREE").map(PathBuf::from).map_err(io::Error::other)
}

/// The folder of the two scripts of this slice.
fn scripts() -> io::Result<PathBuf> {
    Ok(tree()?.join("tools/native/world/slices/queue"))
}

fn home() -> io::Result<PathBuf> {
    std::env::home_dir().ok_or_else(|| io::Error::other("no home"))
}

/// A job id at the head of `text`, and what follows it.
fn job_id(text: &str) -> Option<(&str, &str)> {
    let (id, rest) = text.split_at_checked(34)?;
    (id.starts_with("q-") && id.bytes().skip(2).all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some((id, rest))
}

/// What follows `shape` at the head of `text`; a `0` of the shape is any digit.
fn shaped<'a>(text: &'a str, shape: &str) -> Option<&'a str> {
    let (head, rest) = text.split_at_checked(shape.len())?;
    head.bytes().zip(shape.bytes()).all(|(b, s)| if s == b'0' { b.is_ascii_digit() } else { b == s }).then_some(rest)
}

/// What follows a time at the head of `text`.
fn after_time(text: &str) -> Option<&str> {
    let mut rest = shaped(text, "0000-00-00T00:00:00")?;
    if let Some(fraction) = rest.strip_prefix('.') {
        let after = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() < fraction.len() {
            rest = after;
        }
    }
    if let Some(after) = rest.strip_prefix('Z') {
        return Some(after);
    }
    Some(rest.strip_prefix(['+', '-']).and_then(|zone| shaped(zone, "00:00")).unwrap_or(rest))
}

fn run(program: Vec<String>, line: &Value) -> CollectSpec {
    CollectSpec {
        command: CommandSpec { argv: program.into_iter().map(Into::into).collect(), ..CommandSpec::default() },
        stdin: StdinSpec::Bytes(format!("{line}\n").into_bytes()),
        timeout: Some(Duration::from_secs(30)),
        ..CollectSpec::default()
    }
}

/// One call done by the other side, for what this one left to be read and written on: by the old code while today's Python is judged
/// against; in a replay of kept cases there is none, and this program does it in a process of its own.
async fn other_side(name: &str, args: &Value) -> Result<Value, Failed> {
    let argv = if sys::env_var("VELODY_WORLD_OTHER").is_ok_and(|other| other == "python") {
        vec!["/usr/bin/python3".to_owned(), "-B".to_owned(), scripts()?.join("ops.py").display().to_string(), tree()?.display().to_string()]
    } else {
        vec![std::env::current_exe()?.display().to_string(), "queue".to_owned()]
    };
    let line = json!({"calls": [{"call": format!("queue.{name}"), "args": args}]});
    let done = collect(&run(argv, &line)).await.map_err(kit)?;
    let Some(OutputData::Bytes(out)) = done.stdout else { return Err(Failed::Kit("no output".into())) };
    let said: Value = serde_json::from_slice(&out).map_err(kit)?;
    said.pointer("/results/0/got").cloned().ok_or_else(|| Failed::Kit(said.to_string()))
}

fn changes(value: &Value) -> Result<Changes, Failed> {
    let mut changes = Changes::default();
    for (name, value) in value.as_object().ok_or_else(|| kit("changes are no object"))? {
        let rows = || value.as_object().cloned().ok_or_else(|| kit("a table that is no object"));
        match name.as_str() {
            "after" => changes.after = value.as_u64(),
            "order_no" => changes.order_no = value.as_u64(),
            _ => changes.tables.push((table(name)?, rows()?)),
        }
    }
    Ok(changes)
}

fn table(name: &str) -> Result<Table, Failed> {
    [Table::Orders, Table::Open, Table::Told].into_iter().find(|table| table.name() == name).ok_or_else(|| kit("no such table"))
}

fn texts(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

impl Case {
    /// The queue's random ids by the order they were seen in, its times as one word.
    fn text(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        loop {
            let mut chars = rest.chars();
            let Some(first) = chars.next() else { return out };
            if let Some((id, after)) = job_id(rest) {
                let at = self.jobs.iter().position(|seen| seen == id).unwrap_or_else(|| {
                    self.jobs.push(id.to_owned());
                    self.jobs.len().saturating_sub(1)
                });
                out.push_str(&format!("$q{}", at.saturating_add(1)));
                rest = after;
            } else if let Some(after) = after_time(rest) {
                out.push_str("TIME");
                rest = after;
            } else {
                out.push(first);
                rest = chars.as_str();
            }
        }
    }

    fn normal(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => items.iter().map(|item| self.normal(item)).collect(),
            Value::Object(fields) => {
                Value::Object(fields.iter().map(|(name, value)| (self.text(name), self.normal(value))).collect::<Map<_, _>>())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        }
    }

    fn real_id(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for number in (1..=9).rev() {
            let id = self.jobs.get(usize::saturating_sub(number, 1)).cloned().unwrap_or_else(|| format!("q-{}", "0".repeat(32)));
            text = text.replace(&format!("$q{number}"), &id);
        }
        text
    }

    fn load_text(&mut self, path: &Path) -> Result<Value, Failed> {
        let text = queue::load(path).map_err(failed)?.encode();
        Ok(json!({"text": self.text(&text)}))
    }

    async fn up(&mut self, kind: &str, scenario: Option<&Value>) -> Result<Value, Failed> {
        static NEXT: AtomicU16 = AtomicU16::new(18300);
        self.end().await?;
        self.port = NEXT.fetch_add(1, Ordering::Relaxed);
        self.room = PathBuf::from(format!("/tmp/vqr-{}-{}", std::process::id(), self.port));
        std::fs::create_dir(&self.room)?;
        let mut command = Command::new("/usr/bin/python3");
        command.arg("-B").arg(scripts()?.join("up.py")).arg(tree()?).arg(kind).arg(&self.room).arg(self.port.to_string());
        if kind == "made" {
            let scenario = scenario.ok_or_else(|| kit("no scenario"))?.to_string();
            sys::replace_file(&self.room.join("scenario.json"), 0o600, scenario.as_bytes())?;
        }
        let mut child = sys::tokio_spawn(command.stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true))?;
        let mut ready = String::new();
        let out = child.stdout.take().ok_or_else(|| kit("no output of the other end"))?;
        BufReader::new(out).read_line(&mut ready).await?;
        self.server = Some(child);
        if ready == "ready\n" { Ok(Value::Null) } else { Err(Failed::Kit("the other end did not start".into())) }
    }

    pub(crate) async fn end(&mut self) -> io::Result<()> {
        if let Some(mut server) = self.server.take() {
            drop(server.stdin.take());
            server.wait().await?;
        }
        self.jobs.clear();
        Ok(())
    }

    async fn request(&mut self, line: &mut Line, method: &str, target: &str, body: &str, key: &str) -> Result<Value, Lost> {
        let headers = [("Idempotency-Key", key)];
        let headers = if key.is_empty() { &headers[..0] } else { &headers[..] };
        let (target, body) = (self.real_id(target), self.real_id(body));
        let reply = line.exchange(method, &target, body.as_bytes(), headers, false).await?;
        Ok(json!({"status": reply.status, "row": self.normal(&reply.body)}))
    }

    async fn news(&mut self, after: u64) -> Result<Value, Failed> {
        let mut line = Line::connect(self.port, &queue::token_file()?).await?;
        let reply = line.exchange("GET", &format!("/v1/news?after={after}"), b"", &[], true).await?;
        if reply.status != 200 {
            return Ok(json!({"status": reply.status, "row": reply.body}));
        }
        let began = Instant::now();
        let (mut buffer, mut frames) = (Vec::new(), Vec::new());
        while !frames.iter().any(|frame: &String| frame == ": beat" || frame == ": bye") {
            buffer.extend(line.chunk(Duration::from_secs(8).saturating_sub(began.elapsed())).await?);
            while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                let after = buffer.split_off(at.saturating_add(2));
                let mut frame = std::mem::replace(&mut buffer, after);
                frame.truncate(at);
                frames.push(String::from_utf8(frame).map_err(kit)?);
            }
        }
        let frames: Vec<String> = frames.iter().filter(|frame| *frame != ": beat").map(|frame| self.text(frame)).collect();
        Ok(json!({"status": reply.status, "frames": frames}))
    }

    async fn keep(&mut self, path: &str, back: &[String], with: impl AsyncFnOnce(&Desk) -> Result<(), Failed>) -> Result<PathBuf, Failed> {
        let path = home()?.join(path);
        let desk = Desk::new(path.clone());
        desk.load().await.map_err(failed)?;
        desk.book().back = back.iter().map(|id| self.real_id(id)).collect();
        with(&desk).await?;
        Ok(path)
    }

    fn views(&self, args: &[Value]) -> Result<Value, Failed> {
        let path = home()?.join(args.first().and_then(Value::as_str).unwrap_or(""));
        let seen = args.get(3).and_then(Value::as_array).into_iter().flatten().map(|row| {
            let text = |name: &str| row.get(name).and_then(Value::as_str).unwrap_or("").to_owned();
            Summary {
                id: text("id"),
                title: text("title"),
                device: text("device"),
                state: text("state"),
                strict: row.get("strict").and_then(Value::as_bool).unwrap_or(false),
                s: text("s"),
                kind: text("kind"),
            }
        });
        let now = 1000.0;
        let book = Book {
            data: Some(queue::load(&path).map_err(failed)?),
            back: texts(args.get(1)).into_iter().collect(),
            unwritten: texts(args.get(2)).into_iter().collect(),
            seen: seen.collect(),
            heard: args.get(4).and_then(Value::as_f64).map(|age| now - age),
        };
        let (devices, ids, kinds) = (texts(args.get(5)), texts(args.get(6)), texts(args.get(7)));
        Ok(json!({
            "taken_back": ids.iter().map(|id| book.taken_back(id)).collect::<Vec<_>>(),
            "waits": ids.iter().map(|id| book.waits(id)).collect::<Vec<_>>(),
            "jobs": book.jobs(now).collect::<Vec<_>>(),
            "pills": devices.iter().map(|device| book.pills(device, now)).collect::<Vec<_>>(),
            "pending": devices.iter().map(|device| book.pending(device)).collect::<Vec<_>>(),
            "unseen": devices.iter().map(|device| book.unseen(device, now)).collect::<Vec<_>>(),
            "making": devices.iter().flat_map(|device| kinds.iter().map(|kind| book.making(device, kind))).collect::<Vec<_>>(),
        }))
    }

    async fn killed_save(&mut self, args: &[Value]) -> Result<Value, Failed> {
        static NEXT: AtomicU16 = AtomicU16::new(1);
        let step = args.first().and_then(Value::as_str);
        let folder = home()?.join(format!("killed{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&folder)?;
        let path = folder.join("job-queue.json");
        if let Some(before) = args.get(1).and_then(Value::as_str) {
            sys::replace_file(&path, 0o600, before.as_bytes())?;
        }
        let inject = match step {
            Some("write") => Some("write:signal=KILL:when=1"),
            Some("fsync") => Some("fsync:signal=KILL:when=1"),
            Some("rename") => Some("rename,renameat,renameat2:signal=KILL:when=1"),
            Some("folder") => Some("fsync:signal=KILL:when=2"),
            _ => None,
        };
        let mut argv = Vec::new();
        if let Some(inject) = inject {
            let trace = ["/usr/bin/strace", "-f", "-qq", "-o", "/dev/null", "-e", "trace=write,fsync,rename,renameat,renameat2", "-e"];
            argv.extend(trace.map(str::to_owned));
            argv.push(format!("inject={inject}"));
        }
        argv.extend([std::env::current_exe()?.display().to_string(), "queue".to_owned()]);
        let line = json!({"calls": [{"call": "queue.save", "args": [path, args.get(2)]}]});
        let done = collect(&run(argv, &line)).await.map_err(kit)?;
        let mut names: Vec<String> = std::fs::read_dir(&folder)?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()?;
        names.sort();
        let mut left = Map::new();
        for name in names {
            let text = String::from_utf8_lossy(&std::fs::read(folder.join(&name))?).into_owned();
            let name = if name.starts_with("job-queue.json.") { "tmp".to_owned() } else { name };
            left.insert(name, text.into());
        }
        let relative = path.strip_prefix(home()?).map_err(kit)?.display().to_string();
        let old_reads = other_side("load", &json!([relative])).await?;
        let new_reads = self.load_text(&path)?;
        std::fs::remove_dir_all(&folder)?;
        Ok(json!({"killed": !done.exit.ok(), "left": left, "old_reads": old_reads, "new_reads": new_reads}))
    }

    fn link(&self, args: &[Value]) -> Result<Option<String>, Failed> {
        let text = |at: usize| args.get(at).and_then(Value::as_str).unwrap_or("");
        let key = queue::token(&queue::token_file()?)?;
        Ok(queue::playback_url(text(0), text(1), &key)?)
    }

    fn plays(&self, target: &str) -> Result<Value, Failed> {
        let token = queue::token_file()?;
        let now = sys::now_secs();
        let id = velody_logic::podcast_media::authorized(target, now, || std::fs::read(token).ok()).map_err(failed)?;
        let folder = queue::podcasts()?;
        Ok(json!(id.and_then(|id| queue::episode_file(&folder, &id))))
    }

    async fn doing(&mut self, name: &str, args: &[Value]) -> Result<Value, Failed> {
        let text = |at: usize| args.get(at).and_then(Value::as_str).unwrap_or("");
        match name {
            "ping" => {
                let mut headers = velody_out::net::Headers::default();
                headers.append("User-Agent", "velody/1.0");
                let request = velody_out::net::HttpReq {
                    url: "http://ping.example/".into(),
                    headers,
                    decode: velody_out::net::Decode::Raw,
                    ..velody_out::net::HttpReq::default()
                };
                Ok(json!(velody_out::net::http(request).await.map_err(kit)?.status))
            }
            "port" => Ok(json!(queue::port()?)),
            "sign" => {
                let stamp = args.get(4).and_then(Value::as_u64).ok_or_else(|| kit("no stamp"))?;
                let signed =
                    job_queue::sign(&job_queue::queue_key(text(0).as_bytes()), text(1), text(2), text(3).as_bytes(), stamp, text(5));
                let headers = json!({"X-Velody-Time": signed.time, "X-Velody-Nonce": signed.nonce, "Authorization": signed.authorization});
                Ok(json!([headers, signed.proof]))
            }
            "up" => self.up(text(0), args.get(1)).await,
            "seen" => {
                sleep(Duration::from_millis(300)).await;
                serde_json::from_slice(&std::fs::read(self.room.join("seen.json"))?).map_err(kit)
            }
            "pause" => {
                sleep(Duration::from_secs_f64(args.first().and_then(Value::as_f64).unwrap_or(0.0))).await;
                Ok(Value::Null)
            }
            "health" => {
                let reply = queue::health(self.port, &queue::token_file()?, Duration::from_secs(2)).await?;
                Ok(json!({"status": reply.status, "row": self.normal(&reply.body)}))
            }
            "call" => {
                let (target, body) = (self.real_id(text(1)), self.real_id(text(2)));
                let reply = queue::call(self.port, &queue::token_file()?, text(0), &target, body.as_bytes()).await?;
                Ok(json!({"status": reply.status, "row": self.normal(&reply.body)}))
            }
            "post" => {
                let token = queue::token_file()?;
                let sent = match Line::connect(self.port, &token).await {
                    Ok(mut line) => self.request(&mut line, "POST", text(0), text(1), text(2)).await,
                    Err(why) => Err(Lost { sent: false, why }),
                };
                Ok(sent.unwrap_or_else(|lost| json!({"lost": true, "sent": lost.sent})))
            }
            "news" => self.news(args.first().and_then(Value::as_u64).unwrap_or(0)).await,
            "load" => self.load_text(&home()?.join(text(0))),
            "keep" => {
                let changes = changes(args.get(1).ok_or_else(|| kit("no changes"))?)?;
                let changes: Changes = self.real_changes(changes)?;
                let path = self.keep(text(0), &texts(args.get(2)), async |desk| Ok(desk.keep(changes).await?)).await?;
                Ok(json!({"text": self.text(&std::fs::read_to_string(path)?)}))
            }
            "map" => {
                let (table, key) = (table(text(1))?, self.real_id(text(2)));
                let row = args.get(3).filter(|row| !row.is_null()).cloned();
                let path = self.keep(text(0), &texts(args.get(4)), async |desk| Ok(desk.map(table, &key, row).await?)).await?;
                let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path)?.permissions()) & 0o777;
                Ok(json!({"text": self.text(&std::fs::read_to_string(path)?), "mode": mode}))
            }
            "other" => other_side(text(0), args.get(1).ok_or_else(|| kit("no arguments"))?).await,
            "save" => {
                let path = home()?.join(text(0));
                let mut data = queue::load(&path).map_err(failed)?;
                data.change(changes(args.get(1).ok_or_else(|| kit("no changes"))?)?);
                queue::save(&path, &data).map_err(failed)?;
                Ok(Value::Null)
            }
            "views" => self.views(args),
            "killed_save" => self.killed_save(args).await,
            "link" => {
                let url = match self.link(args) {
                    Ok(Some(url)) => url,
                    Ok(None) => return Ok(json!({"refused": "id"})),
                    // an empty key is refused in words of our own; a missing file is the disk's error
                    Err(Failed::Kit(why)) if why.contains("empty") => return Ok(json!({"refused": "key"})),
                    Err(Failed::Kit(_)) => return Err(Failed::Line("")),
                    Err(other) => return Err(other),
                };
                let file = self.plays(&url)?;
                let file = file.as_str().unwrap_or("None").to_owned();
                let other = if args.get(2).and_then(Value::as_bool).unwrap_or(true) {
                    other_side("plays", &json!([url])).await?
                } else {
                    Value::Null
                };
                Ok(json!({"url": shape(&url), "file": file, "other_plays": other}))
            }
            "plays" => self.plays(text(0)),
            _ => Err(Failed::Kit(format!("not asked: {name}"))),
        }
    }

    fn real_changes(&self, changes: Changes) -> Result<Changes, Failed> {
        let text = serde_json::to_string(&changes.tables.iter().map(|(t, rows)| (t.name(), rows)).collect::<Vec<_>>()).map_err(kit)?;
        let tables: Vec<(String, Map<String, Value>)> = serde_json::from_str(&self.real_id(&text)).map_err(kit)?;
        let tables = tables.into_iter().map(|(name, rows)| Ok((table(&name)?, rows))).collect::<Result<_, Failed>>()?;
        Ok(Changes { tables, ..changes })
    }

    pub(crate) async fn call(&mut self, name: &str, args: &[Value]) -> Value {
        let name = name.strip_prefix("queue.").unwrap_or(name);
        match self.doing(name, args).await {
            Ok(got) => json!({"got": got}),
            Err(Failed::Line(words)) => json!({"raises": "failed", "text": words}),
            Err(Failed::Kit(why)) => json!({"not_asked": why}),
        }
    }
}

/// A link with what is made anew for each one left out.
fn shape(url: &str) -> String {
    let Some((address, query)) = url.split_once('?') else { return url.to_owned() };
    let fields: Vec<String> = query
        .split('&')
        .map(|field| match field.split_once('=') {
            Some(("until", until)) => {
                let left = until.parse::<i64>().unwrap_or(0).saturating_sub(i64::try_from(sys::now_secs()).unwrap_or(0));
                format!("until=+{}min", left.saturating_add(30).checked_div(60).unwrap_or(0))
            }
            Some((name, _)) => format!("{name}=?"),
            None => field.to_owned(),
        })
        .collect();
    format!("{address}?{}", fields.join("&"))
}
