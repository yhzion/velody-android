//! What the stage server reckons, from `backend/stage/director.py`: what stands on a screen, what a page or a big screen is told of
//! it, which file lies behind an address and who may call. Sockets, tasks and files are the service's.

use crate::access;
use crate::cues::{self, Patterns};
use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub type Object = Map<String, Value>;

/// What Python would fall over with.
#[derive(Debug)]
pub enum Fault {
    Key,
    Type,
    Value,
    Pattern(ReError),
}
impl From<ReError> for Fault {
    fn from(error: ReError) -> Self {
        Self::Pattern(error)
    }
}
pub type Result<T, E = Fault> = std::result::Result<T, E>;

/// Whoever looks again, on a new page or after a while, finds the last screen for this long.
const KEPT_S: f64 = 900.0;
/// How long a question waits when the gateway does not say.
const ASKED_S: f64 = 180.0;
/// How long the phone's word about the sky around it holds.
const OUTSIDE_S: f64 = 900.0;
const LOOPBACK: [&str; 2] = ["127.0.0.1", "::1"];
/// The name says what is in it.
const LASTING: &str = "public, max-age=31536000, immutable";
/// May be kept, but is asked for every time.
const FRESH: &str = "no-cache";

/// Whether a look-up has found anything at all.
pub fn known(data: &Object) -> bool {
    data.keys().any(|key| tells(key))
}

/// Whether what stands under this name is something that was found.
pub fn tells(key: &str) -> bool {
    !matches!(key, "now" | "asked" | "not_found" | "pending" | "goods")
}

/// Whether there is something in a cue to be read or seen: the words, or the thing itself.
pub fn says(p: &Patterns, cue: &str) -> Result<bool, ReError> {
    let shows = matches!(cues::attr(p, cue, "id")?.as_deref(), Some("lead" | "thing"))
        || cue.contains("data-material=\"map-")
        || cue.contains("<div data-day ")
        || cue.contains("<svg data-chart=");
    Ok(shows && matches!(cues::attr(p, cue, "op")?.as_deref(), None | Some("add")))
}

/// A few words to be read from some way off.
pub fn large(name: &str, words: &str, size: f64, place: &str, shade: f64) -> String {
    let head = words.char_indices().nth(40).and_then(|(end, _)| words.get(..end)).unwrap_or(words);
    format!(
        "<cue id=\"{name}\" layer=\"text\" place=\"{place}\" align=\"center middle\"><p style=\"margin:0;text-align:center;text-wrap:balance;word-break:keep-all;opacity:{};font:700 {}em/1.25 'Gowun Dodum','Noto Sans KR'\">{}</p></cue>",
        num::float_str(shade),
        num::float_str(size),
        text::html_escape(head)
    )
}

