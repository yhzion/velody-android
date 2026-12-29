//! A phone over adb, as `backend/remote_phone.py` asks it; what a step would touch is judged by `velody_logic::remote_phone`.

use crate::reach::{self, Error};
use crate::run::StdinSpec;
use std::fs::DirBuilder;
use std::io::Write as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{collections::HashMap, ffi::OsString};
use velody_logic::agent_reach::line;
use velody_logic::py::{
    re::{Flags, Re},
    text,
};
use velody_logic::remote_phone::{self as rules, Node, Step, Touches};
use velody_logic::sys;

/// So long a screen is given to change after a step, before it is read.
pub const SETTLE: Duration = Duration::from_millis(1500);
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Phones {
    adb: OsString,
}

fn unread() -> Error {
    Error::Refused("화면의 글을 읽지 못했다".to_owned())
}

fn logic(why: velody_logic::py::raised::Raised) -> Error {
    match why {
        velody_logic::py::raised::Raised::Ours(_, words) => Error::Refused(words),
        velody_logic::py::raised::Raised::Python(kind) => Error::Failed(kind),
        velody_logic::py::raised::Raised::Pattern(_) => Error::Failed("error"),
    }
}

fn node(found: roxmltree::Node<'_, '_>) -> Node {
    let said = |name| found.attribute(name).map(str::to_owned);
    Node {
        text: said("text"),
        content_desc: said("content-desc"),
        class: said("class"),
        resource_id: said("resource-id"),
        bounds: said("bounds"),
        clickable: said("clickable"),
        long_clickable: said("long-clickable"),
        password: said("password"),
        focused: said("focused"),
        package: said("package"),
        children: Vec::new(),
    }
}

/// The outermost `node` elements of `root`, itself one of them or not; those inside another are found through it. A phone says
/// how deep its screen is, so nothing here calls itself.
fn nodes(root: roxmltree::Node<'_, '_>) -> Vec<Node> {
    // every `node` element in the order of the document, each with the place of the one it is in
    let mut found: Vec<(Node, Option<usize>)> = Vec::new();
    let mut left = vec![(root, None)];
    while let Some((element, mut inside)) = left.pop() {
        if element.has_tag_name("node") {
            found.push((node(element), inside));
            inside = found.len().checked_sub(1);
        }
        left.extend(element.children().rev().filter(roxmltree::Node::is_element).map(|child| (child, inside)));
    }
    // from the last on, each goes into the one it is in, which stands before it
    let mut outer = Vec::new();
    while let Some((mut done, inside)) = found.pop() {
        done.children.reverse();
        match inside.and_then(|at| found.get_mut(at)) {
            Some((holder, _)) => holder.children.push(done),
            None => outer.push(done),
        }
    }
    outer.reverse();
    outer
}

impl Phones {
    pub fn new(adb: impl Into<OsString>) -> Self {
        Self { adb: adb.into() }
    }

    pub fn from_env() -> Self {
        Self::new(reach::program(Some("VELODY_ADB"), "adb", sys::home_dir().join("Android/Sdk/platform-tools/adb")))
    }

    async fn adb(&self, args: &[&str]) -> Result<Vec<u8>, Error> {
        let mut argv = vec![self.adb.clone()];
        argv.extend(args.iter().map(OsString::from));
        let done = reach::captured(argv, StdinSpec::Null, PATIENCE)
            .await
            .map_err(|why| Error::Refused(format!("폰에 닿지 않는다: {}", reach::child_failed(&why))))?;
        if !done.exit.ok() {
            let said = String::from_utf8_lossy(&reach::bytes(done.stderr)).into_owned();
            return Err(Error::Refused(format!("폰에 닿지 않는다: {}", line(&said, 200))));
        }
        Ok(reach::bytes(done.stdout))
    }

    /// `command` is read by the shell of the phone: nothing goes into it that has not been matched or quoted.
    async fn shell(&self, serial: &str, command: &str) -> Result<String, Error> {
        Ok(String::from_utf8_lossy(&self.adb(&["-s", serial, "shell", command]).await?).into_owned())
    }

    /// serial -> model of every phone that can be reached now.
    pub async fn connected(&self) -> Result<HashMap<String, String>, Error> {
        Ok(self.listed().await?.into_iter().collect())
    }

