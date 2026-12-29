//! `Studio`: a browser without a window that photographs models exactly as the phone will draw them. It starts in about a
//! second and stays; its group of processes is ended and its folder removed when it fails or the finder goes.

use super::kit::{Places, Wrong, blocking, raised, write};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use velody_logic::finder as rules;
use velody_logic::py::{num, value};
use velody_out::net::{self, HttpReq, WsClient, WsMessage, WsReq};
use velody_out::run::{CommandSpec, DetachedChild, DetachedOut, DetachedSpec, OutError, ResolveSpec, resolve, spawn_detached};

/// The page, with `VENDOR` where its libraries are.
const PAGE: &str = include_str!("studio.html");
/// The browser has so long to say where it listens and to have its page ready.
const OPENING: Duration = Duration::from_secs(15);
/// The page answers each step within so long.
const ANSWER: Duration = Duration::from_secs(20);

struct Browser {
    /// Dropping it kills its whole group, helpers that would go on writing into the folder included.
    child: DetachedChild,
    home: PathBuf,
}

#[derive(Default)]
pub(crate) struct Studio {
    browser: Option<Browser>,
    link: Option<WsClient>,
    n: u64,
}

fn browser_error(words: impl Into<String>) -> Wrong {
    Wrong::Browser(words.into())
}

