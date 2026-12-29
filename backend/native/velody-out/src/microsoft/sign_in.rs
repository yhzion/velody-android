//! How he signs in, and how the tokens are renewed.

use super::{AWAY, App, Error, Inner, Microsoft, NO_APP, SIGNED_OUT, Scope, holds, is, pattern, shape};
use crate::net::{self, Decode, Headers, HttpReq, HttpValue, Method, OutError, ReadMode, Redirects, SecretString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::sync::{LazyLock, PoisonError};
use std::time::Duration;
use tokio::time::Instant;
use velody_logic::py::{
    num,
    re::{Flags, Re},
    text, value,
};
use velody_logic::sys;

pub(super) const LOGIN: &str = "https://login.microsoftonline.com";
/// What urllib calls itself; Microsoft has seen no other from here.
pub(super) const AGENT: &str = "Python-urllib/3.14";
/// Who he is, and that he stays signed in.
const ALWAYS: &str = "openid profile offline_access";
/// Where the page leads back to: the released app by its signature, as Entra asks for it.
const REDIRECT: &str = "msauth://io.github.yhzion.velody/kV2GU8xT7ZPyjzpLzuv8%2F%2B9mDoA%3D";

/// So long he has for the page, with a second factor to look for.
const SIGN_IN: Duration = Duration::from_secs(15 * 60);
/// A token is renewed so long before its end.
const EARLY_S: f64 = 120.0;
/// So long after a look nobody looks again by itself whether an administrator has approved.
const AGAIN_S: f64 = 60.0;
const TIMEOUT_S: f64 = 8.0;
const MOST_ANSWER: usize = 1 << 20;
/// That an administrator has to approve is told by a number (learn.microsoft.com/entra/identity-platform/reference-error-codes).
const ADMIN_CODES: [&str; 5] = ["65001", "90008", "90094", "90095", "900941"];
/// No refresh will help any more.
const OVER: [&str; 4] = ["invalid_grant", "interaction_required", "login_required", "consent_required"];

const EXPIRED: &str = "This sign-in expired or started on another phone. Select Connect again.";

/// `quote` with nothing safe beyond what it always is.
pub(super) const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'_').remove(b'.').remove(b'-').remove(b'~');

/// `urlencode(pairs, quote_via=quote, safe=...)`, what is safe being in `set`.
pub(super) fn query(pairs: &[(&str, &str)], set: &'static AsciiSet) -> String {
    let quoted = |word| utf8_percent_encode(word, set).to_string();
    pairs.iter().map(|(key, word)| format!("{}={}", quoted(key), quoted(word))).collect::<Vec<_>>().join("&")
}

/// The sign-in service has said no. `admin`: an administrator has to say yes first; `over`: he has to sign in again.
enum Refused {
    Denied { admin: bool, over: bool },
    Failed(Error),
}

/// What is to be kept of new tokens, and the `id_token` and the scopes they are for.
struct Tokens {
    access: String,
    until: f64,
    id_token: String,
    granted: Vec<String>,
    refresh: Option<String>,
}

impl Tokens {
    fn into_kept(self, kept: &mut Map<String, Value>) {
        kept.insert("access".into(), json!(self.access));
        kept.insert("until".into(), json!(self.until));
        kept.insert("granted".into(), json!(self.granted));
        if let Some(refresh) = self.refresh {
            kept.insert("refresh".into(), json!(refresh));
        }
    }
}

/// A sign-in that the page has not answered yet.
pub(super) struct Began {
    device: String,
    app: App,
    scope: String,
    verifier: SecretString,
    until: Instant,
}

fn denied(what: &str, error: &str, codes: impl IntoIterator<Item = String>) -> Refused {
    let written = !error.is_empty() && error.len() <= 40 && error.bytes().all(|c| c.is_ascii_lowercase() || c == b'_');
    let error = if written { error } else { "unknown" };
    let mut codes: Vec<String> = codes.into_iter().filter(|code| text::isdecimal(code)).collect();
    codes.sort_unstable();
    codes.dedup();
    tracing::warn!("{what}: {error} {}", codes.join(" "));
    let admin = error == "consent_required" || codes.iter().any(|code| ADMIN_CODES.contains(&code.as_str()));
    Refused::Denied { admin, over: OVER.contains(&error) }
}

fn no_token(why: &str) -> Refused {
    tracing::warn!("no token: {why}");
    Refused::Failed(Error::Trouble(AWAY))
}

/// Plain JSON, with or without a byte order mark, as `json.loads` takes bytes.
pub(super) fn json_of(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
}

