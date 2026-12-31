//! Private handoffs only. Neither the scout nor the watcher has access to a real service in these tests.

use premium_night::{Clock, Failure, Kind, Prepare, Runner, answer, discover_with, night_with};
use premium_scout::Consult;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use velody_logic::sys;
use velody_out::run::{self, CollectSpec, CommandSpec, EnvSpec, GroupSpec, OutputData, StdinSpec};
use velody_work::{premium_night, premium_scout};

const END: f64 = 1_800_000_000.0;
const DAY: f64 = 86400.0;

struct Room(PathBuf);
impl Room {
    fn new() -> io::Result<Self> {
        Ok(Self(velody_out::temp::folder(&std::env::temp_dir(), "night-")?.canonicalize()?))
    }
    fn hand(&self, name: &str, sources: Value, discover: Value) -> io::Result<PathBuf> {
        let dir = self.0.join(name);
        fs::create_dir_all(&dir)?;
        let request = json!({"manifest": manifest(), "sources": sources, "discover": discover});
        write(&dir, "request.json", &request)?;
        Ok(dir)
    }
}
impl Drop for Room {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            sys::report(format_args!("test folder: {e}"));
        }
    }
}

fn write(dir: &Path, name: &str, value: &Value) -> io::Result<()> {
    sys::replace_file(&dir.join(name), 0o600, &serde_json::to_vec(value)?)
}
fn read(dir: &Path, name: &str) -> io::Result<Value> {
    Ok(serde_json::from_slice(&fs::read(dir.join(name))?)?)
}
fn manifest() -> Value {
    json!({"version":1, "recording":{"id":"made-up", "title":"Placeholder", "artist":"Testtroupe", "duration_ms":null, "frames":null},
        "edition":"private-note Music Bank 2025-05-01", "roster":{"version":1, "members":[], "sources":[]},
        "sources":[{"id":"one", "type":"wide", "status":"analysed", "where":"private-path-a", "origin":"private-origin-a"},
                   {"id":"two", "type":"broadcast", "status":"analysed", "where":"private-path-b", "origin":"private-origin-b"}],
        "roles":[], "instrumental":[], "coverage":{"voice":[], "dance":[], "centre":[], "camera":[]},
        "facts":[{"text":"private-fact\n data only", "sources":[]}]})
}

struct Time(Cell<f64>);
impl Default for Time {
    fn default() -> Self {
        Self(Cell::new(END - 3600.0))
    }
}
impl Clock for Time {
    fn now(&self) -> f64 {
        self.0.get()
    }
    async fn wait(&self, duration: Duration) {
        self.0.set(self.now() + duration.as_secs_f64());
    }
}

#[derive(Default)]
struct Jobs {
    calls: Vec<(Kind, Value, Duration)>,
    replies: VecDeque<Reply>,
}
enum Reply {
    Measure,
    Claim,
    Link(PathBuf),
    Worker(Value),
    Raw(Vec<u8>),
    Machine,
    Hang(Rc<Cell<bool>>),
}
struct Cancelled(Rc<Cell<bool>>);
impl Drop for Cancelled {
    fn drop(&mut self) {
        self.0.set(true);
    }
}
impl Jobs {
    fn with(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self { calls: Vec::new(), replies: replies.into_iter().collect() }
    }
    async fn night(&mut self, room: &Room, end: f64) -> io::Result<Value> {
        night_with(&room.0, || true, end, &Time::default(), self).await
    }
}
impl Runner for Jobs {
    async fn run(&mut self, kind: Kind, input: Vec<u8>, limit: Duration) -> Result<Vec<u8>, Failure> {
        let given: Value = serde_json::from_slice(&input).map_err(io::Error::from)?;
        self.calls.push((kind, given.clone(), limit));
        let reply = self.replies.pop_front().ok_or_else(|| Failure::Recording(format!("unexpected {kind:?}")))?;
        let result = match reply {
            Reply::Machine => return Err(Failure::Machine("the card is busy".into())),
            Reply::Raw(bytes) => return Ok(bytes),
            Reply::Worker(result) => json!({"result":result}),
            Reply::Hang(cancelled) => {
                if let Some(file) = given.pointer("/group/out").and_then(Value::as_str).map(Path::new) {
                    sys::replace_file(&file.with_extension("npz.part"), 0o600, b"unfinished")?;
                }
                let _signal = Cancelled(cancelled);
                return std::future::pending().await;
            }
            Reply::Measure | Reply::Claim | Reply::Link(_) => {
                let file = given.pointer("/group/out").and_then(Value::as_str).ok_or_else(|| io::Error::other("missing group output"))?;
                if let Reply::Link(target) = reply {
                    symlink(target, file)?;
                } else if matches!(reply, Reply::Measure) {
                    sys::replace_file(Path::new(file), 0o600, b"synthetic measurement")?;
                }
                let row = json!({"group":{"file": file, "frames": 9, "rows": 18, "took": 1}});
                return Ok(format!("{{\"loaded\":1}}\n{row}\n").into_bytes());
            }
        };
        Ok(serde_json::to_vec(&result).map_err(io::Error::from)?)
    }
}
fn prepared(state: &str) -> Reply {
    Reply::Worker(json!({"state":state,"blockers":[],"conflicts":[]}))
}
fn advice() -> Reply {
    Reply::Worker(json!({"advisory":true,"model":"dmvm-flash","findings":[{"id":"F1"}]}))
}