    /// The phones that can be reached now, each with its model, in the order `adb` names them.
    async fn listed(&self) -> Result<Vec<(String, String)>, Error> {
        let listed = self.adb(&["devices", "-l"]).await?;
        let listed = String::from_utf8_lossy(&listed);
        let rows = text::splitlines(&listed)
            .iter()
            .skip(1)
            .filter_map(|row| {
                let words = text::split(row);
                match words.as_slice() {
                    [serial, "device", rest @ ..] => {
                        let model = rest.iter().find_map(|word| word.strip_prefix("model:")).unwrap_or_default();
                        Some(((*serial).to_owned(), line(model, 60)))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        // as a `dict`: the place of the first, the model of the last
        let mut phones: Vec<(String, String)> = Vec::with_capacity(rows.len());
        for (serial, model) in rows {
            match phones.iter_mut().find(|(known, _)| *known == serial) {
                Some(phone) => phone.1 = model,
                None => phones.push((serial, model)),
            }
        }
        Ok(phones)
    }

    /// The phones that can be reached, told to the job.
    pub async fn devices(&self) -> Result<String, Error> {
        let lines: Vec<String> = self.listed().await?.into_iter().map(|(serial, model)| format!("{serial}  {model}")).collect();
        Ok(if lines.is_empty() {
            "연결된 폰이 없다. 무선 디버깅 주소(ip:port)를 알면 device에 넣는다".to_owned()
        } else {
            lines.join("\n")
        })
    }

    /// Whether he has let every job at this phone beforehand.
    pub async fn standing(&self, serial: &str) -> Result<bool, Error> {
        // the phones are asked only for an address or a cable that may stand, whatever model they then say
        if !rules::standing(serial, Some("VELVET")) {
            return Ok(false);
        }
        let phones = self.connected().await?;
        Ok(rules::standing(serial, phones.get(serial).map(String::as_str)))
    }

    /// The apps of the phone by their names.
    pub async fn apps(&self, serial: &str) -> Result<String, Error> {
        let listed = self.shell(serial, "pm list packages").await?;
        let mut apps: Vec<&str> = Vec::new();
        let rows = text::splitlines(&listed);
        apps.extend(rows.iter().filter_map(|row| row.strip_prefix("package:")).map(text::strip));
        apps.sort_unstable();
        Ok(apps.join("\n"))
    }

    /// The screen in words, each with the point to tap it. With `picture`, or when it has no words, a picture of it is laid
    /// into `pictures`.
    pub async fn view(&self, serial: &str, pictures: &Path, mut picture: bool) -> Result<String, Error> {
        let mut rows = Vec::new();
        match self.screen(serial).await {
            Err(Error::Refused(why)) => {
                rows.push(why);
                picture = true;
            }
            Err(why) => return Err(why),
            Ok(screen) => {
                let nodes = rules::walk(&screen);
                let said = |of: Option<&Option<String>>| of.map_or_else(String::new, |of| of.clone().unwrap_or_else(|| "None".to_owned()));
                let package = nodes.first().and_then(|(node, _)| node.package.as_deref()).unwrap_or_default();
                rows.push(format!("앱 {}, 화면 {}", line(package, 60), said(nodes.first().map(|(node, _)| &node.bounds))));
                for (at, &(node, end)) in nodes.iter().enumerate() {
                    let hidden = node.password.as_deref() == Some("true");
                    let words: Vec<&str> = if hidden { Vec::new() } else { rules::words(node).collect() };
                    let silent = nodes.iter().take(end).skip(at).all(|(inner, _)| rules::words(inner).next().is_none());
                    if words.is_empty() && !rules::field(node) && !(rules::touched(node) && silent) {
                        continue;
                    }
                    let (left, top, right, bottom) = rules::rect(node).map_err(logic)?;
                    let marks = if rules::field(node) {
                        " (입력칸)"
                    } else if rules::touched(node) {
                        " (누를 수 있음)"
                    } else {
                        ""
                    };
                    let shown = Some(line(&words.join(" · "), 200)).filter(|shown| !shown.is_empty());
                    rows.push(format!(
                        "[{},{}] {}{marks}",
                        left.saturating_add(right).div_euclid(2),
                        top.saturating_add(bottom).div_euclid(2),
                        shown.as_deref().unwrap_or("(이름 없음)")
                    ));
                }
            }
        }
        let shown = rules::shown(&rows).map_err(logic)?.join("\n");
        let mut told = text::slice_chars(&shown, None, Some(12_000));
        if !picture {
            return Ok(told);
        }
        let png = self.adb(&["-s", serial, "exec-out", "screencap -p"]).await?;
        // a folding phone may warn of its two screens before it
        let Some(start) = png.windows(4).position(|at| at == b"\x89PNG") else {
            told.push_str("\n화면의 사진은 찍지 못했다");
            return Ok(told);
        };
        let io = |why: std::io::Error| Error::Failed(crate::acts::files::exception(&why));
        DirBuilder::new().recursive(true).mode(0o700).create(pictures).map_err(io)?;
        #[expect(clippy::disallowed_methods, reason = "`time.time_ns()`: the wall clock names the picture, as in Python")]
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        let name = format!("screen-{now}.png");
        std::fs::File::create(pictures.join(&name))
            .and_then(|mut file| file.write_all(png.get(start..).unwrap_or_default()))
            .map_err(io)?;
        told.push_str(&format!("\n화면의 사진: /in/phone/{name}"));
        Ok(told)
    }

    pub async fn reach(&self, serial: &str) -> Result<(), Error> {
        if self.connected().await?.contains_key(serial) {
            return Ok(());
        }
        if serial.contains(':') {
            self.adb(&["connect", serial]).await?; // wireless debugging
        }
        if !self.connected().await?.contains_key(serial) {
            return Err(Error::Refused("그 폰은 연결돼 있지 않다. 폰의 무선 디버깅이 켜져 있는지 보스에게 말한다".to_owned()));
        }
        Ok(())
    }

    /// The `node` elements of what stands on the screen.
    async fn screen(&self, serial: &str) -> Result<Vec<Node>, Error> {
        const END: &[u8] = b"</hierarchy>";
        let out = self.adb(&["-s", serial, "exec-out", "uiautomator dump /dev/tty"]).await?;
        let start = out.windows(5).position(|at| at == b"<?xml").ok_or_else(unread)?;
        let end = out.windows(END.len()).rposition(|at| at == END).ok_or_else(unread)?;
        let written = out.get(start..end.saturating_add(END.len())).and_then(|xml| std::str::from_utf8(xml).ok()).ok_or_else(unread)?;
        let parsed = roxmltree::Document::parse(written).map_err(|_why| unread())?;
        Ok(nodes(parsed.root_element()))
    }

    /// What a step would touch. A screen that cannot be read is asked about, but for a swipe, which needs its size.
    pub async fn judge(&self, serial: &str, one: &Step) -> Result<Touches, Error> {
        if !matches!(one, Step::Tap { .. } | Step::Scroll { .. } | Step::Text { .. }) {
            return rules::judge(None, one).map_err(logic);
        }
        match self.screen(serial).await {
            Ok(screen) => rules::judge(Some(&screen), one).map_err(logic),
            Err(why @ Error::Refused(_)) if matches!(one, Step::Scroll { .. }) => Err(why),
            Err(Error::Refused(_)) => rules::judge(None, one).map_err(logic),
            Err(why) => Err(why),
        }
    }

    pub async fn perform(&self, serial: &str, one: &Step) -> Result<(), Error> {
        let said = |value: &serde_json::Value| value.as_str().map(str::to_owned).ok_or(Error::Failed("TypeError"));
        match one {
            Step::Open { package } => {
                let found = self
                    .shell(serial, &format!("cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER {package}"))
                    .await?;
                let activity = Re::new(r"[\w.]+/[\w.$]+", Flags::EMPTY).map_err(|_why| Error::Failed("error"))?;
                let last = text::split(&found).last().copied();
                let fits = match last {
                    Some(last) => activity.fullmatch(last).map_err(|_why| Error::Failed("error"))?.map(|_| last),
                    None => None,
                };
                let Some(last) = fits else {
                    return Err(Error::Refused("그 이름의 앱이 없다. do: apps로 이름을 본다".to_owned()));
                };
                self.shell(serial, &format!("am start -n {}", text::shell_quote(last))).await?;
            }
            Step::Tap { x, y } => {
                self.shell(serial, &format!("input tap {x} {y}")).await?;
            }
            Step::Scroll { direction } => {
                let screen = self.screen(serial).await?;
                let (left, top, right, bottom) = screen.first().map(rules::rect).transpose().map_err(logic)?.unwrap_or_default();
                let height = bottom.saturating_sub(top);
                let part = |tenths: i128| top.saturating_add(height.saturating_mul(tenths).div_euclid(10));
                let (x, low, high) = (left.saturating_add(right).div_euclid(2), part(7), part(3));
                let (from, to) = if direction.as_str() == Some("down") { (low, high) } else { (high, low) };
                self.shell(serial, &format!("input swipe {x} {from} {x} {to} 300")).await?;
            }
            Step::Key { key } => {
                let code = match said(key)?.as_str() {
                    "back" => "KEYCODE_BACK",
                    "home" => "KEYCODE_HOME",
                    "recents" => "KEYCODE_APP_SWITCH",
                    "wake" => "KEYCODE_WAKEUP", // none that sends, calls or hangs up
                    _ => return Err(Error::Failed("KeyError")),
                };
                self.shell(serial, &format!("input keyevent {code}")).await?;
            }
            Step::Text { text: words } => {
                let words = said(words)?.replace(' ', "%s");
                self.shell(serial, &format!("input text {}", text::shell_quote(&words))).await?;
            }
            Step::Look | Step::Apps => {}
        }
        Ok(())
    }
}
