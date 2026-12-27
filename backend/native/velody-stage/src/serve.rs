use crate::{
    Settings, blocking, files, gate,
    http::{self, Answer, Call, Head},
    locate::{self, Found},
    ofm, signed, tiles, websocket,
};
use hyper::header::{CACHE_CONTROL, CONTENT_LENGTH, LOCATION, UPGRADE};
use hyper::http::{Extensions, StatusCode};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::sleep;

static FILE_IO: Semaphore = Semaphore::const_new(48);

pub(crate) async fn answer(settings: Arc<Settings>, call: Arc<Call>, extensions: Extensions) -> Answer {
    // Like the reference handshake hook, a failed operation doesn't leak the request or error.
    match route(settings, call, extensions).await {
        Ok(answer) => Ok(answer),
        Err(_) => http::internal(),
    }
}

async fn route(settings: Arc<Settings>, call: Arc<Call>, extensions: Extensions) -> Answer {
    let url = gate::Url::split(&call.target);
    let path = url.path;
    if path.starts_with(signed::PREFIX) {
        if call.headers.contains_key(UPGRADE) {
            return http::forbidden();
        }
        let Some(file) = podcast(&settings, &call).await? else {
            return http::forbidden();
        };
        return send(settings, call, Found::file(file, "no-store"), true, None).await;
    }
    if !gate::welcome(&settings, &call, path).await.map_err(|()| io::Error::other("invalid access headers"))? {
        return http::forbidden();
    }
    if path == b"/"
        && let Some(location) = beside_the_phone(url.query)
    {
        return redirect(&location);
    }
    let socket = match path {
        b"/cast" => Some(websocket::Kind::Cast),
        b"/eyes" => Some(websocket::Kind::Eyes),
        b"/control" => Some(websocket::Kind::Control),
        b"/ws" => Some(websocket::Kind::page(url.query)),
        _ => None,
    };
    if let Some(socket) = socket {
        return websocket::admit(&call, extensions, socket);
    }
    if path == b"/casting" {
        return http::text(StatusCode::OK, if casting() { "{\"casting\": true}\n" } else { "{\"casting\": false}\n" });
    }
    if let Some(map) = path.strip_prefix(b"/ofm/") {
        return ofm::answer(map, files::accepts_gzip(&call)?).await;
    }
    let found = if path == b"/cover" {
        let Some(file) = cover(url.query) else {
            return http::missing();
        };
        Some(Found::file(file, "private, max-age=3600"))
    } else if settings.nas.is_some() && path.starts_with(b"/media/tiles/") {
        locate::nas_tile(&settings, path)
    } else {
        let settings = Arc::clone(&settings);
        let call = Arc::clone(&call);
        blocking(&FILE_IO, move || locate::locate(&settings, gate::Url::split(&call.target).path))
            .map_err(io::Error::other)?
            .await
            .map_err(io::Error::other)??
    };
    let Some(found) = found else {
        return http::forbidden();
    };
    let mounted = if found.tile {
        let result = tiles::read(Arc::clone(&settings), found.path.clone()).await;
        let (stat, body) = match result {
            Ok(tile) => tile,
            Err(tiles::Error::Missing) if painting(&found.path) => {
                sleep(Duration::from_secs(8)).await;
                return unavailable();
            }
            Err(tiles::Error::Missing) => return http::missing(),
            Err(tiles::Error::Storage) => return unavailable(),
            Err(tiles::Error::Timeout) => return http::internal(),
        };
        Some(files::Source { stat, body })
    } else {
        if found.may_be_made && painting(&found.path) {
            sleep(Duration::from_secs(200)).await;
        }
        None
    };
    send(settings, call, found, false, mounted).await
}

async fn send(settings: Arc<Settings>, call: Arc<Call>, found: Found, episode: bool, mounted: Option<files::Source>) -> Answer {
    blocking(&FILE_IO, move || files::response(&settings, &call, found, episode, mounted))
        .map_err(io::Error::other)?
        .await
        .map_err(io::Error::other)?
}

async fn podcast(settings: &Arc<Settings>, call: &Arc<Call>) -> io::Result<Option<PathBuf>> {
    let settings = Arc::clone(settings);
    let call = Arc::clone(call);
    gate::on_secrets(move || {
        Ok(signed::authorized_file(&settings, &gate::Url::split(&call.target))
            .filter(|file| !fs::symlink_metadata(file).is_ok_and(|stat| stat.is_symlink())))
    })
    .await
}

fn redirect(location: &str) -> Answer {
    let mut head = Head::new(StatusCode::FOUND);
    head.field(LOCATION, location)?;
    head.static_field(CACHE_CONTROL, "no-store");
    head.static_field(CONTENT_LENGTH, "0");
    head.finish(http::full(hyper::body::Bytes::new()))
}

#[cfg_attr(not(feature = "test-hooks"), allow(unused_variables, reason = "which app is shown comes with the live half of the stage"))]
fn beside_the_phone(query: &[u8]) -> Option<String> {
    #[cfg(feature = "test-hooks")]
    {
        let device = gate::first(query, "device")?;
        if !crate::test_hooks::apps(&device) || gate::first(query, "app").is_some() {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = form_urlencoded::Serializer::new(String::new());
        let mut watch = false;
        for (key, value) in gate::query(query) {
            if key == "device" || !seen.insert(key.clone()) {
                continue;
            }
            if key == "watch" {
                watch = true;
                out.append_pair("watch", &device);
            } else {
                out.append_pair(&key, &value);
            }
        }
        if !watch {
            out.append_pair("watch", &device);
        }
        // urllib.quote_plus escapes '*' and preserves '~'.
        Some(format!("/?{}", out.finish().replace('*', "%2A").replace("%7E", "~")))
    }
    #[cfg(not(feature = "test-hooks"))]
    None
}

fn casting() -> bool {
    #[cfg(feature = "test-hooks")]
    {
        crate::test_hooks::casting()
    }
    #[cfg(not(feature = "test-hooks"))]
    false
}

fn cover(_query: &[u8]) -> Option<PathBuf> {
    #[cfg(feature = "test-hooks")]
    {
        crate::test_hooks::cover(&gate::first(_query, "title")?, &gate::first(_query, "artist")?)
    }
    #[cfg(not(feature = "test-hooks"))]
    None
}

fn painting(_path: &Path) -> bool {
    #[cfg(feature = "test-hooks")]
    {
        _path.file_name().and_then(|name| name.to_str()).is_some_and(crate::test_hooks::painting)
    }
    #[cfg(not(feature = "test-hooks"))]
    false
}

fn unavailable() -> Answer {
    http::text(StatusCode::SERVICE_UNAVAILABLE, "surface storage unavailable\n")
}
