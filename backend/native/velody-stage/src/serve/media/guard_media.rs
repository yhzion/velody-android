use super::*;
use crate::{config::Config, http::Call, serve::route};
use futures_util::FutureExt;
use http_body_util::BodyExt;
use hyper::header::{CONTENT_RANGE, COOKIE, HOST, HeaderMap, ORIGIN};
use hyper::http::{Extensions, Response};
use std::fs::{self, File};
use std::net::IpAddr;
use std::os::fd::AsRawFd;
use std::os::unix::fs::symlink;
use std::sync::{Arc, mpsc::sync_channel};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::time::{self, timeout};

const GLB: &[u8] = b"binary of the object";
const PNG: &[u8] = b"poster pixels";
const ASSET: &str = "Test_Cup-01";
const LEGACY: &str = "3d-001122334455";
const SOURCE: &str = "//fixture/assets";
const SECRET: &[u8] = b"not for a response";
const LOCAL: &[u8] = b"legacy or local shadow";

fn member(bytes: &[u8]) -> Member {
    Member { bytes: bytes.len(), sha256: mac::sha256_hex(bytes) }
}

fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    sys::replace_file(path, 0o600, bytes)
}

struct Site {
    _home: TempDir,
    config: Arc<Config>,
    catalog: Catalog,
    table: PathBuf,
    row: String,
    key: String,
}

impl Site {
    fn new() -> io::Result<Self> {
        let home = tempfile::tempdir()?;
        let here = home.path();
        let mut config = Config::at(here)?;
        config.trusted.clear();
        config.web = here.join("web");
        config.data = here.join("data");
        config.materials = config.data.join("materials");
        config.tiles = config.data.join("tiles");
        config.nas = None;
        put(&config.token, b"test-token")?;
        put(&config.web.join("index.html"), b"<html>page</html>")?;
        put(&config.tiles.join("tile-local.webp"), b"local tile")?;
        let model = Model { asset: ASSET.to_owned(), glb: member(GLB), png: member(PNG) };
        let key = model.stem();
        let mount = here.join("share");
        let catalog = simready::fixture(mount.join("models/generation"), mount, SOURCE.to_owned(), model);
        for (suffix, bytes) in [("glb", GLB), ("png", PNG)] {
            put(&catalog.root.join(format!("{ASSET}.{suffix}")), bytes)?;
            for stem in [key.as_str(), LEGACY] {
                put(&config.materials.join(format!("{stem}.{suffix}")), LOCAL)?;
            }
        }
        // Only the table is synthetic. Use real directory/file descriptors and Linux mount IDs on a private temporary tree.
        let point = File::open(&catalog.mount)?;
        let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", point.as_raw_fd()))?;
        let id = info.lines().find_map(|line| line.strip_prefix("mnt_id:")).unwrap().trim();
        let row = format!("{id} 1 0:38 / {} ro,relatime - cifs {SOURCE} ro,vers=3.1.1\n", catalog.mount.display());
        let table = here.join("mountinfo");
        put(&table, row.as_bytes())?;
        Ok(Self { _home: home, config: Arc::new(config), catalog, table, row, key })
    }

    fn url(&self, suffix: &str) -> String {
        format!("/media/materials/{}.{suffix}", self.key)
    }

    fn active(&self) -> Library<'_> {
        static SLOTS: Semaphore = Semaphore::const_new(READS);
        Library { catalog: Some(&self.catalog), table: &self.table, slots: &SLOTS }
    }

    async fn get(&self, path: &str) -> Answer {
        self.ask(self.active(), path, &[]).await
    }

    async fn ask(&self, library: Library<'_>, target: &str, fields: &[(&'static str, &'static str)]) -> Answer {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_static("localhost"));
        for &(name, value) in fields {
            headers.append(name, HeaderValue::from_static(value));
        }
        let call = Call { target: Arc::from(target.as_bytes()), peer: IpAddr::from([127, 0, 0, 1]), headers };
        route(Arc::clone(&self.config), no_loop(), Arc::new(call), Extensions::new(), || library).await
    }
}

fn no_loop() -> mpsc::Sender<crate::loop_thread::ToLoop> {
    let (send, receive) = mpsc::channel(1);
    drop(receive);
    send
}

async fn body(response: Response<http::Body>) -> Bytes {
    response.into_body().collect().await.unwrap().to_bytes()
}