impl Studio {
    pub(crate) async fn close(&mut self) {
        if let Some(browser) = self.browser.take() {
            if let Err(why) = browser.child.close().await {
                velody_logic::sys::report(format_args!("finder: the studio's browser did not end: {why}"));
            }
            let home = browser.home;
            for _ in 0..20 {
                let folder = home.clone();
                let gone = blocking(move || {
                    let _removed = std::fs::remove_dir_all(&folder);
                    Ok(!folder.exists())
                });
                if gone.await.unwrap_or(false) {
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
        }
        if let Some(link) = self.link.take()
            && let Err(why) = link.close().await
        {
            velody_logic::sys::report(format_args!("finder: the studio's line did not close: {why}"));
        }
    }

    /// Gives a running studio, starting one when there is none or it has ended.
    pub(crate) async fn open(&mut self, places: &Places) -> Result<(), Wrong> {
        if self.browser.as_ref().is_some_and(|browser| !browser.child.has_exited()) {
            return Ok(());
        }
        self.close().await;
        let opened = self.start(places).await;
        if opened.is_err() {
            self.close().await;
        }
        opened
    }

    async fn start(&mut self, places: &Places) -> Result<(), Wrong> {
        let page = places.house.join("studio.html");
        write(&page, PAGE.replace("VENDOR", &file_uri(&places.vendor)).as_bytes())?;
        // As there, it is removed only when a browser was started: a program that is not found leaves it behind.
        let private = std::fs::Permissions::from_mode(0o700);
        let home = tempfile::Builder::new().prefix("velody-studio-").permissions(private).tempdir()?.keep();
        let program = resolve(&ResolveSpec {
            names: vec!["velody-chrome".to_owned()],
            home_glob: Some(".cache/ms-playwright/chromium-*/chrome-linux64/chrome".to_owned()),
            ..ResolveSpec::default()
        })
        .map_err(|why| Wrong::Program(why.to_string()))?
        .ok_or_else(|| raised("ValueError"))?;
        let mut argv: Vec<OsString> = vec![program.into()];
        argv.extend(["--headless=new", "--remote-debugging-port=0"].map(OsString::from));
        let mut data = OsString::from("--user-data-dir=");
        data.push(&home);
        argv.push(data);
        let flags = [
            "--no-first-run",
            "--use-angle=gl-egl",
            "--ignore-gpu-blocklist",
            "--enable-gpu-rasterization",
            "--allow-file-access-from-files",
        ];
        argv.extend(flags.map(OsString::from));
        argv.push(file_uri(&page).into());
        let port = home.join("DevToolsActivePort");
        let began = Instant::now();
        let spec = DetachedSpec::Daemon {
            command: CommandSpec { argv, ..CommandSpec::default() },
            ready_file: Some(port.clone()),
            ready_timeout: OPENING,
        };
        let started = spawn_detached(&spec).await.map_err(|why| {
            let _removed = std::fs::remove_dir_all(&home);
            // `TimeoutError("studio")`
            if matches!(why.kind(), OutError::Timeout { .. }) { Wrong::Late } else { Wrong::Program(why.to_string()) }
        })?;
        let child = match started {
            DetachedOut::Daemon(child) => child,
            DetachedOut::Unit { .. } | DetachedOut::Broom(_) => return Err(Wrong::Gone),
        };
        self.browser = Some(Browser { child, home });
        let said = std::fs::read_to_string(&port)?;
        let port = said.split_whitespace().next().ok_or_else(|| raised("IndexError"))?;
        let request = HttpReq { url: format!("http://127.0.0.1:{port}/json").into(), timeout_s: 5.0, ..HttpReq::default() };
        let net::HttpValue::Json(tabs) = net::http(request).await?.value else { return Err(raised("JSONDecodeError")) };
        for tab in rules::iterate(&tabs)? {
            if rules::item(&tab, "type")?.as_str() == Some("page") {
                let url = rules::need_str(rules::item(&tab, "webSocketDebuggerUrl")?)?.into();
                let request =
                    WsReq { url, open_timeout_s: 10.0, ping_interval_s: Some(20.0), close_timeout_s: 1.0, max_size: None, use_proxy: true };
                self.link = Some(net::ws_connect(request).await?);
            }
        }
        while !value::truthy(&self.run("window.ready === true").await?) {
            if began.elapsed() > OPENING {
                return Err(Wrong::Late);
            }
            sleep(Duration::from_millis(30)).await;
        }
        Ok(())
    }

    /// Sends one message and waits for its answer; a line that fails ends the browser, and the next model gets a fresh one.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Wrong> {
        self.n = self.n.saturating_add(1);
        let mut said = match self.exchange(method, params).await {
            Ok(said) => said,
            Err(why) => {
                self.close().await;
                return Err(why);
            }
        };
        if let Some(error) = said.get("error") {
            return Err(browser_error(value::str(rules::item(error, "message")?)));
        }
        said.get_mut("result").map(Value::take).ok_or_else(|| raised("KeyError"))
    }

    async fn exchange(&mut self, method: &str, params: Value) -> Result<rules::Object, Wrong> {
        let message = json!({"id": self.n, "method": method, "params": params});
        // A model is megabytes of it: written out beside the loop.
        let message = blocking(move || Ok(num::json_dumps(&message, true, false, false))).await?;
        let link = self.link.as_mut().ok_or_else(|| raised("AttributeError"))?;
        // `ConnectionClosed` is no `OSError`
        link.send(WsMessage::Text(message)).await.map_err(|why| browser_error(why.to_string()))?;
        let n = self.n as f64;
        loop {
            let heard = timeout(ANSWER, link.recv()).await.map_err(|_late| Wrong::Late)?.map_err(|why| browser_error(why.to_string()))?;
            let said: Value = match heard.ok_or_else(|| browser_error("the studio closed its line"))? {
                WsMessage::Text(text) => serde_json::from_str(&text)?,
                WsMessage::Binary(bytes) => serde_json::from_slice(&bytes)?,
            };
            let Value::Object(said) = said else { return Err(raised("AttributeError")) };
            if said.get("id").and_then(value::number) == Some(n) {
                return Ok(said);
            }
        }
    }

    /// The value of a script of the page.
    pub(crate) async fn run(&mut self, script: &str) -> Result<Value, Wrong> {
        let params = json!({"expression": script, "awaitPromise": true, "returnByValue": true});
        let said = self.call("Runtime.evaluate", params).await?;
        if let Some(details) = said.get("exceptionDetails") {
            let exception = details.as_object().ok_or_else(|| raised("AttributeError"))?.get("exception");
            let words = match exception {
                Some(exception) => {
                    let exception = exception.as_object().ok_or_else(|| raised("AttributeError"))?;
                    exception.get("description").map_or_else(|| "page".to_owned(), value::str)
                }
                None => "page".to_owned(),
            };
            return Err(browser_error(words.chars().take(200).collect::<String>()));
        }
        let result = said.as_object().and_then(|said| said.get("result")).ok_or_else(|| raised("KeyError"))?;
        let result = result.as_object().ok_or_else(|| raised("AttributeError"))?;
        Ok(result.get("value").cloned().unwrap_or(Value::Null))
    }

    /// Takes a model onto the page.
    pub(crate) async fn take(&mut self, glb: Arc<Vec<u8>>) -> Result<Value, Wrong> {
        let script = blocking(move || Ok(format!("take('{}')", STANDARD.encode(glb.as_slice())))).await?;
        self.run(&script).await
    }

    /// A PNG of the model turned by `side`, seen from `yaw` and `pitch`, `px` wide.
    pub(crate) async fn shot(&mut self, side: &str, yaw: &str, pitch: &str, px: u32) -> Result<Vec<u8>, Wrong> {
        let said = self.run(&format!("show({side},{yaw},{pitch},{px})")).await?;
        // `b64decode` passes over what is no letter of it.
        let clean: Vec<u8> = rules::need_str(&said)?.bytes().filter(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b)).collect();
        STANDARD.decode(clean).map_err(|_wrong| raised("binascii.Error"))
    }
}

/// `Path.as_uri()`.
fn file_uri(path: &Path) -> String {
    format!("file://{}", rules::quote(&path.to_string_lossy(), "/"))
}