/// The pictures of things that stand on the screen, the great one first and then the newest: what he means by "this".
pub fn on_screen(p: &Patterns, board: &Board) -> Result<Vec<String>> {
    // a cut-out, a photograph or a thing in 3D; painted scenes and maps are no things
    let pictured =
        Re::new(r#"data-material="(cut-(?:real-)?[0-9a-f]{12}\.webp|[0-9a-f]{12}\.(?:jpg|png|webp)|3d-[0-9a-f]{12}\.glb)""#, Flags::EMPTY)?;
    let mut shown = Vec::new();
    for msg in board.0.iter().rev().map(|(_, msg)| msg) {
        if msg.get("type").ok_or(Fault::Key)? == "cue" {
            shown.push(msg.get("xml").ok_or(Fault::Key)?);
        }
    }
    let mut cues = Vec::with_capacity(shown.len());
    for cue in shown {
        let cue = cue.as_str().ok_or(Fault::Type)?;
        cues.push((cues::attr(p, cue, "id")?.as_deref() != Some("thing"), cue));
    }
    cues.sort_by_key(|(other, _)| *other);
    let mut out: Vec<String> = Vec::new();
    for (_, cue) in cues {
        for found in pictured.finditer(cue)? {
            if let Some(key) = found.group(1)
                && !out.iter().any(|had| had == key)
            {
                out.push(key.to_owned());
            }
        }
    }
    Ok(out)
}

fn xml(msg: &Object) -> Result<&str> {
    msg.get("xml").ok_or(Fault::Key)?.as_str().ok_or(Fault::Type)
}

/// Every answer writes as if it had the screen for itself; here it gets its room. Nothing where Python finds no tag to write into.
pub fn placed(p: &Patterns, room: cues::Box, cue: &str) -> Result<Option<String>, ReError> {
    if room == cues::FULL || matches!(cues::attr(p, cue, "op")?.as_deref(), Some("scene" | "next" | "remove")) {
        return Ok(Some(cue.to_owned()));
    }
    let own = cues::box_(p, cues::attr(p, cue, "place")?.as_deref()).unwrap_or(cues::FULL);
    cues::with_attr(p, cue, "place", &cues::spot(cues::into(own, room)))
}

/// The messages that make up a screen, in the order they came: a key that is set again keeps its place, as in a Python dict.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board(pub Vec<(Value, Object)>);

impl Board {
    pub fn set(&mut self, key: Value, msg: Object) {
        match self.0.iter_mut().find(|(had, _)| *had == key) {
            Some((_, old)) => *old = msg,
            None => self.0.push((key, msg)),
        }
    }

    pub fn pop(&mut self, key: &Value) -> Option<Object> {
        let at = self.0.iter().position(|(had, _)| had == key)?;
        Some(self.0.remove(at).1)
    }
}

/// A task as a rule sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Task {
    pub done: bool,
}

/// What the service has to do after a rule of the question has changed the screen.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Put this message on the screen.
    Send(Object),
    /// Look at the question again when it runs out.
    Expire { id: Value, until: f64 },
}

/// What the rules read and write of one device's screen. `now` is the clock that only runs forward, in seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub pages: usize,
    /// The big screens that show what this device shows.
    pub watchers: usize,
    /// He lets those big screens see it.
    pub on_air: bool,
    pub cast_there: bool,
    pub hello: Object,
    pub location: Option<Value>,
    pub neighbourhood: Option<Value>,
    pub outside_until: f64,
    pub sky_task: Option<Task>,
    pub play: Option<Task>,
    pub making: Option<Task>,
    /// Of every answer on its way: whether it is done.
    pub answers: Vec<bool>,
    pub board: Board,
    /// The same for a model: id -> one line.
    pub screen: Vec<(String, String)>,
    pub moment: i64,
    /// When the screen last changed.
    pub at: f64,
    pub asked_now: Option<Object>,
    pub asked_until: f64,
}

impl Session {
    pub fn shape(&self) -> Value {
        let said = |key| self.hello.get(key).cloned().unwrap_or(Value::Null);
        json!({"type": "shape", "w": said("w"), "h": said("h"), "dpr": said("dpr"), "here": self.on_air && self.pages > 0,
            "seen": self.hello.get("seen").cloned().unwrap_or(Value::Bool(true))})
    }

    /// What brings a big screen to where the phone is. Off the air it is an empty screen.
    pub fn snapshot(&self) -> Result<Vec<Value>> {
        let shown: Vec<&Object> = if self.on_air { self.board.0.iter().map(|(_, m)| m).collect() } else { Vec::new() };
        let mut stands = false;
        for m in &shown {
            if m.get("type").ok_or(Fault::Key)? == "cue" {
                stands = true;
                break;
            }
        }
        let mut out = vec![self.shape(), json!({"type": if stands { "moment" } else { "clear" }, "id": self.moment})];
        out.extend(shown.into_iter().map(|m| Value::Object(m.clone())));
        Ok(out)
    }

    /// He sends this screen to the big screens, or stops. When that is news: what they are told.
    pub fn air(&mut self, on: bool) -> Result<Option<Vec<Value>>> {
        if on == self.on_air {
            return Ok(None);
        }
        self.on_air = on;
        self.snapshot().map(Some)
    }

    /// Slides look on, or receive the phone's screen.
    pub fn looked_at(&self) -> bool {
        self.watchers > 0 || self.cast_there
    }