#[tokio::test]
async fn oldest_first_one_per_morning_and_only_changed_inputs() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one", "video":"input.MP4"}]), json!(true))?;
    sys::replace_file(&a.join("input.MP4"), 0o600, b"synthetic marker")?;
    let b = room.hand("b", json!([]), json!(false))?;
    write(&b, "state.json", &json!({"last":"2000-01-01"}))?;
    room.hand(".ignored", json!([]), json!(true))?;
    let mut jobs = Jobs::with([Reply::Measure, prepared("approved"), prepared("candidate"), prepared("candidate")]);
    let first = jobs.night(&room, END).await?;
    assert_eq!(
        first,
        json!({"recording":"a", "did":["measure one","prepare"], "failed":[], "missing":[], "state":"candidate", "refused":{}, "stopped":""})
    );
    assert_eq!(jobs.calls[0].2, Duration::from_secs(2700));
    assert_eq!(jobs.calls[1].2, Duration::from_secs(1800));
    let state = read(&a, "state.json")?;
    assert_eq!(
        state["steps"]["measure one"]["result"],
        json!({"frames":9,"rows":18,"shots":null,"tracks":null,"camera":null,"crowded":null})
    );
    assert_eq!(state["steps"]["prepare"]["result"]["state"], "candidate");
    assert_eq!(jobs.night(&room, END).await?["recording"], "");
    let mut request = read(&a, "request.json")?;
    request["sources"][0]["tracks"] = json!({"1":"unplaced"});
    write(&a, "request.json", &request)?;
    assert_eq!(jobs.night(&room, END + DAY).await?["recording"], "b");
    assert_eq!(jobs.night(&room, END + 2.0 * DAY).await?["did"], json!(["prepare"]));
    assert_eq!(jobs.night(&room, END + 3.0 * DAY).await?["recording"], "");
    assert_eq!(jobs.calls.len(), 4);
    assert_eq!(jobs.calls[3].1["archives"], jobs.calls[1].1["archives"]);
    assert_eq!(jobs.calls[3].1["request"], request);
    assert!(!a.join("discovered.json").exists());
    Ok(())
}

#[tokio::test]
async fn distinct_ids_and_missing_output_force_exactly_one_new_measurement() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one", "video":"a.mov"},{"id":"one ", "video":"b.mkv"}]), json!(false))?;
    let mut request = read(&a, "request.json")?;
    request["manifest"]["sources"][1]["id"] = json!("one ");
    write(&a, "request.json", &request)?;
    for file in ["a.mov", "b.mkv"] {
        sys::replace_file(&a.join(file), 0o600, b"synthetic marker")?;
    }
    let mut jobs = Jobs::with([Reply::Measure, Reply::Measure, prepared("candidate"), Reply::Measure, prepared("candidate")]);
    assert_eq!(jobs.night(&room, END).await?["did"], json!(["measure one", "measure one ", "prepare"]));
    let archives = &jobs.calls[2].1["archives"];
    assert_ne!(archives["one"], archives["one "]);
    fs::remove_file(archives["one "].as_str().ok_or_else(|| io::Error::other("no archive"))?)?;
    let report = jobs.night(&room, END + DAY).await?;
    assert_eq!(report["did"][0], "measure one ");
    assert!(jobs.calls[3].1["group"]["video"].as_str().is_some_and(|s| s.ends_with("/b.mkv")));
    Ok(())
}

#[tokio::test]
async fn machine_failure_leaves_partial_evidence_and_does_not_spend_retries() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","video":"a.webm"},{"id":"two","archive":"b.npz","video":"b.mp4"}]), json!(false))?;
    for file in ["a.webm", "b.npz", "b.mp4"] {
        sys::replace_file(&a.join(file), 0o600, b"synthetic marker")?;
    }
    let mut jobs = Jobs::with([
        Reply::Machine,
        prepared("candidate"),
        advice(),
        Reply::Machine,
        Reply::Machine,
        Reply::Machine,
        Reply::Measure,
        prepared("candidate"),
    ]);
    for day in 0..4 {
        let report = jobs.night(&room, END + f64::from(day) * DAY).await?;
        assert_eq!(report["state"], "incomplete");
        assert_eq!(report["missing"], json!(["one: the card is busy"]));
        assert_eq!(report["failed"], json!(["measure one"]));
        assert_eq!(read(&a, "state.json")?["steps"]["measure one"]["tries"], 0);
    }
    assert_eq!(jobs.calls[1].1["archives"], json!({"two":a.join("b.npz")}));
    assert_eq!(jobs.calls[2].1["summary"], json!({"conflicts":[], "blockers":[{"scope":"source","id":"one","why":"the card is busy"}]}));
    assert_eq!(jobs.night(&room, END + 4.0 * DAY).await?["state"], "candidate");
    assert_eq!(jobs.calls.len(), 8);
    Ok(())
}