/// What a refusal of the token service says. Its words go nowhere.
fn refusal(body: &str) -> Refused {
    let Ok(Value::Object(said)) = json_of(body.as_bytes()) else { return no_token("no JSON object") };
    let consent = said.get("suberror").filter(|word| word.as_str() == Some("consent_required"));
    let Some(error) = consent.or_else(|| said.get("error")) else { return no_token("no error is named") };
    let codes: Vec<String> = match said.get("error_codes").filter(|codes| value::truthy(codes)) {
        None => Vec::new(),
        Some(Value::Array(codes)) => codes.iter().map(value::str).collect(),
        Some(Value::String(codes)) => codes.chars().map(String::from).collect(),
        Some(Value::Object(codes)) => codes.keys().cloned().collect(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return no_token("no list of codes"),
    };
    denied("token", &value::str(error), codes)
}

/// Python's `int()` of what `expires_in` holds.
fn whole(said: &Value) -> Option<f64> {
    match said {
        Value::String(written) => num::int_of(written).ok().map(|n| n as f64),
        Value::Bool(_) | Value::Number(_) => value::number(said).map(f64::trunc),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn read_tokens(body: &[u8]) -> Option<Tokens> {
    let Value::Object(said) = json_of(body).ok()? else { return None };
    let said_or_nothing = |key: &str| value::said(&said, key);
    Some(Tokens {
        access: value::str(said.get("access_token")?),
        until: sys::wall_secs() + whole(said.get("expires_in")?)?,
        id_token: said_or_nothing("id_token"),
        granted: text::split(&said_or_nothing("scope")).iter().map(|scope| scope.rsplit('/').next().unwrap_or(scope).to_owned()).collect(),
        refresh: said.get("refresh_token").filter(|token| value::truthy(token)).map(value::str),
    })
}

impl Inner {
    async fn tokens(&self, app: &App, form: &[(&str, &str)]) -> Result<Tokens, Refused> {
        let body = std::iter::once(&("client_id", app.client.as_str()))
            .chain(form)
            .map(|(key, word)| format!("{}={}", text::quote_plus(key), text::quote_plus(word)))
            .collect::<Vec<_>>()
            .join("&");
        let mut headers = Headers::default();
        headers.set("Content-Type", "application/x-www-form-urlencoded");
        headers.set("User-Agent", AGENT);
        let request = HttpReq {
            url: format!("{LOGIN}/{}/oauth2/v2.0/token", app.tenant).into(),
            method: Method::Post,
            headers,
            body: Some(body.into_bytes()),
            timeout_s: TIMEOUT_S,
            max_bytes: Some(MOST_ANSWER),
            redirects: Redirects::None,
            read_mode: ReadMode::Bounded,
            decode: Decode::Raw,
            error_max: MOST_ANSWER,
            ..HttpReq::default()
        };
        match net::http(request).await {
            Ok(answer) => match answer.value {
                HttpValue::Raw(body) => read_tokens(&body).ok_or_else(|| no_token("an answer that cannot be read")),
                HttpValue::Json(_) | HttpValue::Text(_) => Err(no_token("raw bytes were asked for")),
            },
            Err(OutError::HttpStatus { status: 400 | 401 | 403, body, .. }) => Err(refusal(&body)),
            Err(OutError::HttpStatus { status, .. }) => Err(no_token(&format!("HTTP {status}"))),
            Err(why) => Err(no_token(why.kind())),
        }
    }

    /// New tokens, for as much of the scopes as is approved: Microsoft gives none at all when one of those asked for is not. Only
    /// under the lock.
    async fn renew(&self, app: &App, kept: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
        let refresh = kept.get("refresh").map(value::str).unwrap_or_default();
        let mut wanted = [&Scope::ALL[..], &[Scope::Calendar], &[Scope::Mail]].into_iter();
        loop {
            // At last for who he is alone.
            let asked = wanted.next().unwrap_or_default();
            let scope = std::iter::once(ALWAYS).chain(asked.iter().map(|scope| scope.right())).collect::<Vec<_>>().join(" ");
            let form = [("grant_type", "refresh_token"), ("refresh_token", refresh.as_str()), ("scope", scope.as_str())];
            let got = match self.tokens(app, &form).await {
                Ok(got) => got,
                Err(Refused::Denied { admin: true, .. }) if !asked.is_empty() => continue,
                Err(Refused::Denied { over: false, .. }) => return Err(Error::Trouble(AWAY)),
                Err(Refused::Denied { .. }) => {
                    self.end(app, kept).await?;
                    return Err(Error::Shut(SIGNED_OUT));
                }
                Err(Refused::Failed(why)) => return Err(why),
            };
            let granted: Vec<&str> = Scope::ALL
                .iter()
                .filter(|scope| got.granted.iter().any(|right| right == scope.right()))
                .map(|scope| scope.name())
                .collect();
            let mut renewed = kept.clone();
            got.into_kept(&mut renewed);
            renewed.insert("granted".into(), json!(granted));
            renewed.insert("looked".into(), json!(sys::wall_secs()));
            return self.keep(app, renewed).await;
        }
    }

    /// A token that is good now to read `scope`. `refused`: one that Graph has not taken, whatever its time.
    pub(super) async fn token(&self, scope: Scope, refused: &str) -> Result<SecretString, Error> {
        let _held = self.alone().await?;
        let mut kept = self.kept();
        if !is(&kept, "on") {
            return Err(Error::Shut(SIGNED_OUT));
        }
        let access = kept.get("access").ok_or_else(shape)?;
        let stale = access.as_str() == Some(refused) || {
            let until = kept.get("until").and_then(value::number).ok_or_else(shape)?;
            until - sys::wall_secs() < EARLY_S
        };
        if stale {
            let app = self.app().ok_or_else(shape)?;
            kept = self.renew(&app, &kept).await?;
        }
        if !holds(&kept, scope)? {
            return Err(Error::Shut(scope.unapproved()));
        }
        Ok(value::str(kept.get("access").ok_or_else(shape)?).into())
    }

    /// Graph does not take even a new one: he has been signed out there.
    pub(super) async fn is_over(&self, token: &str) -> Result<(), Error> {
        let _held = self.alone().await?;
        let kept = self.kept();
        if kept.get("access").and_then(Value::as_str) == Some(token) {
            let app = self.app().ok_or_else(shape)?;
            self.end(&app, &kept).await?;
        }
        Ok(())
    }

    /// `microsoft.<43 letters>` and 86 letters, as `secrets.token_urlsafe` makes them.
    fn random<const N: usize>(&self) -> Result<String, Error> {
        let mut bytes = [0_u8; N];
        if !(self.chance)(&mut bytes) {
            return Err(Error::Failed("there is no chance"));
        }
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }

    async fn finish(&self, device: &str, answer: &Map<String, Value>) -> Result<(), Error> {
        let state = value::said(answer, "state");
        let began = self.began.lock().unwrap_or_else(PoisonError::into_inner).remove(&state);
        let Some(began) =
            began.filter(|began| began.device == device && began.until >= Instant::now() && Some(&began.app) == self.app().as_ref())
        else {
            tracing::warn!("an answer to no sign-in of this phone");
            return Err(Error::NotSignedIn(EXPIRED));
        };
        let got = match answer.get("code").filter(|code| value::truthy(code)) {
            Some(code) => {
                let code = value::str(code);
                let form = [
                    ("grant_type", "authorization_code"),
                    ("code", code.as_str()),
                    ("redirect_uri", REDIRECT),
                    ("code_verifier", began.verifier.expose_secret()),
                    ("scope", began.scope.as_str()),
                ];
                self.tokens(&began.app, &form).await
            }
            None => {
                static CODE: LazyLock<Result<Re, velody_logic::py::re::ReError>> =
                    LazyLock::new(|| Re::new(r"AADSTS(\d{4,8})", Flags::EMPTY));
                let described = value::said(answer, "error_description");
                let found = pattern(&CODE)?.finditer(&described).map_err(|_why| shape())?;
                let codes = found.iter().filter_map(|found| found.group(1)).map(str::to_owned);
                Err(denied("authorize", &value::said(answer, "error"), codes))
            }
        };
        let got = match got {
            Ok(got) => got,
            Err(Refused::Denied { admin: true, .. }) => return Err(self.wants_admin(&began.app).await?),
            Err(Refused::Denied { .. }) => {
                return Err(Error::NotSignedIn(
                    "Could not complete sign-in. If Microsoft requested admin approval, contact your administrator.",
                ));
            }
            Err(Refused::Failed(_)) => return Err(Error::NotSignedIn("Could not reach Microsoft. Select Connect again in a moment.")),
        };
        let name = velody_logic::microsoft::name(&got.id_token);
        let _held = self.alone().await?;
        let mut kept = Map::new();
        got.into_kept(&mut kept);
        kept.insert("state".into(), json!("on"));
        kept.insert("account".into(), json!(name));
        kept.insert("granted".into(), json!([]));
        let kept = self.keep(&began.app, kept).await?;
        match self.renew(&began.app, &kept).await {
            // Then it is looked at again when something is to be read.
            Ok(_) | Err(Error::Trouble(_) | Error::Shut(_) | Error::NotSignedIn(_)) => {}
            Err(why @ Error::Failed(_)) => return Err(why),
        }
        tracing::info!("signed in");
        Ok(())
    }

    /// The page has said that an administrator has to approve: what he is told of it.
    async fn wants_admin(&self, app: &App) -> Result<Error, Error> {
        let _held = self.alone().await?;
        if !is(&self.kept(), "on") {
            let mut kept = Map::new();
            kept.insert("state".into(), json!("admin"));
            kept.insert("account".into(), json!(self.account()));
            kept.insert("granted".into(), json!([]));
            self.keep(app, kept).await?;
        }
        let works = is(&self.kept(), "on") && self.missing()?.is_empty();
        // Else the card says it.
        Ok(Error::NotSignedIn(if works {
            "This sign-in needs admin approval. The account that is already connected still works."
        } else {
            ""
        }))
    }

    async fn check(&self, again: bool) -> Result<(), Error> {
        let _held = self.alone().await?;
        let kept = self.kept();
        if self.missing()?.is_empty() {
            return Ok(());
        }
        if !again {
            let looked = kept.get("looked").map_or(Some(0.0), value::number).ok_or_else(shape)?;
            if sys::wall_secs() - looked <= AGAIN_S {
                return Ok(());
            }
        }
        let app = self.app().ok_or_else(shape)?;
        self.renew(&app, &kept).await.map(drop)
    }
}

impl Microsoft {
    /// The address of Microsoft's page for the phone on which he has pressed the button. What belongs to it stays here.
    pub fn begin(&self, device: &str) -> Result<String, Error> {
        let inner = &self.0;
        let app = inner.app().ok_or(Error::NotSignedIn(NO_APP))?;
        if device.is_empty() {
            return Err(Error::NotSignedIn("Could not identify this phone. Try again."));
        }
        let rights = if inner.missing()?.is_empty() { &[][..] } else { &Scope::ALL };
        let scope = std::iter::once(ALWAYS).chain(rights.iter().map(|scope| scope.right())).collect::<Vec<_>>().join(" ");
        let (mark, verifier) = (format!("microsoft.{}", inner.random::<32>()?), inner.random::<64>()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let asked = query(
            &[
                ("client_id", &app.client),
                ("response_type", "code"),
                ("redirect_uri", REDIRECT),
                ("response_mode", "query"),
                ("scope", &scope),
                ("state", &mark),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("prompt", "select_account"),
            ],
            PLAIN,
        );
        let url = format!("{LOGIN}/{}/oauth2/v2.0/authorize?{asked}", app.tenant);
        let now = Instant::now();
        let until = now.checked_add(SIGN_IN).ok_or_else(shape)?;
        let mut began = inner.began.lock().unwrap_or_else(PoisonError::into_inner);
        began.retain(|_, old| old.device != device && old.until >= now);
        began.insert(mark, Began { device: device.to_owned(), app, scope, verifier: verifier.into(), until });
        drop(began);
        Ok(url)
    }

    /// Whether the page is open for this phone.
    pub fn waits(&self, device: &str) -> bool {
        let now = Instant::now();
        self.0.began.lock().unwrap_or_else(PoisonError::into_inner).values().any(|began| began.device == device && began.until > now)
    }

    /// What the page has sent back to the phone. A `state` counts once, for a while, and only from the phone that began.
    pub async fn finish(&self, device: &str, answer: &Map<String, Value>) -> Result<(), Error> {
        let (device, answer) = (device.to_owned(), answer.clone());
        self.owned(|inner| async move { inner.finish(&device, &answer).await }).await
    }

    /// Whether an administrator has approved meanwhile what is missing. `again`: he asks, however short ago the last look was.
    pub async fn check(&self, again: bool) -> Result<(), Error> {
        match self.owned(|inner| async move { inner.check(again).await }).await {
            Err(Error::Trouble(_) | Error::Shut(_) | Error::NotSignedIn(_)) => Ok(()),
            done => done,
        }
    }

    /// Where an administrator of the company approves what is read with this app, once. Microsoft wants an address that is
    /// registered to lead back to: his browser cannot open the one there is, but by then it is done.
    pub fn admin_link(&self) -> String {
        let Some(app) = self.0.app() else { return String::new() };
        let scopes = Scope::ALL.iter().map(|scope| format!("{}/{}", super::graph::GRAPH, scope.right())).chain([ALWAYS.to_owned()]);
        let scopes = scopes.collect::<Vec<_>>().join(" ");
        let asked = query(&[("client_id", &app.client), ("scope", &scopes), ("redirect_uri", REDIRECT)], PLAIN);
        format!("{LOGIN}/{}/v2.0/adminconsent?{asked}", app.tenant)
    }
}
