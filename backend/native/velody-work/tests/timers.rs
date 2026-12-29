//! No live clock, catalogue, helper processes, network, recordings or tile library.

use dances::{Attempt, Broom, Effects, Halt, Measured, Report, Sources, Videos};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};
use velody_logic::catalog::Wanted;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Check, Line, Lyrics};
use velody_logic::music::search::{Track, Video as Upload};
use velody_logic::point_dance::{self, Failure, Video};
use velody_logic::py::date::DateTime;
use velody_logic::sys;
use velody_out::temp;
use velody_work::{dances, tidy};

const NOW: u64 = 2_000_000_000;
const DAY: u64 = 86400;
const HOUR: u64 = 3600;

struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        Ok(Self(temp::folder(&std::env::temp_dir(), "timers-")?))
    }

    fn put(&self, name: &str, bytes: u64, made: u64, opened: u64) -> io::Result<PathBuf> {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let file = File::create_new(&path)?;
        file.set_len(bytes)?;
        let when = |age| UNIX_EPOCH.checked_add(Duration::from_secs(NOW.saturating_sub(age))).ok_or(io::ErrorKind::InvalidInput);
        file.set_times(FileTimes::new().set_accessed(when(opened)?).set_modified(when(made)?))?;
        Ok(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(why) = fs::remove_dir_all(&self.0) {
            sys::report(format_args!("test fixture cleanup failed: {why}"));
        }
    }
}

fn local(stamp: &str) -> io::Result<f64> {
    DateTime::fromisoformat(stamp).and_then(DateTime::timestamp).map_err(io::Error::other)
}

#[test]
fn two_hours_protect_the_whole_group_even_over_quota() -> io::Result<()> {
    let f = Folder::new()?;
    let old = DAY * 2;
    let model = f.put("face.glb", 10, old, old)?;
    let poster = f.put("face.preview.png", 1, old, 2 * HOUR)?;
    let mix = f.put("collection.one/main", 50, old, old)?;
    let part = f.put("collection.one/parts/one", 1, 2 * HOUR, old)?;
    let cold = f.put("cold", 1, old, 2 * HOUR + 1)?;
    assert_eq!(tidy::leaving(&f.0, 0, NOW as f64, false)?, std::slice::from_ref(&cold));
    let mut gone = tidy::leaving(&f.0, 0, NOW as f64 + 0.25, true)?;
    let mut expected = vec![cold, model, poster, mix, part];
    gone.sort();
    expected.sort();
    assert_eq!(gone, expected);
    assert!(gone.iter().all(|file| file.exists()), "a plan cannot delete anything");
    Ok(())
}

#[test]
fn room_charges_expired_groups_and_ties_keep_encounter_order() -> io::Result<()> {
    let f = Folder::new()?;
    let expired = f.put("old", 12, DAY + 1, 3 * HOUR)?;
    for name in ["z", "a", "ten", "e"] {
        f.put(name, 6, 6 * HOUR, 6 * HOUR)?;
    }
    let tied: Vec<_> = fs::read_dir(&f.0)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|file| file != &expired)
        .collect();
    let expected: Vec<_> = std::iter::once(expired).chain(tied.iter().skip(1).cloned()).collect();
    assert_eq!(tidy::leaving(&f.0, 18, NOW as f64, false)?, expected);
    assert_eq!(tidy::leaving(&f.0, 18, NOW as f64, true)?, tied.into_iter().skip(1).collect::<Vec<_>>());
    Ok(())
}

#[test]
fn a_tie_for_the_last_slot_keeps_the_first_directory_encountered() -> io::Result<()> {
    let f = Folder::new()?;
    for name in ["box.v2/song", "first/song", "last/song", "box.v1/song"] {
        f.put(name, 6, 6 * HOUR, 6 * HOUR)?;
    }
    let expected = fs::read_dir(&f.0)?.skip(1).map(|entry| entry.map(|e| e.path().join("song"))).collect::<io::Result<Vec<_>>>()?;
    assert_eq!(tidy::leaving(&f.0, 6, NOW as f64, false)?, expected);
    Ok(())
}

#[test]
fn day_is_strict_and_the_newest_made_sidecar_sets_group_age() -> io::Result<()> {
    let f = Folder::new()?;
    f.put("abc.model", 1, DAY + 20, DAY + 20)?;
    f.put("abc.preview.v2.png", 1, DAY, 4 * HOUR)?;
    f.put("abc/sub/parts", 1, DAY + 50, DAY + 50)?;
    let old = f.put("abcd", 1, DAY + 1, 4 * HOUR)?;
    assert_eq!(tidy::leaving(&f.0, 4, NOW as f64, false)?, [old]);
    assert!(tidy::leaving(&f.0, 4, NOW as f64, true)?.is_empty());
    assert_eq!(tidy::leaving(&f.0, 4, NOW as f64 + 0.5, false)?.len(), 4);
    assert!(tidy::leaving(&f.0.join("absent"), 0, NOW as f64, false)?.is_empty());
    Ok(())
}