async fn failure(response: Response<http::Body>, status: StatusCode) {
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    let expected: &[u8] = match status {
        StatusCode::FORBIDDEN => b"forbidden\n",
        StatusCode::NOT_FOUND => b"not found\n",
        StatusCode::SERVICE_UNAVAILABLE => b"media unavailable\n",
        _ => panic!("unexpected status"),
    };
    assert_eq!(body(response).await.as_ref(), expected);
}

#[tokio::test]
async fn the_gate_precedes_both_members_and_local_credits() -> io::Result<()> {
    let site = Site::new()?;
    let credit = format!("/simready/credit/{}.txt", site.key);
    for url in [site.url("glb"), site.url("png"), credit.clone()] {
        let remote = |target: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(HOST, HeaderValue::from_static("stage.test"));
            Call { target: Arc::from(target.as_bytes()), peer: IpAddr::from([192, 0, 2, 1]), headers }
        };
        let denied = |call| route(Arc::clone(&site.config), no_loop(), call, Extensions::new(), || panic!("unauthorized catalog access"));
        failure(denied(Arc::new(remote(&url))).await?, StatusCode::FORBIDDEN).await;
        let mut call = remote(&url);
        call.headers.insert(COOKIE, HeaderValue::from_static("velody=test-token"));
        call.headers.insert(ORIGIN, HeaderValue::from_static("https://foreign.test"));
        failure(denied(Arc::new(call)).await?, StatusCode::FORBIDDEN).await;
        let call = remote(&format!("{url}?token=test-token"));
        let response = route(Arc::clone(&site.config), no_loop(), Arc::new(call), Extensions::new(), || site.active()).await?;
        assert_eq!(response.status(), StatusCode::OK);
    }
    fs::remove_file(&site.table)?;
    let response = site.get(&credit).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    let expected = concat!(
        "Test_Cup-01\nNVIDIA Corporation — SimReady Assets\n",
        "https://huggingface.co/datasets/nvidia/simready-assets/tree/c87614185fef57102b9c9dc1d44b5fa7a2a5d844/Test_Cup-01\n",
        "CodePawl GLB conversion and optimization\n",
        "https://huggingface.co/datasets/codepawl/simready-glb/blob/c8164c030c555b1fac02f4c4eebecb28e028d4d4/glb/Test_Cup-01.glb\n",
        "Poster rendering by Velody\nCC BY 4.0\nhttps://creativecommons.org/licenses/by/4.0/\n"
    );
    assert_eq!(body(response).await.as_ref(), expected.as_bytes());
    for key in ["3d-123", "3d-00112233445A", "3d-0011223344556", "3d-00112233445g", "../other", ASSET] {
        failure(site.get(&format!("/simready/credit/{key}.txt")).await?, StatusCode::NOT_FOUND).await;
    }
    Ok(())
}