    /// The board holds the last form of every cue.
    pub fn pin(&mut self, p: &Patterns, sid: &str, mut msg: Object) -> Result<()> {
        let cue = xml(&msg)?;
        let op = cues::attr(p, cue, "op")?.filter(|op| !op.is_empty()).unwrap_or_else(|| "add".to_owned());
        let cid = match cues::attr(p, cue, "id")?.filter(|id| !id.is_empty()) {
            Some(id) => id,
            None => value::str(msg.get("seq").ok_or(Fault::Key)?),
        };
        let key = json!(["cue", sid, cid]);
        let old = self.board.pop(&key).filter(|old| !old.is_empty());
        if op == "remove" {
            self.screen.retain(|(id, _)| *id != cid);
            if old.is_some() {
                self.board.set(key, msg); // a page that is away just now still has to take it off
            }
            return Ok(());
        }
        // only some of its attributes change
        if let Some(mut old) = old
            && matches!(op.as_str(), "patch" | "velody")
            && p.without_first_tag(cue)?.starts_with("</cue>")
            && cues::attr(p, xml(&old)?, "op")?.as_deref() != Some("hand")
        {
            let mut kept = xml(&old)?.to_owned();
            for name in ["place", "mood", "feel", "gesture", "palette", "shape", "align", "until"] {
                if let Some(said) = cues::attr(p, cue, name)?.filter(|said| !said.is_empty()) {
                    kept = cues::with_attr(p, &kept, name, &said)?.ok_or(Fault::Type)?;
                }
            }
            old.insert("xml".to_owned(), Value::String(kept));
            if let Some(kept) = old.remove("xml") {
                msg.insert("xml".to_owned(), kept);
            }
        }
        if !matches!(op.as_str(), "next" | "hand") {
            let line = cues::outline(p, xml(&msg)?)?;
            match self.screen.iter_mut().find(|(id, _)| *id == cid) {
                Some((_, old)) => *old = line,
                None => self.screen.push((cid, line)),
            }
        }
        self.board.set(key, msg);
        Ok(())
    }

    /// The waiting question is not part of any one screen: every new screen and every page that comes back gets it again, until it
    /// has expired.
    pub fn keep_question(&mut self, now: f64) -> Result<Vec<Effect>> {
        let mut effects = Vec::new();
        if now >= self.asked_until
            && let Some(asked) = self.asked_now.as_ref().filter(|q| !q.is_empty())
        {
            let mut done = Object::new();
            done.insert("id".to_owned(), asked.get("id").ok_or(Fault::Key)?.clone());
            done.insert("done".to_owned(), Value::Bool(true));
            effects = self.question(&done, now)?;
        }
        if let Some(asked) = self.asked_now.as_ref().filter(|q| !q.is_empty()) {
            let key = json!(["question", asked.get("id").ok_or(Fault::Key)?]);
            self.board.set(key, asked.clone());
        }
        Ok(effects)
    }

    /// A question with buttons from the gateway (#86). It stays above the screen until it is done: by the gateway's word, which
    /// counts only for the question it names, or by its own expiry.
    pub fn question(&mut self, req: &Object, now: f64) -> Result<Vec<Effect>> {
        let id = || req.get("id").cloned().unwrap_or(Value::Null);
        if req.get("done").is_some_and(value::truthy) {
            if self.asked_now.as_ref().is_none_or(|q| q.get("id").unwrap_or(&Value::Null) != req.get("id").unwrap_or(&Value::Null)) {
                return Ok(Vec::new());
            }
            self.asked_now = None;
            self.board.pop(&json!(["question", id()]));
            let msg = [("type", json!("question")), ("id", id()), ("done", json!(true))];
            return Ok(vec![Effect::Send(msg.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())]);
        }
        let mut asked = Object::new();
        asked.insert("type".to_owned(), json!("question"));
        for key in ["id", "text", "buttons"] {
            asked.insert(key.to_owned(), req.get(key).ok_or(Fault::Key)?.clone());
        }
        self.asked_now = Some(asked.clone());
        let ttl = match req.get("ttl_s").filter(|v| value::truthy(v)) {
            None => ASKED_S,
            Some(Value::String(said)) => num::float_of(said).map_err(|_| Fault::Value)?,
            Some(said) => value::number(said).ok_or(Fault::Type)?,
        };
        self.asked_until = now + ttl;
        Ok(vec![Effect::Send(asked), Effect::Expire { id: id(), until: self.asked_until }])
    }