#[test]
fn tidy_only_unlinks_expired_files_and_prunes_empty_children() -> io::Result<()> {
    let f = Folder::new()?;
    let data = f.0.join("cue");
    let share = f.0.join("share");
    let old = 2 * DAY;
    let cold = f.put("cue/materials/card/parts/mesh", 2_750_000, old, 4 * HOUR)?;
    let stays = [
        f.put("cue/recordings/active", 5, old, 2 * HOUR)?,
        f.put("cue/dances/kept.jsonl", 1, old, old)?,
        f.put("cue/tiles/tile-plain.webp", 1, old, old)?,
        f.put("share/songs/stage/one/audio", 1, old, 4 * HOUR)?,
        f.put("not-a-root/safe", 2, old, old)?,
    ];
    let song = f.put("share/songs/stage/two/a/b", 10, old, DAY + 1)?;
    let over = f.put("share/images/big", 1_000_000_001, 4 * HOUR, 4 * HOUR)?;
    let within = f.put("share/music/big", 4_000_000_000, 4 * HOUR, 4 * HOUR)?;
    symlink(f.0.join("not-a-root"), data.join("materials/alias"))?;
    let mut out = Vec::new();
    let clock = local("2026-12-25T03:30:03.75")?;
    let mut times = [NOW as f64; 6].into_iter();
    tidy::run(
        &share,
        &data,
        || times.next().unwrap_or(clock),
        |when, limit| {
            assert_eq!((when as f64, limit), (clock.trunc(), 96));
            assert!(!cold.exists() && !song.exists() && !over.exists());
            Ok((4, 2))
        },
        &mut out,
    )?;
    assert_eq!(
        String::from_utf8_lossy(&out),
        concat!(
            "materials: 1 files deleted, 2.8 MB freed\n",
            "recordings: 0 files deleted, 0.0 MB freed\n",
            "heard: 0 files deleted, 0.0 MB freed\n",
            "images: 1 files deleted, 1000.0 MB freed\n",
            "music: 0 files deleted, 0.0 MB freed\n",
            "stage: 1 files deleted, 0.0 MB freed\n",
            "tiles: 4 classified, 2 to retry\n"
        )
    );
    assert!(!data.join("materials/card").exists() && !share.join("songs/stage/two").exists());
    assert!(stays.iter().all(|path| path.is_file()) && within.exists());
    assert!(data.join("materials/alias").is_symlink());
    Ok(())
}

#[test]
fn a_day_counts_from_creation_or_from_use_and_recent_playback_wins() -> io::Result<()> {
    let f = Folder::new()?;
    let old = f.put("old.m4a", 1, 25 * HOUR, 3 * HOUR)?;
    let newer = f.put("new.m4a", 1, 23 * HOUR, 3 * HOUR)?;
    let playing = f.put("playing.m4a", 1, 30 * HOUR, HOUR)?;
    let stale = f.put("stale.webp", 1, 2 * DAY, 25 * HOUR)?;
    let mut expired = tidy::leaving(&f.0, u64::MAX, NOW as f64, false)?;
    expired.sort();
    assert_eq!(expired, [old.clone(), stale.clone()]);
    assert_eq!(tidy::leaving(&f.0, u64::MAX, NOW as f64, true)?, std::slice::from_ref(&stale));
    let mut later = tidy::leaving(&f.0, u64::MAX, NOW as f64 + 5400.0, false)?;
    later.sort();
    assert_eq!(later, [newer, old, playing, stale]);
    Ok(())
}

#[test]
fn quota_evicts_the_longest_unopened_and_preserves_recent_files() -> io::Result<()> {
    let f = Folder::new()?;
    for hours in 5..=8 {
        f.put(&format!("{hours}.webp"), 10, hours * HOUR, hours * HOUR)?;
    }
    assert_eq!(tidy::leaving(&f.0, 25, NOW as f64, false)?, [f.0.join("7.webp"), f.0.join("8.webp")]);
    let active = Folder::new()?;
    active.put("a.webp", 100, 3 * HOUR, 12 * 60)?;
    active.put("b.webp", 100, 3 * HOUR, 30 * 60)?;
    assert!(tidy::leaving(&active.0, 50, NOW as f64, false)?.is_empty());
    Ok(())
}