#[tokio::test]
async fn malformed_claims_and_stale_files_do_not_count_as_evidence() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one", "video":"a.m4v"}]), Value::Null)?;
    sys::replace_file(&a.join("a.m4v"), 0o600, b"synthetic marker")?;
    let outside = room.0.join("outside.npz");
    sys::replace_file(&outside, 0o600, b"untouched")?;
    let mut jobs = Jobs::with([
        Reply::Measure,
        prepared("candidate"),
        Reply::Claim,
        prepared("candidate"),
        advice(),
        Reply::Link(outside.clone()),
        Reply::Raw(br#"{"group":{"file":null,"error":"bad pictures"}}"#.to_vec()),
        advice(),
        Reply::Measure,
        prepared("candidate"),
    ]);
    jobs.night(&room, END).await?;
    sys::replace_file(&a.join("a.m4v"), 0o600, b"different marker with another size")?;
    for day in 1..=3 {
        let report = jobs.night(&room, END + f64::from(day) * DAY).await?;
        assert_eq!(report["state"], "incomplete");
        assert_eq!(report["failed"], json!(["measure one"]));
        assert_eq!(report["missing"][0], if day == 3 { "one: bad pictures" } else { "one: the watcher has left no measurement" });
    }
    assert_eq!(jobs.calls[3].1["archives"], json!({}));
    assert_eq!(jobs.night(&room, END + 4.0 * DAY).await?["recording"], "");
    sys::replace_file(&a.join("a.m4v"), 0o600, b"third marker")?;
    assert_eq!(jobs.night(&room, END + 5.0 * DAY).await?["state"], "candidate");
    assert_eq!(fs::read(outside)?, b"untouched");
    Ok(())
}

#[tokio::test]
async fn retained_advice_and_recovery_diagnostics_are_not_approval() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","archive":"missing.npz"},{"id":"two"}]), json!(false))?;
    let conflict = json!({"kind":"identity","source":"one","against":"two","members":["a"],"from":3,"till":6});
    let build = json!({"state":"refused", "blockers":[{"stage":"recovery","rule":"hidden","what":"member a", "from":3,"till":9},
        {"stage":"request","rule":"refused","what":"another reason"}], "conflicts":[conflict]});
    let silent = json!({"advisory":true, "findings":[{"id":"F1"}], "model":null});
    let mut jobs = Jobs::with([Reply::Worker(build), Reply::Worker(silent.clone()), advice()]);
    let report = jobs.night(&room, END).await?;
    assert_eq!(
        report["missing"],
        json!([
            "one: its measurement is not there",
            "two: neither a video nor a measurement",
            "hidden: member a",
            "refused: another reason"
        ])
    );
    assert_eq!(report["state"], "refused");
    assert_eq!(report["failed"], json!(["propose"]));
    assert_eq!(
        jobs.calls[1].1["summary"],
        json!({"conflicts":[conflict], "blockers":[
        {"scope":"source","id":"one","why":"its measurement is not there"},{"scope":"source","id":"two","why":"neither a video nor a measurement"},
        {"scope":"member","id":"a","why":"hidden","from":3,"till":9}]})
    );
    assert_eq!(read(&a, "suggested.json")?["propose"], silent);
    assert_eq!(read(&a, "state.json")?["steps"]["propose"]["why"], "the model did not answer");
    assert_eq!(jobs.night(&room, END + DAY).await?["did"], json!(["propose"]));
    Ok(())
}

#[tokio::test]
async fn preparation_counts_three_distinct_failures_and_caps_diagnostics() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([]), Value::Null)?;
    let mut jobs = Jobs::with([
        Reply::Raw(br#"{"error":"database is locked"}"#.to_vec()),
        advice(),
        Reply::Raw(vec![b' '; (1 << 20) + 1]),
        Reply::Raw(b"bad json".to_vec()),
    ]);
    for (day, why) in ["database is locked", "its answer is too long", "it ended without an answer"].into_iter().enumerate() {
        let report = jobs.night(&room, END + day as f64 * DAY).await?;
        assert_eq!(report["failed"], json!(["prepare"]));
        assert_eq!(report["missing"], json!([format!("not_prepared: {why}")]));
    }
    assert_eq!(read(&a, "state.json")?["steps"]["prepare"]["tries"], 3);
    assert_eq!(jobs.night(&room, END + 3.0 * DAY).await?["recording"], "");
    assert_eq!(jobs.calls.len(), 4);
    Ok(())
}