    /// What stands on the screen is an answer of long ago: "now" in it is not now any more.
    pub fn over(&self, now: f64) -> bool {
        !self.board.0.is_empty() && now - self.at > KEPT_S && !self.busy()
    }

    pub fn busy(&self) -> bool {
        self.singing() || self.answers.iter().any(|done| !done)
    }

    pub fn singing(&self) -> bool {
        [self.play, self.making].into_iter().flatten().any(|song| !song.done)
    }

    /// Whether somebody can see it: a page lives on in a pocket and through the night.
    pub fn watched(&self) -> bool {
        self.pages > 0 && self.hello.get("seen").is_none_or(value::truthy)
    }

    pub fn nearby(&self, now: f64) -> Option<&Value> {
        if now < self.outside_until { self.neighbourhood.as_ref() } else { None }
    }

    /// The phone says where it is. True when the sky has to be looked at anew.
    pub fn outside(&mut self, place: Option<Value>, now: f64) -> bool {
        self.location = place.clone();
        let there = place.as_ref().is_some_and(value::truthy);
        if there && place.as_ref() == self.nearby(now) && self.sky_task.is_some_and(|task| !task.done) {
            self.outside_until = now + OUTSIDE_S;
            return false;
        }
        self.neighbourhood = place;
        self.outside_until = if there { now + OUTSIDE_S } else { 0.0 };
        true
    }

    /// A song is on the stage, and still being performed.
    pub fn performing(&self) -> bool {
        self.play.is_some_and(|play| !play.done)
    }
}

/// The items that `for` finds in a list, the letters of a text or the keys of a dict.
fn items(of: Option<&Value>) -> Result<Vec<Cow<'_, Value>>> {
    let text = |said: String| Cow::Owned(Value::String(said));
    match of {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.iter().map(Cow::Borrowed).collect()),
        Some(Value::String(letters)) => Ok(letters.chars().map(|c| text(c.to_string())).collect()),
        Some(Value::Object(map)) => Ok(map.keys().map(|k| text(k.clone())).collect()),
        Some(_) => Err(Fault::Type),
    }
}

/// One line about how smoothly a song ran on the phone, as its page counted it.
pub fn how_it_went(m: &Object) -> Result<String> {
    let said = |key: &str| m.get(key).map_or_else(|| "None".to_owned(), value::str);
    // a dict cannot be sliced
    if matches!(m.get("worst"), Some(Value::Object(_))) {
        return Err(Fault::Key);
    }
    let mut slow = Vec::new();
    for worst in items(m.get("worst"))?.iter().take(6) {
        let parts = items(Some(worst.as_ref()))?;
        let [gap, what, busy] = parts.as_slice() else { return Err(Fault::Value) };
        let what: String = value::str(what).chars().take(90).collect();
        let what = if what.is_empty() { "no script of the page" } else { &what };
        slow.push(format!("{} ms ({what}, page busy {} ms)", value::str(gap), value::str(busy)));
    }
    let steps: Vec<String> = items(m.get("at"))?
        .iter()
        .enumerate()
        .filter(|(_, share)| value::truthy(share))
        .map(|(k, share)| format!("{k}: {} %", value::str(share)))
        .collect();
    let head: String = said("song").chars().take(60).collect();
    let without: Vec<String> = items(m.get("without"))?.iter().map(|one| value::str(one)).collect();
    let without = without.join(", ");
    let slow = slow.join("; ");
    Ok(format!(
        "\"{head}\" {}x{}@{}: {} frames of {} ms, {} late ({} because the page was busy), {} over 33 ms, p99 {} ms; time at each step of 0 (all) to 6 (least): {}; {} % drawn at half the pace of a hot phone; {} times down, {} times up, step {} at the end, heat {}; mostly without {}; slowest: {}",
        said("w"),
        said("h"),
        said("dpr"),
        said("frames"),
        said("beat"),
        said("late"),
        said("own"),
        said("over33"),
        said("p99"),
        steps.join(", "),
        m.get("slow").map_or_else(|| "0".to_owned(), value::str),
        said("drops"),
        said("rises"),
        said("step"),
        said("heat"),
        if without.is_empty() { "nothing" } else { &without },
        if slow.is_empty() { "none" } else { &slow },
    ))
}