#[test]
fn tile_review_runs_only_at_three_after_all_six_fresh_clock_reads() -> io::Result<()> {
    let f = Folder::new()?;
    let first = f.put("cue/materials/one", 1, 2 * DAY, 2 * HOUR)?;
    let next = f.put("cue/recordings/two", 1, 2 * DAY, 2 * HOUR)?;
    for stamp in ["2026-12-25T02:59:59", "2026-12-25T04:00:00", "2026-12-25T15:00:00", "2026-12-25T03:00:00"] {
        let at = local(stamp)?;
        let mut times = std::iter::once(NOW as f64).chain([NOW as f64 + 1.0; 5]);
        let mut out = Vec::new();
        let result =
            tidy::run(&f.0.join("home"), &f.0.join("cue"), || times.next().unwrap_or(at), |_, _| Err(io::Error::other("index")), &mut out);
        assert_eq!(result.is_err(), stamp.contains("T03:"));
        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 6);
        assert!(first.exists() && !next.exists());
    }
    Ok(())
}

#[test]
fn local_deadlines_cross_midnight_and_equal_times_go_to_tomorrow() -> io::Result<()> {
    let midnight = local("2027-01-01T00:00:00")?;
    let seven = local("2027-01-01T07:00:00")?;
    assert_eq!(dances::deadline("7:0", midnight - 0.5)?, seven);
    assert_eq!(dances::deadline("07:00", seven - 0.5)?, seven);
    assert_eq!(dances::deadline("07:00", seven)?, local("2027-01-02T07:00:00")?);
    assert_eq!(dances::deadline("00:00", midnight)?, local("2027-01-02T00:00:00")?);
    for bad in ["no", "23:60", "24:00", "00:00:00", "1:-1"] {
        assert!(dances::deadline(bad, midnight).is_err());
    }
    Ok(())
}

#[derive(Default)]
struct Log {
    text: RefCell<Vec<u8>>,
    flushed: Cell<usize>,
}

impl Write for &Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.text.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushed.set(self.text.borrow().len());
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Learn,
    Interrupt,
    Timeout(u32),
    Refuse,
    LearnedButRefused,
    Broken,
    Later,
    GiveUp,
}

struct World {
    folder: Folder,
    now: Cell<f64>,
    busy_until: Cell<f64>,
    refused: Cell<bool>,
    waits: RefCell<Vec<u64>>,
    pages: RefCell<VecDeque<Vec<u8>>>,
    searches: RefCell<Vec<String>>,
    lessons: RefCell<Vec<String>>,
    audio: RefCell<Vec<PathBuf>>,
    listening: Cell<bool>,
    stops: Cell<usize>,
    notes: RefCell<Vec<(String, Failure)>>,
    outcomes: RefCell<VecDeque<Outcome>>,
    premium: RefCell<Vec<(&'static str, f64, bool)>>,
    result: Option<Value>,
    log: Log,
}

impl World {
    fn new() -> io::Result<Self> {
        Ok(Self {
            folder: Folder::new()?,
            now: Cell::new(local("2026-12-25T00:00:00")?),
            busy_until: Cell::default(),
            refused: Cell::default(),
            waits: RefCell::default(),
            pages: RefCell::default(),
            searches: RefCell::default(),
            lessons: RefCell::default(),
            audio: RefCell::default(),
            listening: Cell::default(),
            stops: Cell::default(),
            notes: RefCell::default(),
            outcomes: RefCell::default(),
            premium: RefCell::default(),
            result: Some(json!({})),
            log: Log::default(),
        })
    }

    fn data(&self) -> PathBuf {
        self.folder.0.join("data")
    }
    fn state(&self) -> PathBuf {
        self.folder.0.join("history.json")
    }

    fn run(&self, args: &[&str]) -> io::Result<(Report, String)> {
        let given = dances::parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
            .map_err(io::Error::other)?
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.log.flushed.set(0);
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let report = runtime.block_on(dances::schedule(given, &self.data(), &self.state(), self, self, &mut &self.log))?;
        Ok((report, String::from_utf8(self.log.text.take()).map_err(io::Error::other)?))
    }