#[tokio::test]
async fn interrupted_worker_is_dropped_and_same_morning_resumes_only_the_begun_recording() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","video":"a.mp4"}]), json!(false))?;
    room.hand("b", json!([]), json!(false))?;
    sys::replace_file(&a.join("a.mp4"), 0o600, b"synthetic marker")?;
    let cancelled = Rc::new(Cell::new(false));
    let mut jobs = Jobs::with([Reply::Hang(cancelled.clone()), Reply::Measure, prepared("candidate")]);
    let time = Time(Cell::new(END - 0.25));
    let report = night_with(&room.0, || true, END, &time, &mut jobs).await?;
    assert_eq!(report["stopped"], "he needs the machine, or it is morning");
    assert_eq!(report["failed"], json!([]));
    assert!(cancelled.get());
    assert_eq!(jobs.calls[0].2, Duration::from_millis(250));
    assert_eq!(read(&room.0, "night.json")?["over"], false);
    assert_eq!(read(&a, "state.json")?["steps"], json!({}));
    assert!(fs::read_dir(a.join("measured"))?.next().is_none());
    assert_eq!(jobs.night(&room, END).await?["recording"], "a");
    assert_eq!(read(&a, "state.json")?["steps"]["measure one"]["tries"], 0);
    assert_eq!(read(&room.0, "night.json")?["over"], true);
    Ok(())
}

#[tokio::test]
async fn busy_machine_restarts_but_step_timeout_is_a_failure() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([]), Value::Null)?;
    let busy = Rc::new(Cell::new(false));
    let late = Rc::new(Cell::new(false));
    let mut jobs = Jobs::with([Reply::Hang(busy.clone()), Reply::Hang(late.clone()), advice()]);
    let time = Time::default();
    let start = time.now();
    let report = night_with(&room.0, || time.now() < start + 1.0 || time.now() >= start + 6.0, END, &time, &mut jobs).await?;
    assert!(busy.get() && late.get());
    assert_eq!(report["failed"], json!(["prepare"]));
    assert_eq!(report["missing"], json!(["not_prepared: it took too long"]));
    assert_eq!(read(&a, "state.json")?["steps"]["prepare"]["tries"], 1);
    assert_eq!(time.now(), start + 1806.0);
    Ok(())
}

#[tokio::test]
async fn discovery_is_separate_opt_in_one_at_a_time_and_interruptible() -> io::Result<()> {
    let room = Room::new()?;
    room.hand("a", json!([]), json!("yes"))?;
    let b = room.hand("b", json!([]), json!(true))?;
    let c = room.hand("c", json!([]), json!(true))?;
    let before = fs::read(b.join("request.json"))?;
    let stopped = Rc::new(Cell::new(false));
    let mut jobs = Jobs::with([Reply::Hang(stopped.clone()), Reply::Worker(json!([])), Reply::Worker(json!([{"status":"discovered"}]))]);
    discover_with(&room.0, || false, END, &Time::default(), &mut jobs).await?;
    discover_with(&room.0, || true, END, &Time(Cell::new(END)), &mut jobs).await?;
    assert!(jobs.calls.is_empty());
    discover_with(&room.0, || true, END, &Time(Cell::new(END - 0.25)), &mut jobs).await?;
    assert!(stopped.get() && !b.join("state.json").exists());
    discover_with(&room.0, || true, END, &Time::default(), &mut jobs).await?;
    assert_eq!(read(&b, "discovered.json")?["discover"], json!([]));
    assert!(!c.join("discovered.json").exists());
    assert_eq!(jobs.calls[1].2, Duration::from_secs(60));
    discover_with(&room.0, || true, END, &Time::default(), &mut jobs).await?;
    discover_with(&room.0, || true, END, &Time::default(), &mut jobs).await?;
    assert_eq!(jobs.calls.len(), 3);
    assert_eq!(read(&c, "discovered.json")?["discover"][0]["status"], "discovered");
    assert_eq!(fs::read(b.join("request.json"))?, before);
    assert!(!room.0.join("night.json").exists());
    Ok(())
}