/// What a page written by a model may do, whatever slips through: nothing foreign is loaded and nothing foreign runs.
pub fn policy(page: &str) -> Result<String, ReError> {
    let importmap = Re::new(r#"<script type="importmap">(.*?)</script>"#, Flags { dotall: true, ..Flags::EMPTY })?;
    // Python reads a page with its lines ending in `\n`, however they are written
    let plain = page.contains('\r').then(|| page.replace("\r\n", "\n").replace('\r', "\n"));
    let own = importmap.search(plain.as_deref().unwrap_or(page))?;
    let known = own.as_ref().and_then(|m| m.group(1)).map_or_else(String::new, |own| {
        format!("'sha256-{}' ", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(own.as_bytes())))
    });
    Ok(format!(
        "default-src 'none'; script-src 'self' {known}'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self'; font-src 'self'; connect-src 'self' data: blob:; worker-src 'self' blob:; frame-src 'self' https://www.youtube.com; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    ))
}

/// The folders whose files a phone may have.
pub struct Roots<'a> {
    pub web: &'a Path,
    pub data: &'a Path,
    pub songs: &'a Path,
    pub tiles: &'a Path,
    /// The textures lie on the shared disk.
    pub nas_textures: bool,
}

/// The file behind a path and how long a phone may keep it, or nothing outside the served folders. `resolve` follows the links of
/// the file system as `Path.resolve` does.
pub fn locate<E>(
    path: &str,
    roots: &Roots<'_>,
    resolve: impl Fn(&Path) -> Result<PathBuf, E>,
) -> Result<Option<(PathBuf, &'static str)>, E> {
    let path = if path == "/" { "/index.html" } else { path };
    if roots.nas_textures
        && let Some(name) = path.strip_prefix("/media/tiles/")
    {
        let tile = name
            .strip_prefix("tile-")
            .and_then(|rest| rest.strip_suffix(".webp"))
            .is_some_and(|key| !key.is_empty() && key.chars().all(|c| c == '-' || c == '_' || text::is_alnum(c)));
        return Ok(tile.then(|| (roots.tiles.join(name), LASTING)));
    }
    let fonts = roots.data.join("fonts");
    let folders: [(&str, &Path, &str); 4] =
        [("/songs/", roots.songs, FRESH), ("/media/", roots.data, LASTING), ("/fonts/", &fonts, FRESH), ("/", roots.web, FRESH)];
    let Some((rest, root, keep)) = folders.iter().find_map(|(prefix, root, keep)| Some((path.strip_prefix(prefix)?, *root, *keep))) else {
        return Ok(None);
    };
    let file = resolve(&root.join(rest))?;
    let inside = |folder: PathBuf| file.ancestors().skip(1).any(|a| a == folder);
    if inside(resolve(&roots.data.join("tiles"))?) {
        let name = file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        let tile = !roots.nas_textures
            && file.parent() == Some(resolve(roots.tiles)?.as_path())
            && name.starts_with("tile-")
            && name.ends_with(".webp");
        if !tile {
            return Ok(None);
        }
    }
    if !inside(resolve(root)?) {
        return Ok(None);
    }
    Ok(Some((file, if path.starts_with("/fonts/files/") { LASTING } else { keep })))
}

/// What `urlsplit` makes of an address, as far as the rules of who may call and of signed links ask.
pub(crate) struct Address {
    netloc: String,
    pub(crate) path: String,
    pub(crate) query: String,
}

/// `urllib.parse.urlsplit`: an address it refuses is a `ValueError`.
pub(crate) fn split_url(url: &str) -> Result<Address> {
    let url: String = url.trim_start_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let mut rest = url.as_str();
    if let Some((scheme, after)) = rest.split_once(':')
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        rest = after;
    }
    let mut netloc = "";
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        (netloc, rest) = after.split_at_checked(end).ok_or(Fault::Value)?;
        match (netloc.contains('['), netloc.contains(']')) {
            (true, true) => bracketed(netloc)?,
            (false, false) => {}
            _ => return Err(Fault::Value),
        }
    }
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    // characters that would turn into a `/`, `?`, `#`, `@` or `:` once normalized
    if !netloc.is_ascii() {
        let bare: String = netloc.chars().filter(|c| !matches!(c, '@' | ':' | '#' | '?')).collect();
        let normal = text::normalize("NFKC", &bare).map_err(|_| Fault::Value)?;
        if normal != bare && normal.contains(['/', '?', '#', '@', ':']) {
            return Err(Fault::Value);
        }
    }
    Ok(Address { netloc: netloc.to_owned(), path: path.to_owned(), query: query.to_owned() })
}