    fn advance(&self, seconds: f64) {
        self.now.set(self.now.get() + seconds);
    }
}

impl Sources for World {
    fn now(&self) -> f64 {
        self.now.get()
    }
    fn quiet(&self) -> bool {
        self.now() >= self.busy_until.get()
    }
    async fn sleep(&self, duration: Duration) {
        self.waits.borrow_mut().push(duration.as_secs());
        self.advance(duration.as_secs_f64());
    }
    async fn catalog(&self, path: &Path) -> io::Result<Vec<Wanted>> {
        assert_eq!(path, self.data().join("catalog.json"));
        Ok(vec![Wanted { artist: "Band", title: json!("G1"), members: 7 }, Wanted { artist: "Band", title: json!("G2"), members: 5 }])
    }
    async fn page(&self, url: &str) -> io::Result<Vec<u8>> {
        let mut pages = self.pages.borrow_mut();
        if pages.len() == 2 {
            assert!(url.contains("apple.com"));
        }
        pages.pop_front().ok_or_else(|| io::Error::other("missing page"))
    }
    fn refused(&self) -> bool {
        self.refused.get()
    }
    async fn search(&self, query: &str, limit: usize) -> Attempt<Vec<Track>> {
        assert_eq!(limit, 6);
        self.searches.borrow_mut().push(query.to_owned());
        let (artist, title) = query.split_once(' ').unwrap_or_default();
        let track = |id: &str, name: &str| Track {
            id: id.into(),
            title: name.into(),
            artist: artist.into(),
            duration_ms: 105000,
            thumbnail: "cover".into(),
            video: Upload { title: "upload".into(), channel: "channel".into() },
        };
        let first = track("fallback", "Unrelated");
        Ok(match title {
            "Missing" => Vec::new(),
            "Fallback" => vec![first],
            _ => vec![first, track(&format!("id-{title}"), title)],
        })
    }
    fn here(&self, id: &str) -> bool {
        id == "existing"
    }
    async fn prepare(&self, id: &str, cache_dir: Option<&Path>, sign_in: bool) -> Attempt<PathBuf> {
        assert!(!sign_in, "nightly preparation is always anonymous");
        let file = if let Some(dir) = cache_dir {
            assert!(dir.is_dir() && dir.starts_with(self.data().join("dances")));
            assert_ne!(id, "existing");
            let path = dir.join("synthetic");
            sys::replace_file(&path, 0o600, b"fixture").map_err(|why| Halt::Broken(why.to_string()))?;
            path
        } else {
            assert_eq!(id, "existing");
            self.folder.0.join("kept")
        };
        self.audio.borrow_mut().push(file.clone());
        if id == "id-Denied" {
            self.refused.set(true);
            return Err(Halt::Broken("SignInRequired()".into()));
        }
        Ok(file)
    }
}

struct Sweep(PathBuf);

impl Broom for Sweep {
    async fn close(self) -> Attempt<()> {
        assert!(!self.0.exists(), "the scratch directory is gone before releasing the crash guard");
        Ok(())
    }
}

fn field<'a>(track: &'a Object, key: &str) -> &'a str {
    track.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Effects for World {
    type Sweep = Sweep;
    fn known(&self, track: &Object) -> Attempt<Option<PathBuf>> {
        let path = self.data().join("dances").join(point_dance::file_name(field(track, "id"))?);
        Ok(path.exists().then_some(path))
    }
    fn head_of(&self, path: &Path) -> Option<Object> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
    fn not_yet(&self, track: &Object) -> Attempt<Option<String>> {
        let notes = self.notes.borrow();
        Ok(point_dance::failed(&notes, field(track, "id"), field(track, "title"), field(track, "artist"), self.now())?
            .first()
            .map(|(_, f)| f.why.clone()))
    }
    fn failed(&self, track: &Object, why: &str, again_s: f64) -> Attempt<()> {
        let note = Failure {
            title: field(track, "title").into(),
            artist: field(track, "artist").into(),
            why: why.into(),
            again: self.now() + again_s,
        };
        self.notes.borrow_mut().push((field(track, "id").into(), note));
        Ok(())
    }
    async fn scout(&self, track: &Object, learning: bool, patience: Duration) -> Attempt<Videos> {
        assert_eq!((learning, patience), (false, Duration::from_secs(30)));
        match field(track, "title") {
            "G1" => assert_eq!(track.get("members"), Some(&json!(7))),
            "G2" => assert_eq!(track.get("members"), Some(&json!(5))),
            "Fallback" => assert_eq!(field(track, "id"), "fallback"),
            "Replace" => assert_eq!(field(track, "id"), "existing"),
            _ => {}
        }
        let title = if field(track, "title") == "Sung" { "Live" } else { "Dance Practice" };
        Ok(Arc::new(Mutex::new(vec![Video { title: title.into(), worth: 2.0, ..Video::default() }])))
    }
    async fn broom(&self, path: &Path) -> Attempt<Sweep> {
        assert!(path.is_dir());
        Ok(Sweep(path.into()))
    }
    async fn lyrics_without_reader(&self, title: &str, _: &str, duration_ms: f64) -> Attempt<Option<Lyrics>> {
        self.listening.set(true);
        if title == "Fallback" {
            assert_eq!(duration_ms, 105000.0);
            return Ok(Some(Lyrics {
                lines: vec![Line { t_ms: None, text: "fixture".into() }],
                check: Check { by: vec!["fixture".into()], confirmed: true, script: "test", agreement: 1.0 },
            }));
        }
        Ok(None)
    }
    async fn hear(
        &self,
        track: &Object,
        words: &[Line],
        check: Option<&Check>,
        give: &mut dyn FnMut(Object) -> Attempt<()>,
    ) -> Attempt<()> {
        assert!(Path::new(field(track, "path")).is_file());
        assert_eq!(track.get("url"), Some(&json!("")));
        if field(track, "title") == "Fallback" {
            assert!(check.is_some_and(|check| check.confirmed) && words.first().is_some_and(|line| line.text == "fixture"));
        } else {
            assert!(words.is_empty() && check.is_none());
        }
        let beats = if field(track, "title") == "Silent" { json!([]) } else { json!([1]) };
        give(Object::from_iter([("beats".into(), json!({"beats":beats}))]))?;
        if field(track, "title") == "Talking" && self.stops.get() == 0 {
            self.busy_until.set(self.now() + 5.0);
        }
        give(Object::from_iter([("lines".into(), json!([{"t":1}]))]))
    }
    async fn taste(&self, track: &Object, beats: &Value) -> Attempt<Option<Object>> {
        assert_eq!(beats, &json!({"beats":[1]}));
        let dance = if field(track, "title") == "Ballad" { 0.4 } else { 0.5 };
        Ok(Some(Object::from_iter([("dance".into(), json!(dance))])))
    }
    async fn stop_listeners(&self) -> Attempt<()> {
        assert!(self.listening.replace(false));
        self.stops.set(self.stops.get().saturating_add(1));
        Ok(())
    }
    async fn learn(&self, track: &Object, heard: Measured, wanted: &dyn Fn() -> bool, whole: bool) -> Attempt<()> {
        assert!(!self.listening.get() && whole && heard.audio.exists());
        assert_eq!(heard.beats, json!({"beats":[1]}));
        assert_eq!(heard.lines, [json!({"t":1})]);
        assert_eq!(track.get("taste"), Some(&json!({"dance":0.5})));
        self.lessons.borrow_mut().push(field(track, "title").into());
        let give_up = || Halt::Unlearned { why: "given up".into(), again_s: 0.0 };
        match self.outcomes.borrow_mut().pop_front().unwrap_or(Outcome::Learn) {
            Outcome::Learn => Ok(()),
            Outcome::Interrupt => {
                self.busy_until.set(self.now() + 5.0);
                assert!(!wanted());
                self.advance(5.0);
                assert!(!wanted(), "a brief interruption latches");
                Err(give_up())
            }
            Outcome::Timeout(after) => {
                self.advance(f64::from(after) - 0.25);
                assert!(wanted());
                self.advance(0.25);
                assert!(!wanted());
                Err(give_up())
            }
            Outcome::Refuse => {
                self.refused.set(true);
                Err(give_up())
            }
            Outcome::LearnedButRefused => {
                self.refused.set(true);
                Ok(())
            }
            Outcome::Broken => Err(Halt::Broken("Oops()".into())),
            Outcome::Later => Err(Halt::Unlearned { why: "later".into(), again_s: 14.0 * 86400.0 }),
            Outcome::GiveUp => Err(give_up()),
        }
    }
    async fn discover(&self, quiet: &dyn Fn() -> bool, end: f64) -> io::Result<()> {
        self.premium.borrow_mut().push(("discover", end, quiet()));
        if self.result.is_none() {
            return Err(io::Error::other("discovery failed"));
        }
        Ok(())
    }
    async fn night(&self, quiet: &dyn Fn() -> bool, end: f64) -> io::Result<Value> {
        assert!(
            self.log.flushed.get() > 0 && self.log.flushed.get() == self.log.text.borrow().len(),
            "the solo summary must be flushed before premium work"
        );
        self.premium.borrow_mut().push(("night", end, quiet()));
        self.result.clone().ok_or_else(|| io::Error::other("premium failed"))
    }
}

