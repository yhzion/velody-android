//! What the stage is started with (`common.py`, `director.py` `main`): read once, from the same environment names and files.

use crate::{files, tiles};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use velody_logic::access::Network;
use velody_logic::sys;

#[allow(dead_code, reason = "paths and addresses of the frame, read by the slices; whoever collects the last of them takes this line away")]
pub(crate) struct Config {
    pub port: u16,
    /// The page's files.
    pub web: PathBuf,
    /// Where the helpers of the stage lie that are started as programs of their own.
    pub scripts: PathBuf,
    /// Only `VELODY_NATIVE_PALATE=1` selects the worker from this stage's own build instead of `palate.py`.
    pub native_palate: Option<PathBuf>,
    /// Only `VELODY_NATIVE_DEPTH=1` selects the sibling `velody-eyes depth` instead of `depth.py`.
    pub native_depth: Option<PathBuf>,
    /// Fonts, materials, recordings (`CUE_DATA`).
    pub data: PathBuf,
    pub materials: PathBuf,
    pub recordings: PathBuf,
    /// The textures: on the shared disk (`CUE_TEXTURES`) or under `data`.
    pub tiles: PathBuf,
    pub nas: Option<tiles::Mount>,
    /// The songs that are sung and heard here.
    pub songs: PathBuf,
    pub podcasts: PathBuf,
    /// `~/.local/share/velody`: `memory.db`, `state.json`, `context/`, `images/`, `solids/`, `palate/`, `ear/`.
    pub share: PathBuf,
    /// What was said around him (`VELODY_SUPPORT_DB`) and his archive (`VELODY_MEMORY_DB`).
    pub support_db: PathBuf,
    pub memory_db: PathBuf,
    /// The learned dances (`VELODY_DANCE`).
    pub dance: PathBuf,
    pub comfy: PathBuf,
    pub token: PathBuf,
    /// The models the boss has chosen (`~/.config/velody/models.json`).
    pub models_file: PathBuf,
    pub podcast_key: PathBuf,
    /// The address phones use; YouTube checks it (`CUE_URL`).
    pub stage_url: String,
    /// Empty: what the boss has chosen (`CUE_MODEL`).
    pub default_model: String,
    pub chat_url: String,
    pub painter_url: String,
    pub solids_url: String,
    /// The quick 3D maker on loopback (`tools/flito`), when it is set up: `VELODY_FLITO_URL`. None: pictures wait for Pixal3D.
    pub flito_url: Option<String>,
    pub vectors_url: String,
    pub singer_url: String,
    pub eyes_url: String,
    pub reality_url: String,
    pub trusted: Vec<Network>,
    pub files: files::Cache,
}

impl Config {
    pub(crate) fn load() -> io::Result<Self> {
        let home = env::home_dir().ok_or_else(|| io::Error::other("home unavailable"))?;
        let config = Self::at(&home)?;
        for folder in [&config.materials, &config.data.join("tiles"), &config.recordings, &config.songs] {
            fs::create_dir_all(folder)?;
        }
        Ok(config)
    }

    /// The configuration of the boss whose home is `home`; nothing is made.
    pub(crate) fn at(home: &Path) -> io::Result<Self> {
        #[cfg(any(test, feature = "test-hooks"))]
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stage");
        #[cfg(not(any(test, feature = "test-hooks")))]
        let scripts = sys::backend()?.join("stage");
        let share = home.join(".local/share/velody");
        let settings = home.join(".config/velody");
        let data = env_path("CUE_DATA").unwrap_or_else(|| share.join("stage"));
        let listed = match sys::env_var("VELODY_TRUSTED_NETS") {
            Ok(listed) => Some(listed),
            Err(env::VarError::NotPresent) => None,
            Err(not_text @ env::VarError::NotUnicode(_)) => return Err(io::Error::other(not_text)),
        };
        let trusted = velody_store::access::trusted_nets(&settings.join("trusted-nets"), listed.as_deref()).map_err(io::Error::other)?;
        let token = settings.join("gateway.token");
        let podcast_key = nonempty_path("VELODY_GATEWAY_TOKEN_FILE").unwrap_or_else(|| token.clone());
        let port: u16 = or("CUE_PORT", "8122").trim().parse().map_err(|_no_number| io::Error::other("invalid CUE_PORT"))?;
        let nas = env_path("CUE_TEXTURES").map(|directory| tiles::Mount {
            directory,
            point: env_path("CUE_ASSET_MOUNT").unwrap_or_else(|| PathBuf::from("/mnt/nas-home")),
            source: or("CUE_ASSET_SOURCE", ""),
        });
        Ok(Self {
            port,
            web: scripts.join("web"),
            scripts,
            native_palate: native_eyes("VELODY_NATIVE_PALATE")?,
            native_depth: native_eyes("VELODY_NATIVE_DEPTH")?,
            materials: data.join("materials"),
            recordings: data.join("recordings"),
            tiles: nas.as_ref().map_or_else(|| data.join("tiles"), |mount| mount.directory.clone()),
            nas,
            data,
            songs: share.join("songs/stage"),
            support_db: env_path("VELODY_SUPPORT_DB").unwrap_or_else(|| share.join("support.db")),
            memory_db: nonempty_path("VELODY_MEMORY_DB").unwrap_or_else(|| share.join("memory.db")),
            podcasts: share.join("podcasts"),
            dance: env_path("VELODY_DANCE").unwrap_or_else(|| share.join("dance")),
            comfy: home.join("llms/comfyui"),
            share,
            token,
            models_file: settings.join("models.json"),
            podcast_key,
            stage_url: or("CUE_URL", &format!("http://100.97.34.29:{port}")),
            default_model: or("CUE_MODEL", ""),
            chat_url: "http://127.0.0.1:10100/v1/chat/completions".to_owned(),
            painter_url: "http://127.0.0.1:8188".to_owned(),
            solids_url: "http://127.0.0.1:8189".to_owned(),
            flito_url: sys::env_var("VELODY_FLITO_URL").ok().filter(|url| !url.is_empty()),
            vectors_url: or("CUE_VECTORS", "http://127.0.0.1:8192"),
            singer_url: "http://127.0.0.1:23765/api/sessions".to_owned(),
            eyes_url: or("VELODY_EYES_URL", "http://127.0.0.1:8132"),
            reality_url: or("VELODY_REALITY_URL", "http://127.0.0.1:8133"),
            trusted,
            files: files::Cache::load(),
        })
    }
}

fn native_eyes(key: &str) -> io::Result<Option<PathBuf>> {
    if env::var_os(key).is_some_and(|flag| flag == "1") { Ok(Some(env::current_exe()?.with_file_name("velody-eyes"))) } else { Ok(None) }
}

fn or(name: &str, otherwise: &str) -> String {
    sys::env_var(name).unwrap_or_else(|_unset| otherwise.to_owned())
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from)
}

pub(crate) fn nonempty_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from)
}