#[tokio::test]
async fn only_canonical_keys_enter_the_reader_and_legacy_range_stays_local() -> io::Result<()> {
    let site = Site::new()?;
    let name = format!("{}.glb", site.key);
    let assets = &site.config.materials;
    put(&assets.join(format!("{ASSET}.glb")), SECRET)?;
    put(&assets.join(name.to_ascii_uppercase()), SECRET)?;
    symlink(&name, assets.join("alias.glb"))?;
    symlink(&site.catalog.root, assets.join("share"))?;
    for path in [
        format!("/media/materials/{ASSET}.glb"),
        format!("/media/materials/share/{ASSET}.glb"),
        format!("/media/materials/{}", name.to_ascii_uppercase()),
        format!("/media/materials//{name}"),
        format!("/media/materials/./{name}"),
        format!("/media/materials/../materials/{name}"),
        format!("/media/materials%2F{name}"),
        format!("/media/materials/{}%2eglb", site.key),
        format!("/media/materials/{name}/"),
        format!("/media/materials/{name}.part"),
        format!("/media/materials/{name}#fragment"),
        format!("http://localhost/media/materials/{name}"),
        format!("//localhost/media/materials/{name}"),
        "/media/materials/alias.glb".to_owned(),
    ] {
        failure(site.get(&path).await?, StatusCode::FORBIDDEN).await;
    }
    // A nonmember's benign relative link is still handled by the legacy resolver.
    symlink(format!("{LEGACY}.glb"), assets.join("ordinary.glb"))?;
    assert_eq!(body(site.get("/media/materials/ordinary.glb").await?).await.as_ref(), LOCAL);
    for catalog in [None, Some(&site.catalog)] {
        let key = if catalog.is_some() { LEGACY } else { site.key.as_str() };
        let library = || Library { catalog, ..site.active() };
        for suffix in ["glb", "png"] {
            let url = format!("/media/materials/{key}.{suffix}");
            let response = site.ask(library(), &url, &[("range", "bytes=1-3")]).await?;
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(body(response).await.as_ref(), b"ega");
        }
        let credit = site.ask(library(), &format!("/simready/credit/{key}.txt"), &[]).await?;
        assert_eq!(credit.status(), StatusCode::NO_CONTENT);
        assert_eq!(credit.headers()[CACHE_CONTROL], "no-store");
        assert!(body(credit).await.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn private_files_and_link_aliases_are_not_public_even_when_disabled() -> io::Result<()> {
    let site = Site::new()?;
    let assets = &site.config.materials;
    put(&assets.join("manifest.json"), SECRET)?;
    symlink("manifest.json", assets.join("alias.webp"))?;
    fs::hard_link(&site.config.token, assets.join("other.webp"))?;
    for name in ["index.db", "index.db-wal", "index.db-shm", "index.db-journal", "copy.glb.part", "gateway.token", "transfer.jsonl"] {
        put(&assets.join(name), SECRET)?;
    }
    for catalog in [None, Some(&site.catalog)] {
        for name in [
            "manifest.json",
            "../materials/manifest.json",
            "alias.webp",
            "other.webp",
            "index.db",
            "index.db-wal",
            "index.db-shm",
            "index.db-journal",
            "copy.glb.part",
            "gateway.token",
            "transfer.jsonl",
        ] {
            let url = format!("/media/materials/{name}");
            let response = site.ask(Library { catalog, ..site.active() }, &url, &[]).await?;
            assert!(matches!(response.status(), StatusCode::FORBIDDEN | StatusCode::NOT_FOUND), "{name}");
            assert!(matches!(body(response).await.as_ref(), b"forbidden\n" | b"not found\n"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn both_members_are_whole_and_independent_even_on_a_range_request() -> io::Result<()> {
    let site = Site::new()?;
    for (suffix, mime, bytes) in [("glb", "model/gltf-binary", GLB), ("png", "image/png", PNG)] {
        for headers in [vec![], vec![("range", "bytes=1-3")], vec![("range", "bytes=2-"), ("range", "bytes=3-4")]] {
            let response = site.ask(site.active(), &site.url(suffix), &headers).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[CONTENT_TYPE], mime);
            assert_eq!(response.headers()[CONTENT_LENGTH], bytes.len().to_string());
            assert_eq!(response.headers()[CACHE_CONTROL], "private, max-age=31536000, immutable");
            assert!(!response.headers().contains_key(CONTENT_RANGE));
            assert_eq!(body(response).await.as_ref(), bytes);
        }
        let path = site.catalog.root.join(format!("{ASSET}.{suffix}"));
        fs::remove_file(&path)?;
        failure(site.get(&site.url(suffix)).await?, StatusCode::NOT_FOUND).await;
        let (other, content) = if suffix == "glb" { ("png", PNG) } else { ("glb", GLB) };
        assert_eq!(body(site.get(&site.url(other)).await?).await.as_ref(), content);
        for altered in [bytes[1..].to_vec(), [bytes, b"!"].concat(), vec![0; bytes.len()]] {
            put(&path, &altered)?;
            failure(site.get(&site.url(suffix)).await?, StatusCode::SERVICE_UNAVAILABLE).await;
        }
        put(&path, bytes)?;
        assert_eq!(body(site.get(&site.url(suffix)).await?).await.as_ref(), bytes);
    }
    Ok(())
}

#[test]
fn a_growing_file_is_read_only_to_the_first_surplus_byte() {
    let mut input = io::Cursor::new([GLB, b"many extra bytes"].concat());
    assert_eq!(verified(&mut input, &member(GLB)).unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(input.position(), (GLB.len() as u64).saturating_add(1));
}

#[tokio::test]
async fn missing_directories_links_and_wrong_mount_never_serve_the_local_shadow() -> io::Result<()> {
    let site = Site::new()?;
    let path = site.url("glb");
    let root = &site.catalog.root;
    let file = root.join(format!("{ASSET}.glb"));
    let point = site.catalog.mount.to_str().unwrap();
    for row in [
        site.row.replacen(' ', "0 ", 1),
        site.row.replace(point, "/different"),
        site.row.replace(SOURCE, "//fixture/other"),
        site.row.replace("cifs", "ext4"),
        String::new(),
    ] {
        put(&site.table, row.as_bytes())?;
        failure(site.get(&path).await?, StatusCode::SERVICE_UNAVAILABLE).await;
    }
    put(&site.table, site.row.as_bytes())?;
    for real in [file.as_path(), root.as_path(), root.parent().unwrap(), site.catalog.mount.as_path()] {
        let moved = real.with_extension("original");
        sys::rename_file(real, &moved)?;
        if real != file.as_path() {
            failure(site.get(&path).await?, StatusCode::SERVICE_UNAVAILABLE).await;
        }
        symlink(&moved, real)?;
        failure(site.get(&path).await?, StatusCode::SERVICE_UNAVAILABLE).await;
        fs::remove_file(real)?;
        sys::rename_file(&moved, real)?;
        assert_eq!(body(site.get(&path).await?).await.as_ref(), GLB);
    }
    fs::remove_file(&file)?;
    fs::create_dir(&file)?;
    failure(site.get(&path).await?, StatusCode::SERVICE_UNAVAILABLE).await;
    Ok(())
}

#[test]
fn a_pinned_file_is_not_reopened_and_a_mount_change_during_read_invalidates_the_result() -> io::Result<()> {
    let site = Site::new()?;
    let share = Share { point: &site.catalog.mount, source: SOURCE, table: &site.table };
    let name = format!("{ASSET}.png");
    let root = &site.catalog.root;
    let original = share.read(root, OsStr::new(&name), Access::Read, |file, _stat| {
        put(&root.join(&name), SECRET)?;
        verified(file, &member(PNG))
    })?;
    assert_eq!(original, PNG);
    let changed = share.read(root, OsStr::new(&name), Access::Read, |file, _stat| {
        let bytes = verified(file, &member(SECRET))?;
        put(&site.table, b"")?;
        Ok(bytes)
    });
    assert_eq!(changed.unwrap_err().kind(), io::ErrorKind::Other);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn disconnect_and_three_deadlines_do_not_let_a_fifth_read_begin() -> io::Result<()> {
    static STALLED: Semaphore = Semaphore::const_new(READS);
    let site = Site::new()?;
    let library = || Library { slots: &STALLED, ..site.active() };
    let mut clients = Vec::new();
    let mut releases = Vec::new();
    // Only the storage operation is controlled. Hold actual worker threads until both waves of excess GETs have arrived.
    for _ in 0..4 {
        let (began, started) = sync_channel(1);
        let (release, blocked) = sync_channel(1);
        let read = ReadSlot::take(&STALLED).unwrap().transfer("image/png", move || {
            began.send(()).map_err(io::Error::other)?;
            blocked.recv_timeout(Duration::from_secs(10)).map_err(io::Error::other)?;
            Ok(PNG.to_vec())
        });
        let mut client = Box::pin(read);
        assert!(client.as_mut().now_or_never().is_none());
        started.recv_timeout(Duration::from_secs(2)).map_err(io::Error::other)?;
        clients.push(client);
        releases.push(release);
    }
    drop(clients.pop().unwrap());
    let url = site.url("glb");
    for wave in 0..2 {
        for _ in 0..10 {
            let result = site.ask(library(), &url, &[]).now_or_never().expect("a saturated request must not queue or start a read");
            failure(result?, StatusCode::SERVICE_UNAVAILABLE).await;
        }
        if wave == 0 {
            time::advance(Duration::from_millis(4_999)).await;
            for client in &mut clients {
                assert!(client.as_mut().now_or_never().is_none());
            }
            for client in clients.drain(..) {
                let result = timeout(Duration::from_millis(501), client).await.expect("connected clients must have a reply by 5.5s");
                failure(result?, StatusCode::SERVICE_UNAVAILABLE).await;
            }
        }
    }
    time::resume();
    for (path, expected) in [
        ("/", b"<html>page</html>".as_slice()),
        ("/media/materials/3d-001122334455.glb", LOCAL),
        ("/media/tiles/tile-local.webp", b"local tile"),
    ] {
        let answered = async { body(site.ask(library(), path, &[]).await.unwrap()).await };
        let received = timeout(Duration::from_millis(500), answered).await.map_err(io::Error::other)?;
        assert_eq!(received.as_ref(), expected);
    }
    let credit = site.ask(library(), &format!("/simready/credit/{}.txt", site.key), &[]).await?;
    assert_eq!(credit.status(), StatusCode::OK);
    for release in releases {
        release.send(()).map_err(io::Error::other)?;
    }
    drop(timeout(Duration::from_secs(2), STALLED.acquire_many(4)).await.map_err(io::Error::other)?.unwrap());
    assert_eq!(body(site.ask(library(), &url, &[]).await?).await.as_ref(), GLB);
    Ok(())
}

#[test]
fn even_with_the_general_pool_full_a_cookie_free_local_get_uses_neither_it_nor_the_loop() -> io::Result<()> {
    let site = Site::new()?;
    let runtime = tokio::runtime::Builder::new_current_thread().max_blocking_threads(1).enable_time().build()?;
    runtime.block_on(async {
        let (began, started) = sync_channel(1);
        let (release, blocked) = sync_channel::<()>(1);
        let held = sys::blocking(move || {
            began.send(()).unwrap();
            let _released = blocked.recv_timeout(Duration::from_secs(5));
        });
        started.recv_timeout(Duration::from_secs(2)).map_err(io::Error::other)?;
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_static("localhost"));
        let call = Call { target: Arc::from(site.url("glb").as_bytes()), peer: IpAddr::from([127, 0, 0, 1]), headers };
        let (send, mut jobs) = mpsc::channel(1);
        let request = route(Arc::clone(&site.config), send, Arc::new(call), Extensions::new(), || site.active());
        let response = tokio::select! {
            Some(_) = jobs.recv() => panic!("a mapped read asked the Stage loop"),
            result = timeout(Duration::from_millis(500), request) => result.map_err(io::Error::other)??,
        };
        drop(release);
        held.await.map_err(io::Error::other)?;
        assert_eq!(body(response).await.as_ref(), GLB);
        Ok(())
    })
}

#[test]
fn read_only_model_access_does_not_relax_tile_mount_requirements() -> io::Result<()> {
    let site = Site::new()?;
    let point = &site.catalog.mount;
    let directory = point.join("tiles");
    let name = OsStr::new("tile-test.webp");
    put(&directory.join(name), b"tile")?;
    let tile = |source| {
        Share { point, source, table: &site.table }.read(&directory, name, Access::Writable, |mut file, _stat| {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    };
    for row in [site.row.clone(), site.row.replace("ro,relatime", "rw,relatime"), site.row.replace("ro,vers", "rw,vers")] {
        put(&site.table, row.as_bytes())?;
        assert_eq!(tile(SOURCE).unwrap_err().kind(), io::ErrorKind::Other);
    }
    let writable = site.row.replace("ro,", "rw,");
    put(&site.table, writable.as_bytes())?;
    assert_eq!(tile(SOURCE)?, b"tile");
    let escaped = writable.replace(SOURCE, r"//fixture/my\040assets");
    put(&site.table, escaped.as_bytes())?;
    assert_eq!(tile("//fixture/my assets")?, b"tile");
    assert_eq!(tile(r"//fixture/my\040assets").unwrap_err().kind(), io::ErrorKind::Other);
    Ok(())
}

// Call has no method field. Exercise the real gateway and a readable 3D key, so an unsupported method cannot pass as GET.
#[tokio::test]
async fn non_get_methods_are_refused_before_the_stage_router() -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let site = Site::new()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let exercise = async {
        for method in ["GET", "HEAD", "POST", "PUT", "OPTIONS", "GET"] {
            let mut stream = TcpStream::connect(address).await?;
            let request = format!("{method} /media/materials/{LEGACY}.glb HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            stream.write_all(request.as_bytes()).await?;
            let mut received = Vec::new();
            if let Err(error) = stream.read_to_end(&mut received).await
                && error.kind() != io::ErrorKind::ConnectionReset
            {
                return Err(error);
            }
            if method == "GET" {
                assert!(received.starts_with(b"HTTP/1.1 200 ") && received.ends_with(LOCAL));
            } else {
                assert!(received.is_empty(), "{method} crossed the GET-only gateway");
            }
        }
        Ok(())
    };
    tokio::select! {
        () = http::serve(listener, Arc::clone(&site.config), no_loop()) => Err(io::Error::other("test listener ended")),
        result = timeout(Duration::from_secs(3), exercise) => result.map_err(io::Error::other)?,
    }
}