#[test]
fn requests_first_then_reverse_history_catalog_and_chart_by_rank() -> io::Result<()> {
    let w = World::new()?;
    sys::replace_file(
        &w.state(),
        0o600,
        br#"{"played":[{"id":"older","title":"P2"},{"title":"ignored"},{"id":"new","title":"P1","artist":"A"}]}"#,
    )?;
    w.pages.borrow_mut().push_back(r#"{"feed":{"results":[{"name":"C1","artistName":"A"},{"name":"C2","artistName":"A","genres":[{"name":"음악"},{"name":"발라드"}]}]}}"#.as_bytes().to_vec());
    let (told, text) = w.run(&[" A - Front - Extra ", "a - front - extra (Official)", "--played", "--catalog", "--chart"])?;
    assert_eq!(told.asked, 7);
    assert_eq!(
        text,
        "asked 7, known 0, not yet again 0, learned 6 (A - Front - Extra; A - P1; Band - G1; A - C1;  - P2; Band - G2), failed 0\n"
    );
    assert_eq!(*w.searches.borrow(), ["A Front - Extra", "Band G1", "A C1", "Band G2"]);
    assert!(w.waits.borrow().is_empty() && w.premium.borrow().is_empty());
    Ok(())
}

#[test]
fn malformed_state_and_chart_fall_back_to_html_with_entities() -> io::Result<()> {
    let w = World::new()?;
    sys::replace_file(&w.state(), 0o600, b"{")?;
    w.pages.borrow_mut().extend([
        b"oops".to_vec(),
        br#"<p class="rank01"><a x> A &amp; B </a>
        <p class="rank02"> <a y> Z </a>"#
            .to_vec(),
    ]);
    let (report, _) = w.run(&["--played", "--chart"])?;
    assert_eq!(report.learned, ["Z - A & B"]);
    Ok(())
}

#[test]
fn old_skeleton_uses_original_recording_and_complete_dances_refund_the_try() -> io::Result<()> {
    let w = World::new()?;
    let kept = w.folder.put("kept", 5, 0, 0)?;
    w.folder.put("data/dances/id-New.jsonl", 0, 0, 0)?;
    w.folder.put("data/dances/id-New.keypoints.npz", 0, 0, 0)?;
    w.folder.put("data/dances/known-a.jsonl", 0, 0, 0)?;
    w.folder.put("data/dances/known-a.keypoints.npz", 0, 0, 0)?;
    sys::replace_file(&w.data().join("dances/id-Replace.jsonl"), 0o600, br#"{"song":{"id":"existing"}}"#)?;
    let (report, _) = w.run(&["A - New", "A - Replace", "A - Known", "A - More", "--most=1"])?;
    assert_eq!(
        report,
        Report {
            asked: 4,
            known: 2,
            learned: vec!["A - Replace".into()],
            stopped: "1 songs are enough for one run".into(),
            ..Report::default()
        }
    );
    assert_eq!(w.audio.borrow().as_slice(), std::slice::from_ref(&kept));
    assert!(kept.exists());
    Ok(())
}

#[test]
fn no_dance_title_costs_no_try_and_the_note_expires_at_equality() -> io::Result<()> {
    let w = World::new()?;
    let (report, _) = w.run(&["A - Sung", "A - Fallback", "--most", "1"])?;
    assert_eq!(report.failed, [("A - Sung".into(), "no title of a video names a dance of it".into())]);
    assert_eq!(report.learned, ["A - Fallback"]);
    assert_eq!(w.stops.get(), 1);
    assert!(w.audio.borrow().iter().all(|file| !file.exists()));
    w.advance(14.0 * 86400.0 - 0.5);
    assert_eq!(w.run(&["a - Sung (Live)"])?.0.later, 1);
    w.advance(0.5);
    assert_eq!(w.run(&["A - Sung"])?.0.failed.len(), 1);
    Ok(())
}

#[test]
fn retries_go_to_the_back_without_failure_or_delay_and_quiet_waits_are_ten_seconds() -> io::Result<()> {
    let w = World::new()?;
    w.busy_until.set(w.now() + 11.0);
    w.outcomes.borrow_mut().push_back(Outcome::Interrupt);
    let (report, _) = w.run(&["A - One", "A - Two", "--most", "2", "--until", "07:00"])?;
    assert_eq!(report, Report { asked: 2, learned: vec!["A - Two".into(), "A - One".into()], ..Report::default() });
    assert_eq!(*w.lessons.borrow(), ["One", "Two", "One"]);
    assert_eq!(*w.waits.borrow(), [10, 10, 20, 20]);
    assert!(w.notes.borrow().is_empty());
    Ok(())
}

#[test]
fn busy_does_not_gather_sources_and_cannot_wait_into_the_deadline() -> io::Result<()> {
    let w = World::new()?;
    let end = local("2026-12-25T07:00:00")?;
    w.now.set(end - 10.0);
    w.busy_until.set(end);
    for args in [vec!["A - One", "--catalog"], vec!["A - One", "--catalog", "--until", "07:00"]] {
        assert_eq!(w.run(&args)?.0, Report { asked: 1, stopped: "he needs the machine".into(), ..Report::default() });
    }
    assert!(w.waits.borrow().is_empty() && w.searches.borrow().is_empty());
    assert_eq!(*w.premium.borrow(), [("night", end, false)]);
    Ok(())
}

#[test]
fn cutoff_stops_before_search_and_an_in_flight_lesson_is_not_blamed() -> io::Result<()> {
    let end = local("2026-12-25T07:00:00")?;
    for before in [0.0, 1.0] {
        let w = World::new()?;
        w.now.set(end - 7200.0 - before);
        if before > 0.0 {
            w.outcomes.borrow_mut().push_back(Outcome::Timeout(1));
        }
        let (report, _) = w.run(&["A - One", "A - Two", "--until", "07:00"])?;
        assert_eq!(
            report,
            Report { asked: 2, stopped: "YouTube is left in peace before his morning".into(), ..Report::default() },
            "morning must be protected"
        );
        assert!(w.notes.borrow().is_empty() && w.waits.borrow().is_empty());
        assert_eq!(w.searches.borrow().len(), usize::from(before > 0.0));
        let mut calls = Vec::new();
        if before > 0.0 {
            calls.push(("discover", end - 7200.0, true));
        }
        calls.push(("night", end, true));
        assert_eq!(*w.premium.borrow(), calls);
    }
    Ok(())
}

#[test]
fn refusals_before_during_and_after_success_never_blame_a_song() -> io::Result<()> {
    for (title, refused, outcome, learned, searched) in [
        ("A - One", true, Outcome::Learn, 0, 0),
        ("A - Denied", false, Outcome::Learn, 0, 1),
        ("A - One", false, Outcome::Refuse, 0, 1),
        ("A - One", false, Outcome::LearnedButRefused, 1, 1),
    ] {
        let w = World::new()?;
        w.refused.set(refused);
        w.outcomes.borrow_mut().push_back(outcome);
        let (report, _) = w.run(&[title, "A - Two"])?;
        assert_eq!(report.stopped, "YouTube asks him to sign in", "refusal must end the night");
        assert_eq!((report.learned.len(), w.searches.borrow().len()), (learned, searched), "refusal must end the night");
        assert!(report.failed.is_empty() && w.notes.borrow().is_empty(), "refusal must end the night");
        assert!(w.audio.borrow().iter().all(|path| !path.exists()));
    }
    Ok(())
}

#[test]
fn failure_kinds_keep_their_own_waits_and_always_release_audio_and_listeners() -> io::Result<()> {
    let w = World::new()?;
    let began = w.now();
    w.outcomes.borrow_mut().extend([Outcome::Timeout(1200), Outcome::Broken, Outcome::GiveUp]);
    let (_, text) = w.run(&["A - Missing", "A - Silent", "A - Ballad", "A - Long", "A - Broken", "A - Now"])?;
    assert_eq!(
        text,
        concat!(
            "asked 6, known 0, not yet again 0, learned 0, failed 6 (A - Missing: no recording was found; ",
            "A - Silent: the song could not be heard; A - Ballad: it is no dance song; A - Long: it took too long; ",
            "A - Broken: it broke: Oops(); A - Now: given up)\n"
        )
    );
    let notes = w.notes.borrow();
    let due: Vec<_> = notes.iter().map(|(id, note)| (id.as_str(), note.again - began)).collect();
    assert_eq!(
        due,
        [("missing-a", 14.0 * 86400.0), ("silent-a", 86400.0), ("ballad-a", 365.0 * 86400.0), ("long-a", 87600.0), ("broken-a", 87600.0)]
    );
    assert_eq!(w.stops.get(), 5);
    assert!(w.audio.borrow().iter().all(|file| !file.exists()));
    Ok(())
}

#[test]
fn only_six_consecutive_short_failures_stop_the_run() -> io::Result<()> {
    let w = World::new()?;
    let mut outcomes = VecDeque::from([Outcome::Broken; 5]);
    outcomes.push_back(Outcome::Later);
    outcomes.extend([Outcome::GiveUp; 5]);
    outcomes.push_back(Outcome::Learn);
    outcomes.extend([Outcome::GiveUp; 7]);
    let songs: Vec<_> = (0..outcomes.len()).map(|n| format!("A - song{n}")).collect();
    *w.outcomes.borrow_mut() = outcomes;
    let mut args: Vec<_> = songs.iter().map(String::as_str).collect();
    args.extend(["--most", "20", "--until", "07:00"]);
    let (report, _) = w.run(&args)?;
    assert_eq!(report.stopped, "6 songs in a row broke");
    assert_eq!((report.failed.len(), report.learned), (17, vec!["A - song11".to_owned()]));
    assert_eq!(*w.waits.borrow(), [20; 17]);
    Ok(())
}

#[test]
fn room_counts_top_level_files_only_and_the_exact_cap_still_fits() -> io::Result<()> {
    let w = World::new()?;
    w.folder.put("data/dances/.full", 50_000_000_000, 0, 0)?;
    w.folder.put("data/dances/temp/sub", 1, 0, 0)?;
    assert_eq!(w.run(&["A - One"])?.0.learned, ["A - One"]);
    w.folder.put("data/dances/extra", 1, 0, 0)?;
    assert_eq!(w.run(&["A - Two"])?.0.stopped, "no room for more dances");
    assert_eq!(*w.searches.borrow(), ["A One"]);
    Ok(())
}

#[test]
fn premium_failure_is_isolated_and_reports_preserve_order_and_truncate_samples() -> io::Result<()> {
    let mut w = World::new()?;
    w.result = None;
    let (_, text) = w.run(&["A - One", "--until", "07:00"])?;
    assert_eq!(text, "asked 1, known 0, not yet again 0, learned 1 (A - One), failed 0\n");
    w.result =
        Some(json!({"did":["a","b","c","d","e","f"],"failed":["g"],"missing":["h"],"refused":{"z":"late","a":"early"},"stopped":"over"}));
    let (_, text) = w.run(&["--until=07:00"])?;
    assert_eq!(
        text,
        concat!(
            "asked 0, known 0, not yet again 0, learned 0, failed 0\n",
            "premium none: nothing done, did 6 (a; b; c; d; e), failed 1 (g), missing 1 (h), refused z: late, refused a: early, stopped: over\n"
        )
    );
    Ok(())
}

#[test]
fn invalid_song_and_count_are_usage_errors_and_hours_must_be_local() -> io::Result<()> {
    let w = World::new()?;
    let config = velody_out::music::fetch::Config::new(w.folder.0.clone(), Vec::new());
    let songs = Arc::new(velody_out::music::fetch::Songs::new(config.clone()));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    for args in [vec!["missing separator"], vec!["A -   "], vec!["--most", "x"], vec!["--bad"]] {
        let args: Vec<_> = args.into_iter().map(OsString::from).collect();
        let exit = runtime.block_on(dances::main(&args, &songs, config.clone(), &w));
        assert_eq!(exit, std::process::ExitCode::from(2));
    }
    let error = dances::deadline("30:00", 0.0).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(error.to_string(), "ValueError: hour must be in 0..23");
    Ok(())
}

#[test]
fn interruption_during_hearing_releases_the_ear_before_retrying_or_stopping() -> io::Result<()> {
    let w = World::new()?;
    let (report, _) = w.run(&["A - Talking", "--most", "1", "--until", "07:00"])?;
    assert_eq!(report, Report { asked: 1, learned: vec!["A - Talking".to_owned()], ..Report::default() });
    assert_eq!(*w.waits.borrow(), [10, 20]);
    assert_eq!(*w.lessons.borrow(), ["Talking"]);
    assert_eq!(w.stops.get(), 2);
    assert!(w.audio.borrow().iter().all(|file| !file.exists()));
    let manual = World::new()?;
    let (report, _) = manual.run(&["A - Talking"])?;
    assert_eq!(report, Report { asked: 1, stopped: "he needs the machine".into(), ..Report::default() });
    assert!(manual.lessons.borrow().is_empty() && manual.notes.borrow().is_empty() && manual.waits.borrow().is_empty());
    assert_eq!(manual.stops.get(), 1);
    Ok(())
}

#[test]
fn tile_review_counts_an_unreadable_fixture_then_waits_to_retry() -> io::Result<()> {
    let f = Folder::new()?;
    let data = f.0.join("cue");
    let tile = f.put("cue/tiles/tile-plain.webp", 1, DAY, DAY)?;
    let index = velody_store::tiles::Tiles::new(data.join("tiles/index.db"), f.0.join("empty-library"), data.join("tiles"), None);
    for (stamp, failed) in [("2026-12-25T03:00:00", 1), ("2026-12-25T03:59:59", 0), ("2026-12-26T03:00:00", 1)] {
        let at = local(stamp)?;
        let mut out = Vec::new();
        let review = |now, limit| {
            index.review(now, limit, &mut |_body| panic!("unreadable tile must not reach inference")).map_err(io::Error::other)
        };
        tidy::run(&f.0.join("home"), &data, || at, review, &mut out)?;
        assert!(String::from_utf8_lossy(&out).ends_with(&format!("tiles: 0 classified, {failed} to retry\n")));
        assert!(tile.exists());
    }
    Ok(())
}