/// What stands in brackets has to be an IPv6 address, or one of a version to come.
fn bracketed(netloc: &str) -> Result<()> {
    let host_and_port = netloc.rsplit('@').next().unwrap_or_default();
    let host = match host_and_port.split_once('[') {
        Some(("", inside)) => {
            let (host, port) = inside.split_once(']').unwrap_or((inside, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return Err(Fault::Value);
            }
            host
        }
        Some(_) => return Err(Fault::Value),
        None => host_and_port.split(':').next().unwrap_or_default(),
    };
    let sound = if let Some(later) = host.strip_prefix('v') {
        later
            .split_once('.')
            .is_some_and(|(version, rest)| !version.is_empty() && version.bytes().all(|b| b.is_ascii_hexdigit()) && !rest.is_empty())
    } else {
        access::address(host).is_some_and(|ip| ip.is_ipv6())
    };
    if sound { Ok(()) } else { Err(Fault::Value) }
}

/// `urlsplit(..).hostname`: nothing when there is none.
fn hostname(netloc: &str) -> Option<String> {
    let info = netloc.rsplit('@').next().unwrap_or_default();
    let host = match info.split_once('[') {
        Some((_, inside)) => inside.split(']').next(),
        None => info.split(':').next(),
    }
    .filter(|host| !host.is_empty())?;
    // the zone of a scoped IPv6 address keeps its letters as they are
    Some(match host.split_once('%') {
        Some((host, zone)) => format!("{}%{zone}", text::lower(host)),
        None => text::lower(host),
    })
}

/// Whether the server was called by an address. A name may be anybody's, who lets it lead here once his page is open
/// (DNS rebinding): to the browser that page and this server are then one.
pub fn by_address(host: &str) -> bool {
    split_url(&format!("//{host}")).ok().and_then(|url| hostname(&url.netloc)).is_some_and(|name| access::address(&name).is_some())
}

/// What the rules of who may call read of a request.
pub struct Call<'a> {
    /// The address the call comes from.
    pub peer: &'a str,
    pub host: &'a str,
    pub origin: Option<&'a str>,
    /// The request target, with its query.
    pub target: &'a str,
    /// Whether he has named the peer (`access`).
    pub trusted: bool,
    /// It brings what the named phone got with the page, or the token itself.
    pub has_pass: bool,
    pub has_token: bool,
}

/// This machine itself needs no token, and neither does the phone he has named when it calls the server by its address. A tunnel
/// or proxy that ends here gives itself away by the name it was called by, a foreign page in a browser by its Origin. Of a picture
/// it wants to show the browser does not say whose page that is, but keeps back the cookie of this one (SameSite). The gateway's
/// line is for this machine alone, and for no page at all.
pub fn welcome(call: &Call<'_>) -> Result<bool> {
    let path = split_url(call.target)?.path;
    let here = LOOPBACK.contains(&call.peer)
        && hostname(&split_url(&format!("//{}", call.host))?.netloc)
            .is_some_and(|name| LOOPBACK.contains(&name.as_str()) || name == "localhost");
    if matches!(path.as_str(), "/control" | "/casting") {
        return Ok(here && call.origin.is_none());
    }
    let named = call.trusted && by_address(call.host) && (matches!(path.as_str(), "/" | "/ws" | "/cast" | "/eyes") || call.has_pass);
    let own_page = match call.origin {
        Some(origin) => split_url(origin)?.netloc == call.host,
        None => true,
    };
    Ok(own_page && (here || named || call.has_token))
}