#[tokio::test]
async fn lock_and_private_whole_writes_do_not_follow_links() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([]), json!(true))?;
    let target = room.0.join("untouched");
    sys::replace_file(&target, 0o600, b"private")?;
    for part in [room.0.join("night.json.part"), a.join("state.json.part"), a.join("suggested.json.part")] {
        symlink(&target, part)?;
    }
    let lock = fs::File::create(room.0.join(".lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let mut jobs = Jobs::with([prepared("incomplete"), advice()]);
    assert_eq!(jobs.night(&room, END).await?["stopped"], "somebody else is at it");
    discover_with(&room.0, || true, END, &Time::default(), &mut jobs).await?;
    assert!(jobs.calls.is_empty());
    drop(lock);
    assert_eq!(jobs.night(&room, END).await?["did"], json!(["prepare", "propose"]));
    assert_eq!(fs::read(&target)?, b"private");
    for path in [room.0.join("night.json"), a.join("state.json"), a.join("suggested.json")] {
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        assert!(!path.with_extension("json.part").is_symlink());
    }
    let link = room.0.join("root-link");
    symlink(&room.0, &link)?;
    assert_eq!(night_with(&link, || true, END, &Time::default(), &mut jobs).await?["stopped"], "the folder of the recordings is a link");
    Ok(())
}

#[tokio::test]
async fn rejects_escapes_playlists_duplicate_sources_and_output_links() -> io::Result<()> {
    let room = Room::new()?;
    let outside = room.0.join("private.mp4");
    sys::replace_file(&outside, 0o600, b"private")?;
    for (name, video) in [
        ("above", "../private.mp4"),
        ("absolute", "/missing.mp4"),
        ("playlist", "list.m3u8"),
        ("hidden", "other.mp4"),
        ("escape", "link.mp4"),
    ] {
        let dir = room.hand(name, json!([{"id":"one","video":video}]), json!(false))?;
        if name == "hidden" {
            sys::replace_file(&dir.join("list.m3u8"), 0o600, b"marker")?;
            symlink("list.m3u8", dir.join(video))?;
        }
        if name == "escape" {
            symlink(&outside, dir.join(video))?;
        }
    }
    for name in ["request.json", "state.json", "measured", "prepared"] {
        let dir = room.hand(name, json!([]), json!(false))?;
        if name == "request.json" {
            fs::remove_file(dir.join(name))?;
        }
        symlink(&outside, dir.join(name))?;
    }
    room.hand("twice", json!([{"id":"one"},{"id":"one"}]), Value::Null)?;
    let mut jobs = Jobs::default();
    let report = jobs.night(&room, END).await?;
    assert_eq!(report["refused"].as_object().map(|m| m.len()), Some(10));
    assert_eq!(report["refused"]["twice"], "a source is there twice, or the manifest has no such pictures");
    assert_eq!(report["refused"]["measured"], "measured is a link");
    assert!(jobs.calls.is_empty());
    assert_eq!(fs::read(outside)?, b"private");
    Ok(())
}

#[derive(Default)]
struct Fake {
    model: Option<Vec<u8>>,
    page: Option<Vec<u8>>,
    prompts: RefCell<Vec<Value>>,
    queries: RefCell<Vec<Value>>,
    prepared: RefCell<Vec<Value>>,
}
impl Consult for Fake {
    async fn model(&self, body: Value) -> Option<Vec<u8>> {
        self.prompts.borrow_mut().push(body);
        self.model.clone()
    }
    async fn search(&self, body: Value) -> Option<Vec<u8>> {
        self.queries.borrow_mut().push(body);
        self.page.clone()
    }
}
impl Prepare for Fake {
    async fn prepare(&self, folder: &Path, request: &Value, archives: &[(String, String)]) -> io::Result<Value> {
        self.prepared.borrow_mut().push(json!([folder, request, archives]));
        let mut blockers: Vec<_> = (0..103).map(|n| json!({"stage":"recovery","rule":"hidden","what":format!("member {n}")})).collect();
        blockers.insert(1, json!({"stage":"review","rule":"not_reviewed","what":"pending"}));
        Ok(json!({"state":"approved","package":"not a decision","blockers":blockers,"conflicts":vec![json!({});105]}))
    }
}

#[tokio::test]
async fn worker_keeps_one_hundred_per_stage_and_never_keeps_approval() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","archive":"a.npz"}]), json!(false))?;
    let file = a.join("a.npz");
    sys::replace_file(&file, 0o600, b"marker")?;
    let request = read(&a, "request.json")?;
    let fake = Fake::default();
    let mut given = json!({"folder":a,"request":request,"archives":{"one":file}});
    let reply = answer("prepare", &serde_json::to_vec(&given)?, &fake, &fake).await;
    assert_eq!(reply["result"]["state"], "candidate");
    assert_eq!(reply["result"]["count"], 104);
    assert_eq!(reply["result"]["blockers"][99]["what"], "member 99");
    assert_eq!(reply["result"]["blockers"][100]["stage"], "review");
    assert_eq!(reply["result"]["conflicts"].as_array().map(Vec::len), Some(100));
    assert!(reply["result"].get("package").is_none());
    given["archives"]["one"] = json!(room.0.join("outside.npz"));
    let rejected = answer("prepare", &serde_json::to_vec(&given)?, &fake, &fake).await;
    assert_eq!(rejected["error"], "archive outside of the folder");
    assert_eq!(*fake.prepared.borrow(), vec![json!([a, request, [["one", file]]])]);
    Ok(())
}

