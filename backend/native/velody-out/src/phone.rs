//! A phone over adb, as `backend/remote_phone.py` asks it; what a step would touch is judged by `velody_logic::remote_phone`.

use crate::reach::{self, Error};
use crate::run::StdinSpec;
use std::{collections::HashMap, ffi::OsString, time::Duration};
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
        children: nodes(found),
    }
}

/// The `node` elements right inside `of`; those inside another element are found through it.
fn nodes(of: roxmltree::Node<'_, '_>) -> Vec<Node> {
    let mut found = Vec::new();
    for child in of.children().filter(roxmltree::Node::is_element) {
        if child.has_tag_name("node") {
            found.push(node(child));
        } else {
            found.append(&mut nodes(child));
        }
    }
    found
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
        let listed = self.adb(&["devices", "-l"]).await?;
        let listed = String::from_utf8_lossy(&listed);
        Ok(text::splitlines(&listed)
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
            .collect())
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
        let root = parsed.root_element();
        Ok(if root.has_tag_name("node") { vec![node(root)] } else { nodes(root) })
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
