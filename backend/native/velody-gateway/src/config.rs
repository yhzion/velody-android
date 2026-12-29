//! What the gateway is started with: the environment names, files and addresses of today (`voice_gateway.py`,
//! `access.py`, `actions.py`, `stage_link.py`, `job_queue.py`, `agent_jobs.py`, `podcast.py`), read once at the start.
//! Haru's (`VELODY_ROLLOVER_FRAMES`, his voice file) and Raon's (`VELODY_RAON_URL`) come with them.

use std::env::VarError;
use std::path::PathBuf;

use velody_logic::sys;
use velody_out::run::ResolveSpec;

use velody_logic::protocol::GATEWAY_PORT;

/// The queue's port (`job_queue.py`).
const QUEUE_PORT: u16 = 8123;

#[derive(Debug)]
pub struct Config {
    /// The backend folder: prompts, skills and programs that the Python takes from beside itself.
    pub backend: PathBuf,
    pub home: PathBuf,
    /// `~/.local/share/velody`.
    pub share: PathBuf,
    /// What the bridge serves under `/media/`.
    pub media_dir: PathBuf,
    pub state_file: PathBuf,
    /// What he lets her read (`means.PATH`).
    pub means_file: PathBuf,
    /// `VELODY_MEMORY_DB`; the stage opens the same file.
    pub memory_db: PathBuf,
    /// `VELODY_RECALL_DB`: the meaning of what was said, to be searched.
    pub recall_db: PathBuf,
    /// Mistakes of hers that he may have repaired (`growth.FOUND`); the night's look writes the same file.
    pub repairs_file: PathBuf,
    /// `VELODY_SUPPORT_DB`: what was said around him; the stage opens the same file.
    pub support_db: PathBuf,
    /// `VELODY_BIBLE`: the words of the passages (`tools/senses/bible.py` puts it there).
    pub bible_file: PathBuf,
    /// `VELODY_GATEWAY_TOKEN_FILE`
    pub token_file: PathBuf,
    /// Beside the token; his addresses are nobody else's business.
    pub nets_file: PathBuf,
    /// `VELODY_TRUSTED_NETS`: in place of the file when set, also to nothing.
    pub trusted_nets: Option<String>,
    /// `VELODY_GATEWAY_PORT`
    pub port: u16,
    /// `VELODY_DEBUG_LOG=1`
    pub debug: bool,
    pub stt_url: String,
    pub tts_url: String,
    /// The model gateway on this machine (`model_choice.py` `BASE_URL`).
    pub models_url: String,
    /// The model he has chosen for each role (`model_choice.py` `PATH`).
    pub models_file: PathBuf,
    /// `VELODY_STAGE_WS`
    pub stage_url: String,
    /// `VELODY_PUBLIC_HOST`
    pub public_host: String,
    pub media_base: String,
    /// `CUE_URL`
    pub podcast_origin: String,
    /// `VELODY_QUEUE_PORT`
    pub queue_port: u16,
    /// `VELODY_AGENT_STATE`
    pub agent_state: PathBuf,
    /// Of the jobs: memory, not a disk.
    pub agent_run: PathBuf,
    /// `VELODY_AGENT_THINKING`
    pub agent_thinking: String,
    /// `VELODY_PODCAST_PYTHON`
    pub podcast_python: PathBuf,
    /// `VELODY_PODCAST_GPU`
    pub podcast_gpu: String,
    /// `VELODY_COMPANY_STATE`: how the last run of Claude's connector to his company went (`company_read.py`).
    pub company_state: PathBuf,
    /// `VELODY_GOOGLE_STATE`, the same of the calendar connector of his own,
    pub google_state: PathBuf,
    /// `VELODY_GMAIL_STATE`, and of his mail there.
    pub gmail_state: PathBuf,
    /// The agent's program, as `shutil.which` finds it at the start.
    pub omp: PathBuf,
}

#[derive(Debug)]
pub enum Wrong {
    NoHome,
    NoBackend,
    NotUnicode(&'static str),
    Port(&'static str),
    Haru,
}

impl std::fmt::Display for Wrong {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHome => out.write_str("there is no home folder"),
            Self::NoBackend => out.write_str("cannot locate the installed backend"),
            Self::NotUnicode(name) => write!(out, "{name} is not text"),
            Self::Port(name) => write!(out, "{name} is not a port"),
            Self::Haru => {
                out.write_str("VELODY_HARU_WS is set, but a Haru conversation server is not ported: unset it, or run the Python gateway")
            }
        }
    }
}

impl std::error::Error for Wrong {}

/// `shutil.which`
fn program(name: &str) -> Option<PathBuf> {
    velody_out::run::resolve(&ResolveSpec { names: vec![name.to_owned()], ..ResolveSpec::default() }).ok().flatten()
}