#[tokio::test]
async fn model_can_only_cite_shown_findings_and_sources() -> io::Result<()> {
    let lines = "F1 | wide | S99 | invented\nF1 | WIDE | S2, S1, S2 | look again\nF1 | credits | none | twice\nF2 | approve | none | now\nF2 | wide | none | see www.invalid\nF3 | credits | none | check notes\nF61 | wide | S1 | not shown";
    let model = serde_json::to_vec(&json!({"choices":[{"message":{"content":lines}}]}))?;
    let fake = Fake { model: Some(model), ..Fake::default() };
    let summary = json!({"blockers":vec![json!({"scope":"source","id":"one","why":"missing"});70]});
    let got = premium_scout::propose(&fake, &manifest(), &summary).await?;
    assert_eq!(
        got["suggestions"],
        json!([
        {"finding":"F1","look":"wide","member":null,"from":null,"till":null,"sources":["two","one"],"why":"look again","certainty":"uncertain"},
        {"finding":"F3","look":"credits","member":null,"from":null,"till":null,"sources":[],"why":"check notes","certainty":"uncertain"}])
    );
    assert_eq!(got["asked"], 60);
    assert_eq!(got["advisory"], true);
    let body = fake.prompts.borrow().first().cloned().ok_or_else(|| io::Error::other("no prompt"))?;
    let sent = body["messages"][1]["content"].as_str().ok_or_else(|| io::Error::other("no prompt body"))?;
    assert!(!sent.contains("private-path") && !sent.contains("private-origin") && !sent.contains("private-note"));
    let content: Value = serde_json::from_str(sent)?;
    assert_eq!(content["findings"][3]["sources"], json!(["S1"]));
    assert_eq!(content["notes"], json!(["private-fact data only"]));
    assert_eq!(content["findings"].as_array().map(Vec::len), Some(60));
    assert!(fake.queries.borrow().is_empty());
    Ok(())
}

#[tokio::test]
async fn scout_retains_deterministic_findings_on_bad_or_oversized_model_replies() -> io::Result<()> {
    let summary = json!({"gaps":[{"member":"a","from":3,"till":9,"filled":false,"why":"hidden"}],
        "blockers":[{"scope":"member","id":"a","from":3,"till":9,"why":"hidden"}]});
    for model in [None, Some(b"[]".to_vec()), Some(br#"{"choices":[{"message":{"content":null}}]}"#.to_vec()), Some(vec![b' '; 256_001])] {
        let fake = Fake { model, ..Fake::default() };
        let got = premium_scout::propose(&fake, &manifest(), &summary).await?;
        assert_eq!(got["topics"]["dance"], json!(["F4"]));
        assert_eq!(got["findings"][3]["what"], "hidden");
        assert_eq!(got["model"], Value::Null);
        assert_eq!(got["asked"], 0);
        assert_eq!(got["suggestions"], json!([]));
    }
    Ok(())
}

#[tokio::test]
async fn search_is_only_redacted_metadata_and_no_answer_differs_from_empty() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([]), json!("true"))?;
    let page = json!({"contents":[{"videoRenderer":{}},{"videoRenderer":{"videoId":"fake_______", "title":{"runs":[{"text":"Testtroupe Placeholder Music Bank 250501"}]},
        "ownerText":{"runs":[{"text":"KBS"}]}, "ownerBadges":[{"metadataBadgeRenderer":{"style":"VERIFIED"}}],"lengthText":{"simpleText":"1:10"}}}]});
    let mut fake = Fake { page: Some(serde_json::to_vec(&page)?), ..Fake::default() };
    let raw = serde_json::to_vec(&json!({"folder":a,"manifest":manifest()}))?;
    let denied = answer("discover", &raw, &fake, &fake).await;
    assert!(denied.get("error").is_some() && fake.queries.borrow().is_empty());
    room.hand("a", json!([]), json!(true))?;
    let got = answer("discover", &raw, &fake, &fake).await;
    assert_eq!(got["result"][0]["status"], "discovered");
    assert_eq!(got["result"][0]["matches"], json!(["date", "stage"]));
    assert_eq!(got["result"].as_array().map(Vec::len), Some(1));
    assert_eq!(fake.queries.borrow().len(), 3);
    for query in fake.queries.borrow().iter() {
        let text = query.to_string();
        assert!(text.contains("Music Bank 250501") && !text.contains("private-") && !text.contains("made-up"));
    }
    fake.page = Some(b"{}".to_vec());
    assert_eq!(answer("discover", &raw, &fake, &fake).await, json!({"result":[]}));
    fake.page = None;
    assert_eq!(answer("discover", &raw, &fake, &fake).await, json!({"error":"the video search did not answer"}));
    assert!(fake.prompts.borrow().is_empty());
    Ok(())
}

