mod media;

use crate::{
    blocking,
    config::Config,
    files, gate, hooks,
    http::{self, Answer, Call, Head},
    locate::{self, Found},
    loop_thread::ToLoop,
    ofm, signed, tiles, websocket,
};
use hyper::header::{CACHE_CONTROL, CONTENT_LENGTH, LOCATION, UPGRADE};
use hyper::http::{Extensions, StatusCode};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};

static FILE_IO: Semaphore = Semaphore::const_new(48);

pub(crate) async fn answer(config: Arc<Config>, to_loop: mpsc::Sender<ToLoop>, call: Arc<Call>, extensions: Extensions) -> Answer {
    // Like the reference handshake hook, a failed operation doesn't leak the request or error.
    match route(config, to_loop, call, extensions, media::stage).await {
        Ok(answer) => Ok(answer),
        Err(_) => http::internal(),
    }
}

async fn route<'a>(
    config: Arc<Config>,
    to_loop: mpsc::Sender<ToLoop>,
    call: Arc<Call>,
    extensions: Extensions,
    library: impl FnOnce() -> media::Library<'a>,
) -> Answer {
    let url = gate::Url::split(&call.target);
    let path = url.path;
    if path.starts_with(signed::PREFIX) {
        if call.headers.contains_key(UPGRADE) {
            return http::forbidden();
        }
        let Some(file) = podcast(&config, &call).await? else {
            return http::forbidden();
        };
        return send(config, call, Found::file(file, "no-store"), true, None).await;
    }
    match gate::welcome(&config, &call, path).await {
        Ok(true) => {}
        Ok(false) => return media::denied(path, http::forbidden()),
        Err(()) => return media::denied(path, http::internal()),
    }
    if path == b"/"
        && let Some(location) = hooks::beside_the_phone(&to_loop, url.query).await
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
        return websocket::admit(&call, extensions, socket, to_loop);
    }
    if path == b"/casting" {
        return http::text(StatusCode::OK, if hooks::casting(&to_loop).await { "{\"casting\": true}\n" } else { "{\"casting\": false}\n" });
    }
    if let Some(map) = path.strip_prefix(b"/ofm/") {
        return ofm::answer(map, files::accepts_gzip(&call)?).await;
    }
    // http::read_head rejects every method but GET before it constructs a Call.
    let library = library();
    if let Some(answer) = library.answer(path, &call.target).await {
        return answer;
    }
    let found = if path == b"/cover" {
        let Some(file) = hooks::cover(&to_loop, url.query).await else {
            return http::missing();
        };
        Some(Found::file(file, "private, max-age=3600"))
    } else if config.nas.is_some() && path.starts_with(b"/media/tiles/") {
        locate::nas_tile(&config, path)
    } else {
        let config = Arc::clone(&config);
        let call = Arc::clone(&call);
        blocking(&FILE_IO, move || locate::locate(&config, gate::Url::split(&call.target).path))
            .map_err(io::Error::other)?
            .await
            .map_err(io::Error::other)??
    };
    let Some(found) = found else {
        return http::forbidden();
    };
    // A local symlink or a normalized path must not recover a shadow under a different URL.
    if library.reserved(&found.path) {
        return media::no_store(http::forbidden());
    }
    let mounted = if found.tile {
        let mut tile = tiles::read(Arc::clone(&config), found.path.clone()).await;
        if matches!(tile, Err(tiles::Error::Missing))
            && let Some(job) = hooks::painting(&to_loop, &found.path).await
        {
            if !hooks::being_made(&config, &to_loop, &found.path, job, true, 8.0).await {
                return unavailable();
            }
            tile = tiles::read(Arc::clone(&config), found.path.clone()).await;
        }
        let (stat, body) = match tile {
            Ok(tile) => tile,
            Err(tiles::Error::Missing) => return http::missing(),
            // Python's `TimeoutError` is an `OSError`.
            Err(tiles::Error::Storage | tiles::Error::Timeout) => return unavailable(),
        };
        Some(files::Source { stat, body })
    } else {
        if found.may_be_made
            && let Some(job) = hooks::painting(&to_loop, &found.path).await
        {
            // Only a shared tile is given up on, and this is none.
            hooks::being_made(&config, &to_loop, &found.path, job, found.shared, 200.0).await;
        }
        None
    };
    send(config, call, found, false, mounted).await
}

async fn send(config: Arc<Config>, call: Arc<Call>, found: Found, episode: bool, mounted: Option<files::Source>) -> Answer {
    blocking(&FILE_IO, move || files::response(&config, &call, found, episode, mounted))
        .map_err(io::Error::other)?
        .await
        .map_err(io::Error::other)?
}

async fn podcast(config: &Arc<Config>, call: &Arc<Call>) -> io::Result<Option<PathBuf>> {
    let config = Arc::clone(config);
    let call = Arc::clone(call);
    gate::on_secrets(move || {
        Ok(signed::authorized_file(&config, &call.target).filter(|file| !fs::symlink_metadata(file).is_ok_and(|stat| stat.is_symlink())))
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

fn unavailable() -> Answer {
    http::text(StatusCode::SERVICE_UNAVAILABLE, "surface storage unavailable\n")
}