fn set(name: &'static str) -> Result<Option<String>, Wrong> {
    match sys::env_var(name) {
        Ok(value) => Ok(Some(value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(Wrong::NotUnicode(name)),
    }
}

/// `os.environ.get(name, default)`
fn or(name: &'static str, default: &str) -> Result<String, Wrong> {
    Ok(set(name)?.unwrap_or_else(|| default.to_owned()))
}

/// `os.environ.get(name) or default`
fn filled(name: &'static str) -> Result<Option<String>, Wrong> {
    Ok(set(name)?.filter(|value| !value.is_empty()))
}

/// `int(os.environ.get(name, default))`
fn port(name: &'static str, default: u16) -> Result<u16, Wrong> {
    set(name)?.map_or(Ok(default), |value| velody_logic::py::text::strip(&value).parse().map_err(|_bad| Wrong::Port(name)))
}

impl Config {
    /// # Errors
    ///
    /// What Python would not start with.
    pub fn read() -> Result<Self, Wrong> {
        // `VELODY_HARU_WS` asks for conversations with a Haru server, which are not ported: better no gateway than one that ignores it.
        if filled("VELODY_HARU_WS")?.is_some() {
            return Err(Wrong::Haru);
        }
        let home = std::env::home_dir().ok_or(Wrong::NoHome)?;
        let share = home.join(".local/share/velody");
        let public_host = or("VELODY_PUBLIC_HOST", "100.97.34.29")?;
        let podcast_origin = filled("CUE_URL")?.unwrap_or_else(|| format!("http://{public_host}:8122"));
        let runtime = set("XDG_RUNTIME_DIR")?.unwrap_or_else(|| format!("/run/user/{}", rustix::process::getuid().as_raw()));
        Ok(Self {
            backend: sys::backend().map_err(|_why| Wrong::NoBackend)?,
            media_dir: share.join("music"),
            state_file: share.join("state.json"),
            means_file: set("VELODY_MEANS_FILE")?.map_or_else(|| home.join(".config/velody/means.json"), PathBuf::from),
            memory_db: filled("VELODY_MEMORY_DB")?.map_or_else(|| share.join("memory.db"), PathBuf::from),
            recall_db: set("VELODY_RECALL_DB")?.map_or_else(|| share.join("recall.db"), PathBuf::from),
            repairs_file: home.join(".local/state/velody/growth.json"),
            support_db: set("VELODY_SUPPORT_DB")?.map_or_else(|| share.join("support.db"), PathBuf::from),
            bible_file: set("VELODY_BIBLE")?.map_or_else(|| share.join("bible-krv.json"), PathBuf::from),
            token_file: filled("VELODY_GATEWAY_TOKEN_FILE")?.map_or_else(|| home.join(".config/velody/gateway.token"), PathBuf::from),
            nets_file: home.join(".config/velody/trusted-nets"),
            trusted_nets: set("VELODY_TRUSTED_NETS")?,
            port: port("VELODY_GATEWAY_PORT", GATEWAY_PORT)?,
            debug: set("VELODY_DEBUG_LOG")?.as_deref() == Some("1"),
            stt_url: "http://127.0.0.1:8130/transcribe".to_owned(),
            tts_url: "http://127.0.0.1:18765".to_owned(),
            models_url: "http://127.0.0.1:10100/v1".to_owned(),
            models_file: home.join(".config/velody/models.json"),
            stage_url: or("VELODY_STAGE_WS", "ws://127.0.0.1:8122/control")?,
            media_base: format!("http://{public_host}:8120/media/"),
            podcast_origin: podcast_origin.trim_end_matches('/').to_owned(),
            queue_port: port("VELODY_QUEUE_PORT", QUEUE_PORT)?,
            agent_state: set("VELODY_AGENT_STATE")?.map_or_else(|| home.join(".local/state/velody"), PathBuf::from),
            agent_run: PathBuf::from(runtime).join("velody-jobs"),
            agent_thinking: or("VELODY_AGENT_THINKING", "high")?,
            podcast_python: set("VELODY_PODCAST_PYTHON")?.map_or_else(|| home.join("yhzion/tts-serve/.venv/bin/python"), PathBuf::from),
            podcast_gpu: or("VELODY_PODCAST_GPU", "0")?,
            company_state: set("VELODY_COMPANY_STATE")?.map_or_else(|| home.join(".local/state/velody/company.json"), PathBuf::from),
            google_state: set("VELODY_GOOGLE_STATE")?.map_or_else(|| home.join(".local/state/velody/google.json"), PathBuf::from),
            gmail_state: set("VELODY_GMAIL_STATE")?.map_or_else(|| home.join(".local/state/velody/gmail.json"), PathBuf::from),
            omp: program("omp").unwrap_or_else(|| home.join(".local/bin/omp")),
            public_host,
            share,
            home,
        })
    }
}