#[tokio::test]
async fn executable_has_one_json_envelope_and_declines_a_non_house_judge() -> io::Result<()> {
    for (kind, raw) in [
        ("prepare", b"{".to_vec()),
        ("unknown", b"{}".to_vec()),
        ("propose", serde_json::to_vec(&json!({"manifest":manifest(),"summary":{}}))?),
    ] {
        let command = CommandSpec {
            argv: vec![env!("CARGO_BIN_EXE_velody-work").into(), "premium-night".into(), kind.into()],
            env: EnvSpec::ClearWith([("VELODY_JUDGE".into(), "disabled".into())].into()),
            ..CommandSpec::default()
        };
        let spec = GroupSpec {
            collect: CollectSpec {
                command,
                stdin: StdinSpec::Bytes(raw),
                max_bytes: Some(65536),
                timeout: Some(Duration::from_secs(5)),
                ..CollectSpec::default()
            },
            ..GroupSpec::default()
        };
        let done = run::run_group(&spec).await.map_err(|e| io::Error::other(e.name()))?;
        let Some(OutputData::Bytes(bytes)) = done.stdout else { return Err(io::Error::other("missing answer")) };
        assert!(done.exit.ok() && !done.truncated);
        let reply: Value = serde_json::from_slice(&bytes)?;
        if kind == "propose" {
            assert_eq!(reply["result"]["advisory"], true);
            assert_eq!(reply["result"]["model"], Value::Null);
            assert_eq!(reply["result"]["topics"]["members"], json!(["F1"]));
        } else {
            assert!(reply["error"].is_string() && reply.get("result").is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn cancelling_a_running_worker_closes_its_descendants_too() -> io::Result<()> {
    // Both processes hold the writer. EOF, not elapsed time or an unrelated PID, proves that both have stopped.
    use tokio::io::AsyncReadExt;
    use tokio::net::unix::pipe::{OpenOptions, Receiver};
    use tokio::sync::Mutex;

    struct Morning {
        ready: Mutex<Receiver>,
        over: Cell<bool>,
    }
    impl Clock for Morning {
        fn now(&self) -> f64 {
            if self.over.get() { END } else { END - 60.0 }
        }
        async fn wait(&self, _duration: Duration) {
            let byte = self.ready.lock().await.read_u8().await;
            assert!(matches!(byte, Ok(b'!')), "the fake worker must start before cancellation");
            self.over.set(true);
        }
    }
    let room = Room::new()?;
    let a = room.hand("a", json!([]), json!(true))?;
    let program = room.0.join("helper");
    sys::replace_file(&program, 0o700, b"#!/bin/sh\nexec 3>\"$0.events\"\nsleep 10 &\nprintf '!' >&3\nwait\n")?;
    let pipe = room.0.join("helper.events");
    rustix::fs::mkfifoat(rustix::fs::CWD, &pipe, rustix::fs::Mode::from_raw_mode(0o600))?;
    let ready = OpenOptions::new().open_receiver(&pipe)?;
    let first_writer = fs::OpenOptions::new().write(true).open(&pipe)?;
    let mut clock = Morning { ready: Mutex::new(ready), over: Cell::new(false) };
    let watcher = premium_night::Watcher { home: room.0.clone(), scripts: room.0.clone(), native: None, card: "absent".into() };
    let mut runner = premium_night::Children { program, watcher };
    let pass = discover_with(&room.0, || true, END, &clock, &mut runner);
    tokio::time::timeout(Duration::from_secs(3), pass).await??;
    assert!(clock.over.get());
    drop(first_writer);
    let mut byte = [0];
    assert_eq!(tokio::time::timeout(Duration::from_secs(3), clock.ready.get_mut().read(&mut byte)).await??, 0);
    assert!(!a.join("state.json").exists() && !a.join("discovered.json").exists());
    Ok(())
}

#[tokio::test]
async fn build_cli_accepts_incomplete_and_refused_but_not_a_failed_claim_of_success() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","archive":"one.npz"}]), Value::Null)?;
    sys::replace_file(&a.join("one.npz"), 0o600, b"synthetic marker")?;
    let before = read(&a, "request.json")?;
    let request = serde_json::to_vec(&json!({"folder":a, "request":before, "archives":{"one":a.join("one.npz")}}))?;
    let fake = Fake::default();
    let build = premium_night::BuildProgram(room.0.join("fake-build"));
    for (state, exit) in [("incomplete", 1), ("refused", 2), ("candidate", 1)] {
        let script = format!(
            r#"#!/bin/sh
test "$1" = premium-build && test "$2" = prepare && test -f "$3/one.npz" || exit 3
test "$4" = --request && test "$5" != request.json && grep -q '"archive": "one.npz"' "$3/$5" || exit 4
printf '%s' '{{"state":"{state}","blockers":[]}}'
exit {exit}
"#
        );
        sys::replace_file(&build.0, 0o700, script.as_bytes())?;
        let reply = answer("prepare", &request, &build, &fake).await;
        if state == "candidate" {
            assert_eq!(reply, json!({"error":"premium-build ended without a matching report"}));
        } else {
            assert_eq!(reply, json!({"result":{"state":state,"blockers":[],"count":0,"conflicts":[]}}));
        }
        assert_eq!(read(&a, "request.json")?, before);
        assert!(fs::read_dir(a.join("prepared"))?.next().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn recovery_windows_and_explicit_roles_survive_the_worker_envelope() -> io::Result<()> {
    let mut m = manifest();
    m["recording"]["frames"] = json!(90);
    m["recording"]["duration_ms"] = json!(3000);
    m["roster"]["members"] = json!([{"id":"a","stage_name":"Red","local_name":"", "aliases":[],"shoe":null,"accent":null,"seen":[]},
        {"id":"b","stage_name":"Blue","local_name":"", "aliases":[],"shoe":null,"accent":null,"seen":[]}]);
    m["roles"] = json!([
        {"role":"camera","members":["a"],"from":0,"till":30,"certainty":"confirmed","sources":[]},
        {"role":"centre","members":["a"],"from":0,"till":30,"certainty":"confirmed","sources":[]},
        {"role":"vocal","members":["b"],"from":0,"till":30,"certainty":"confirmed","sources":[],"basis":"heard"}]);
    let fake = Fake::default();
    let payload = json!({"manifest":m,"summary":{"blockers":[{"scope":"camera","id":"two","from":15,"till":30,"why":"missing"}]}});
    let reply = answer("propose", &serde_json::to_vec(&payload)?, &fake, &fake).await;
    assert_eq!(reply["result"]["roles"], json!({"a":{"camera":1.0,"centre":1.0},"b":{"vocal":1.0}}));
    assert_eq!(reply["result"]["apart"], json!([{"from":0,"till":30,"voice":{"vocal":["b"]},"centre":["a"],"camera":["a"]}]));
    let body = fake.prompts.borrow();
    let content: Value =
        serde_json::from_str(body[0]["messages"][1]["content"].as_str().ok_or_else(|| io::Error::other("missing prompt"))?)?;
    let last = content["findings"].as_array().and_then(|f| f.last()).ok_or_else(|| io::Error::other("missing finding"))?;
    assert_eq!((last["from"].as_f64(), last["till"].as_f64()), (Some(0.5), Some(1.0)));
    assert_eq!(content["voice_elsewhere"][0]["voice"], json!({"vocal":["b"]}));
    Ok(())
}

#[tokio::test]
async fn previous_python_measurement_is_reused_until_the_video_stamp_changes() -> io::Result<()> {
    let room = Room::new()?;
    let a = room.hand("a", json!([{"id":"one","video":"a.mov"}]), json!(false))?;
    let video = a.join("a.mov");
    sys::replace_file(&video, 0o600, b"synthetic marker")?;
    let when = std::time::UNIX_EPOCH.checked_add(Duration::from_secs(1_750_000_000)).ok_or_else(|| io::Error::other("date"))?;
    fs::File::open(&video)?.set_modified(when)?;
    // Python's sorted JSON SHA-256 for [1, "a.mov", ["a.mov", 16, 1750000000000000000]] and for "one".
    let archive = a.join("measured/49e9fcfb5617aad332d56d58.npz");
    sys::replace_file(&archive, 0o600, b"synthetic measurement")?;
    write(
        &a,
        "state.json",
        &json!({"last":"2024-01-01", "steps":{"measure one":{
        "key":"f2b801d4f0db716f720d5ab157a9911d35c761115382c18b23e5f1e3dc882989", "night":"2024-01-01", "tries":0, "result":{"frames":9}}}}),
    )?;
    let mut jobs = Jobs::with([prepared("candidate"), Reply::Measure, prepared("candidate")]);
    assert_eq!(jobs.night(&room, END).await?["did"], json!(["prepare"]));
    assert_eq!(jobs.calls[0].1["archives"], json!({"one": archive}));
    sys::replace_file(&video, 0o600, b"new synthetic marker")?;
    assert_eq!(jobs.night(&room, END + DAY).await?["did"][0], "measure one");
    Ok(())
}
