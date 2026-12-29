//! One attempt from its committed row to the one call (design 4.1 steps 2 to 4), each in a
//! task of its own: the folder and `order.json`, the mark, `systemd-run`, the answer. A task
//! that ends before the mark launches nothing, and the settle fences the number.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;

use serde_json::json;
use tokio::process::Command;
use tracing::warn;

use crate::config::{Settings, Workers};
use crate::sched::{Flight, Runner};
use crate::settle;
use crate::store::reads::{self, Dispatch, Unsettled};
use crate::store::{Event, State};
use crate::{degraded, helpers};

/// The job folder's marker; also its content, which no invocation id reads so.
pub(crate) const REVOKED: &str = "revoked";

/// What a pass does with an attempt without an outcome (4.5 steps 3 and 4a).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The dispatch of a process that is gone is finished.
    Launch,
    /// A task of this process owns the number.
    Leave,
    /// Nobody will call for it any more: the fence, then the settle.
    Fence,
    /// A run or the fence holds the claim.
    Settle,
}

/// `open`: `starting` and of this boot. `flight`: `Some(true)` while this process's task for
/// the number runs, `Some(false)` after it ended, `None` when it never had one.
fn next_step(open: bool, claimed: bool, marked: bool, flight: Option<bool>) -> Step {
    match flight {
        _ if claimed => Step::Settle,
        Some(true) => Step::Leave,
        None if open && !marked => Step::Launch,
        _ => Step::Fence,
    }
}

/// [`next_step`] of what the folder shows. Anything at a name counts, a dangling link too,
/// and so does a name we cannot look at.
pub(crate) fn folder_step(folder: &Path, open: bool, flight: Option<bool>) -> Step {
    let there = |name| {
        let looked = fs::symlink_metadata(folder.join(name));
        !matches!(looked, Err(e) if e.kind() == io::ErrorKind::NotFound)
    };
    next_step(open, there("claim"), there("launching"), flight)
}

/// `starting`, of this boot and with a backend: only then can the call still be made.
pub(crate) fn may_launch(run: &Runner, item: &Unsettled) -> bool {
    run.settings.workers.is_some() && item.state == State::Starting && item.boot_id == run.boot_id
}

/// 4.5 step 3: the committed dispatches no task has had are launched.
pub(crate) fn finish(run: &Arc<Runner>, items: &[Unsettled]) {
    for item in items.iter().filter(|item| may_launch(run, item)) {
        let folder = attempt_folder(&run.settings.home, &item.job, item.n);
        if folder_step(&folder, true, run.flight(&item.job, item.n)) == Step::Launch {
            begin(run, &item.job, item.n);
        }
    }
}

pub(crate) fn begin(run: &Arc<Runner>, job: &str, n: i64) {
    if let Some(flight) = run.take(job, n) {
        crate::sys::task(launch(Arc::clone(run), flight, job.to_owned(), n));
    }
}

pub(crate) fn attempt_folder(home: &Path, job: &str, n: i64) -> PathBuf {
    let mut folder = home.join("work");
    folder.push(job);
    folder.push(format!("a{n}"));
    folder
}

/// `work/`, the job folder and the attempt's, 0700, and in the job folder `revoked` (4.1
/// step 2, 4.5 step 4a). Returns the job folder and the attempt folder.
pub(crate) fn make_folders(home: &Path, job: &str, n: i64) -> io::Result<(PathBuf, PathBuf)> {
    let folder = attempt_folder(home, job, n);
    let work = home.join("work");
    let job_folder = work.join(job);
    for dir in [&work, &job_folder, &folder] {
        helpers::make_dir(dir)?;
    }
    if !job_folder.join(REVOKED).try_exists()? {
        helpers::publish(&job_folder, REVOKED, b"revoked\n")?;
    }
    Ok((job_folder, folder))
}

/// Makes the entries down to the job folder durable: its own, `work/`'s and the home's.
pub(crate) fn sync_above(home: &Path, job_folder: &Path) -> io::Result<()> {
    helpers::sync_dir(job_folder)?;
    helpers::sync_dir(&home.join("work"))?;
    helpers::sync_dir(home)
}

enum Worker {
    Podcast(PathBuf),
    Fixture { python: PathBuf, script: PathBuf },
}

impl Worker {
    fn resolve(workers: Option<&Workers>, kind: &str) -> io::Result<Self> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "no worker for the kind");
        match workers {
            Some(Workers::Installed(launcher)) if kind == "podcast" => {
                use std::os::unix::fs::PermissionsExt;
                let info = fs::symlink_metadata(launcher)?;
                if !info.is_file() || info.permissions().mode() & 0o111 == 0 {
                    return Err(missing());
                }
                let mut lookup = std::process::Command::new(launcher);
                lookup
                    .args(["--path", "velody-work"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                let output =
                    crate::sys::capture_within(&mut lookup, std::time::Duration::from_secs(5))
                        .ok_or_else(missing)?;
                let text = std::str::from_utf8(&output).map_err(io::Error::other)?;
                let program = Path::new(text.strip_suffix('\n').ok_or_else(missing)?);
                if !program.is_absolute()
                    || text.lines().count() != 1
                    || program.file_name() != Some(OsStr::new("velody-work"))
                {
                    return Err(missing());
                }
                let info = fs::symlink_metadata(program)?;
                if !info.is_file() || info.permissions().mode() & 0o111 == 0 {
                    return Err(missing());
                }
                Ok(Self::Podcast(program.to_owned()))
            }
            Some(Workers::Fixtures { dir, python }) => {
                let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
                if !(1..=32).contains(&kind.len()) || !kind.bytes().all(word) {
                    return Err(missing());
                }
                let script = dir.join(format!("{kind}.py"));
                if !script.is_file() {
                    return Err(missing());
                }
                Ok(Self::Fixture {
                    python: python.clone(),
                    script,
                })
            }
            Some(Workers::Installed(_)) | None => Err(missing()),
        }
    }
}

struct Prepared {
    folder: PathBuf,
    tmp: PathBuf,
    worker: Worker,
    order: Dispatch,
}

/// Step 2: the attempt folder, `order.json`, the job folder's `revoked`, and for a strict
/// kind the folders on tmpfs (8.1); files and their folders synced.
fn prepare(settings: &Settings, job: &str, n: i64, order: Dispatch) -> io::Result<Prepared> {
    let worker = Worker::resolve(settings.workers.as_ref(), &order.kind)?;

    let (job_folder, folder) = make_folders(&settings.home, job, n)?;
    if settings.prepare_full {
        return Err(io::Error::from_raw_os_error(helpers::ENOSPC));
    }

    let (tmp, payload, result) = if order.strict {
        let runtime = settings.runtime.join(job);
        let attempt = runtime.join(format!("a{n}"));
        let tmp = attempt.join("tmp");
        let (payload, result) = (runtime.join("payload"), runtime.join("result"));
        let root = &settings.runtime;
        for dir in [root, &runtime, &attempt, &tmp, &payload, &result] {
            helpers::make_dir(dir)?;
        }
        (tmp, payload, Some(result))
    } else {
        let payload = job_folder.join("payload");
        helpers::make_dir(&payload)?;
        (folder.clone(), payload, None)
    };

    let mut text = json!({
        "job": job, "attempt": n, "kind": order.kind, "strict": order.strict,
        "request": order.request, "title": order.title, "revision": order.revision,
        "gpu": order.gpu, "episode_dir": settings.episodes, "payload_dir": payload,
        "result_dir": result,
    });
    if let Some(effect) = order.effect_n
        && let Some(fields) = text.as_object_mut()
    {
        fields.insert(
            "effect".into(),
            json!({
                "n": effect, "key": order.receiver_key, "payload_hash": order.payload_hash,
                "payload_path": payload.join(format!("effect-{effect}.json")),
            }),
        );
    }
    helpers::publish(&folder, "order.json", text.to_string().as_bytes())?;
    sync_above(&settings.home, &job_folder)?;
    Ok(Prepared {
        folder,
        tmp,
        worker,
        order,
    })
}

/// Step 3: the properties of 4.1. What the unit is told are paths and a GPU number (8.2).
fn unit_command(settings: &Settings, unit: &Prepared) -> Command {
    let Prepared {
        folder,
        tmp,
        worker,
        order,
    } = unit;
    let mut call = Command::new("systemd-run");
    call.args(["--user", "--collect", "--quiet", "--unit", &order.unit]);
    call.arg("--working-directory").arg(folder);
    let helper = settings.helper.display();
    for property in [
        "UMask=0077".to_owned(),
        format!("RuntimeMaxSec={}", settings.times.runtime_max),
        format!("TimeoutStopSec={}", settings.times.timeout_stop),
        "KillMode=control-group".to_owned(),
        "StandardOutput=null".to_owned(),
        "StandardError=null".to_owned(),
        format!("MemoryMax={}", settings.memory_max),
        "MemorySwapMax=0".to_owned(),
        "LimitCORE=0".to_owned(),
        format!("ExecStartPre={helper} claim {}", folder.display()),
        format!("ExecStopPost={helper} exit-record {}", folder.display()),
    ] {
        call.arg("-p").arg(property);
    }
    let mut set = |name: &str, value: &OsStr| {
        let mut argument = std::ffi::OsString::from(format!("--setenv={name}="));
        argument.push(value);
        call.arg(argument);
    };
    set("TMPDIR", tmp.as_ref());
    set("PATH", &env::var_os("PATH").unwrap_or_default());
    set("XDG_RUNTIME_DIR", settings.xdg_runtime.as_ref());
    set(helpers::RUNTIME_VAR, settings.runtime.as_ref());
    // The helpers of a test unit read the same configuration, under the same guard.
    if let Some(config) = &settings.test_config {
        set("VELODY_QUEUE_TEST_CONFIG", config.as_ref());
        set("VELODY_QUEUE_HOME", settings.home.as_ref());
        set(
            "VELODY_QUEUE_UNIT_PREFIX",
            settings.prefix.as_str().as_ref(),
        );
    }
    // 6.3: an effect runs on a CPU slot, whatever GPU the job names.
    if let (None, Some(gpu)) = (order.effect_n, order.gpu) {
        let gpu = gpu.to_string();
        set("CUDA_VISIBLE_DEVICES", gpu.as_ref());
        set("VELODY_PODCAST_GPU", gpu.as_ref());
    } else {
        set("CUDA_VISIBLE_DEVICES", OsStr::new(""));
        call.args(["-p", "UnsetEnvironment=VELODY_PODCAST_GPU"]);
    }
    match worker {
        Worker::Podcast(program) => call.arg(program).arg("podcast"),
        Worker::Fixture { python, script } => call.arg(python).arg(script),
    };
    call.arg(folder);
    call.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    call
}

/// Takes the flight with it: whatever ends this task hands the attempt to the settle.
async fn launch(run: Arc<Runner>, _flight: Flight, job: String, n: i64) {
    let Some(order) = run.with_logged(|conn| reads::dispatch(conn, &job, n)) else {
        return;
    };
    let prepared = {
        let (run, job) = (Arc::clone(&run), job.clone());
        crate::sys::blocking(move || {
            prepare(&run.settings, &job, n, order)
                .inspect_err(|e| degraded::on_write_error(&run, e))
        })
        .await
    };
    let prepared = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(e)) => return warn!("{job} a{n} cannot be prepared: {e}"),
        Err(e) => return warn!("{job} a{n}: preparing it failed: {e}"),
    };

    // The mark's name is made while the lock is held: a cancellation committed before it
    // is seen here, one committed after it finds a mark. The fsync follows without the lock.
    let name = prepared.folder.join("launching");
    let marked = run.with_logged(|conn| {
        if !reads::starting(conn, &job, n)? {
            return Ok(None);
        }
        match helpers::create_private(&name) {
            Err(e) if e.raw_os_error() == Some(helpers::ENOSPC) => {
                Err(crate::store::Error::DiskFull)
            }
            result => Ok(Some(result)),
        }
    });
    let mut mark = match marked.flatten() {
        Some(Ok(mark)) => mark,
        Some(Err(e)) => {
            return warn!("{job} a{n}: no launch mark: {e}");
        }
        None => return,
    };
    let folder = prepared.folder.clone();
    let sync_run = Arc::clone(&run);
    let durable = crate::sys::blocking(move || {
        let mut sync = || {
            mark.write_all(b"launching\n")?;
            mark.sync_all()?;
            helpers::sync_dir(&folder)
        };
        sync().inspect_err(|e| degraded::on_write_error(&sync_run, e))
    })
    .await;
    if !matches!(durable, Ok(Ok(()))) {
        return warn!("{job} a{n}: the launch mark could not be synced; nothing is called");
    }
    // 4.6, 9.6: nothing starts once degraded or stopping.
    if run.stopping() || run.degraded() {
        return;
    }

    // Step 4: the one call. At the limit the client is killed, never the unit.
    let mut call = unit_command(&run.settings, &prepared);
    let answer = tokio::time::timeout(
        run.settings.times.launch_limit,
        crate::sys::tokio_status(&mut call),
    )
    .await;
    if let Some(event) = heard(answer.ok(), &prepared.folder, &job, n) {
        run.report(&job, event);
    }
}

/// The event of what `systemd-run` said; `None`: nothing within the limit. Its yes is exit
/// 0, which it answers only after `ExecStartPre`, so the claim is there to be committed
/// with it; `launch_ok` all the same when it cannot be read.
fn heard(
    answer: Option<io::Result<ExitStatus>>,
    folder: &Path,
    job: &str,
    n: i64,
) -> Option<Event> {
    if !matches!(&answer, Some(Ok(status)) if status.success()) {
        warn!("{job} a{n}: systemd-run did not say yes: {answer:?}");
        // Dropping the flight wakes settlement; an unconfirmed launch writes nothing.
        return None;
    }
    let claim = settle::claim_of(folder);
    if !matches!(claim, Ok(Some(_))) {
        warn!("{job} a{n}: systemd-run said yes, and no claim can be read: {claim:?}");
    }
    Some(Event::LaunchOk {
        attempt: n,
        claim: claim.ok().flatten(),
        answered: true,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    #[test]
    fn only_a_dispatch_nobody_had_is_launched() {
        let step = |open, claimed, marked, flight| next_step(open, claimed, marked, flight);
        assert_eq!(step(true, false, false, None), Step::Launch);
        // Cancelled, or of an earlier boot; a mark; a task that ended without one.
        assert_eq!(step(false, false, false, None), Step::Fence);
        assert_eq!(step(true, false, true, None), Step::Fence);
        assert_eq!(step(true, false, false, Some(false)), Step::Fence);
        assert_eq!(step(true, false, true, Some(true)), Step::Leave);
        assert_eq!(step(true, true, true, Some(true)), Step::Settle);
    }

    #[test]
    fn only_the_yes_of_systemd_run_is_launch_ok_and_it_brings_the_claim() {
        let folder = helpers::test_folder("answer");
        let status = |raw| Some(Ok(ExitStatus::from_raw(raw)));
        let yes = || match heard(status(0), &folder, "q", 1) {
            Some(Event::LaunchOk {
                claim,
                answered: true,
                ..
            }) => claim,
            other => panic!("{other:?}"),
        };
        assert_eq!(yes(), None, "launch_ok all the same");
        crate::sys::write_file(folder.join("claim"), "inv-made-up").unwrap();
        assert_eq!(yes().as_deref(), Some("inv-made-up"));
        // Exit 1, a signal, no start and no answer are no yes, whatever lies there.
        let failed = Some(Err(io::Error::other("made up")));
        for answer in [status(0x100), status(9), failed, None] {
            assert!(heard(answer, &folder, "q", 1).is_none());
        }
    }

    #[test]
    fn podcast_uses_only_the_published_launcher_in_an_attempt_of_its_own() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (run, home) = crate::sched::test_runner("podcast-native");
        let launcher = home.join("run.sh");
        let installed = Workers::Installed(launcher.clone());
        let resolve = |kind| Worker::resolve(Some(&installed), kind);
        assert!(resolve("podcast").is_err());
        symlink("/bin/sh", &launcher).unwrap();
        assert!(resolve("podcast").is_err());
        fs::remove_file(&launcher).unwrap();
        let program = home.join("velody-work");
        let lookup = "#!/bin/sh\n[ \"$*\" = '--path velody-work' ] || exit 2\nprintf '%s/velody-work\\n' \"${0%/*}\"\n";
        crate::sys::write_file(&launcher, lookup).unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(resolve("podcast").is_err());
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(resolve("podcast").is_err());
        symlink("/bin/sh", &program).unwrap();
        assert!(resolve("podcast").is_err());
        fs::remove_file(&program).unwrap();
        crate::sys::write_file(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(resolve("other").is_err());
        assert!(resolve("../podcast").is_err());
        let folder = home.join("work/q/a1");
        let prepared = Prepared {
            tmp: folder.clone(),
            folder: folder.clone(),
            worker: resolve("podcast").unwrap(),
            order: Dispatch {
                kind: "podcast".into(),
                strict: false,
                request: json!({}),
                title: String::new(),
                revision: 1,
                gpu: Some(0),
                unit: "vqt-podcast".into(),
                effect_n: None,
                receiver_key: None,
                payload_hash: None,
            },
        };
        let call = unit_command(&run.settings, &prepared);
        let args: Vec<_> = call.as_std().get_args().collect();
        assert!(args.ends_with(&[
            program.as_os_str(),
            OsStr::new("podcast"),
            folder.as_os_str()
        ]));
        assert!(args.contains(&OsStr::new("--setenv=VELODY_PODCAST_GPU=0")));
        assert!(args.contains(&OsStr::new("UMask=0077")));
    }

    #[test]
    fn only_gpu_work_exposes_a_gpu_to_its_worker() {
        let (run, home) = crate::sched::test_runner("worker-gpu");
        for (gpu, effect_n, cuda) in [
            (Some(1), None, "1"),
            (Some(1), Some(1), ""),
            (None, None, ""),
        ] {
            let prepared = Prepared {
                folder: home.to_path_buf(),
                tmp: home.to_path_buf(),
                worker: Worker::Fixture {
                    python: "python3".into(),
                    script: home.join("made_up.py"),
                },
                order: Dispatch {
                    kind: "made_up".into(),
                    strict: true,
                    request: json!({}),
                    title: String::new(),
                    revision: 1,
                    gpu,
                    unit: "vqt-made-up".into(),
                    effect_n,
                    receiver_key: None,
                    payload_hash: None,
                },
            };
            let call = unit_command(&run.settings, &prepared);
            let args: Vec<_> = call
                .as_std()
                .get_args()
                .map(|a| a.to_str().unwrap())
                .collect();
            assert!(args.contains(&format!("--setenv=CUDA_VISIBLE_DEVICES={cuda}").as_str()));
            assert_eq!(
                args.contains(&"--setenv=VELODY_PODCAST_GPU=1"),
                !cuda.is_empty()
            );
            assert_eq!(
                args.contains(&"UnsetEnvironment=VELODY_PODCAST_GPU"),
                cuda.is_empty()
            );
        }
    }

    /// Section 8: what a worker makes is private, whatever mask the user manager hands on.
    #[test]
    fn every_unit_starts_with_the_private_mask() {
        let (run, home) = crate::sched::test_runner("unit-mask");
        for effect_n in [None, Some(1)] {
            let prepared = Prepared {
                folder: home.to_path_buf(),
                tmp: home.to_path_buf(),
                worker: Worker::Fixture {
                    python: "python3".into(),
                    script: home.join("made_up.py"),
                },
                order: Dispatch {
                    kind: "made_up".into(),
                    strict: true,
                    request: json!({}),
                    title: String::new(),
                    revision: 1,
                    gpu: None,
                    unit: "vqt-made-up".into(),
                    effect_n,
                    receiver_key: None,
                    payload_hash: None,
                },
            };
            let call = unit_command(&run.settings, &prepared);
            let args: Vec<_> = call.as_std().get_args().collect();
            assert!(
                args.windows(2).any(|pair| pair == ["-p", "UMask=0077"]),
                "a unit makes its files under the mask 0077"
            );
        }
    }

    #[test]
    fn preparation_refuses_links_at_every_job_directory_and_repairs_modes() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (run, home) = crate::sched::test_runner("prepare-paths");
        let workers = home.join("workers");
        fs::create_dir(&workers).unwrap();
        crate::sys::write_file(workers.join("example.py"), "").unwrap();
        let outside = helpers::test_folder("unrelated");
        let marker = outside.join("keep");
        crate::sys::write_file(&marker, "unrelated").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o750)).unwrap();
        let dispatch = |strict| Dispatch {
            kind: "example".into(),
            strict,
            request: json!({}),
            title: String::new(),
            revision: 1,
            gpu: None,
            unit: "vqt-unit-q-a1".into(),
            effect_n: None,
            receiver_key: None,
            payload_hash: None,
        };
        let mut paths = vec![
            home.join("work"),
            home.join("work/q"),
            home.join("work/q/a1"),
        ];
        for suffix in ["", "q", "q/a1", "q/a1/tmp", "q/payload", "q/result"] {
            paths.push(if suffix.is_empty() {
                run.settings.runtime.clone()
            } else {
                run.settings.runtime.join(suffix)
            });
        }
        for path in &paths {
            if path.exists() {
                fs::remove_dir(path).unwrap();
            }
            symlink(&outside, path).unwrap();
            assert!(
                prepare(&run.settings, "q", 1, dispatch(true)).is_err(),
                "{path:?}"
            );
            assert_eq!(
                fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
                0o750
            );
            assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
        }
        for path in &paths {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let prepared = prepare(&run.settings, "q", 1, dispatch(true)).unwrap();
        assert_eq!(prepared.tmp, run.settings.runtime.join("q/a1/tmp"));
        for path in &paths {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o700,
                "{path:?}"
            );
        }
        for path in [
            home.join("work/q/revoked"),
            prepared.folder.join("order.json"),
        ] {
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600,
                "{path:?}"
            );
        }
        let payload = home.join("work/q/payload");
        symlink(&outside, &payload).unwrap();
        assert!(prepare(&run.settings, "q", 2, dispatch(false)).is_err());
        fs::remove_file(&payload).unwrap();
        let ordinary = prepare(&run.settings, "q", 2, dispatch(false)).unwrap();
        assert_eq!(ordinary.tmp, ordinary.folder);
        assert_eq!(
            fs::metadata(&payload).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn a_kind_that_is_no_plain_word_names_no_worker() {
        let (run, home) = crate::sched::test_runner("kind");
        let workers = home.join("workers");
        fs::create_dir_all(&workers).unwrap();
        let order = |kind: &str| Dispatch {
            kind: kind.into(),
            strict: false,
            request: json!({}),
            title: String::new(),
            revision: 1,
            gpu: None,
            unit: "vqt-unit-q-a1".into(),
            effect_n: None,
            receiver_key: None,
            payload_hash: None,
        };
        let long = "a".repeat(33);
        for file in ["plain_1.py", "../outside.py", &format!("{long}.py")] {
            crate::sys::write_file(workers.join(file), "").unwrap();
        }
        assert!(prepare(&run.settings, "q", 1, order("plain_1")).is_ok());
        for kind in ["../outside", &long] {
            let refused = prepare(&run.settings, "q", 2, order(kind));
            assert!(refused.is_err(), "{kind}");
        }
    }

    #[tokio::test]
    async fn every_attempt_directory_refuses_links_without_changing_the_target() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let mut wrong = Vec::new();
        for name in ["work", "work/q", "work/q/a1"] {
            let home = helpers::test_folder("linked-attempt");
            let link = home.join(name);
            let outside = helpers::test_folder("outside-attempt");
            fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(&outside, link).unwrap();
            let refused = make_folders(&home, "q", 1).is_err();
            let mode = fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
            let empty = fs::read_dir(&outside).unwrap().next().is_none();
            if !refused || mode != 0o755 || !empty {
                wrong.push(format!(
                    "{name}: refused={refused}, mode={mode:o}, empty={empty}"
                ));
            }
        }
        let (run, _home) = crate::sched::test_runner("linked-runtime");
        let outside = helpers::test_folder("outside-runtime");
        let attempt = outside.join("a1");
        fs::create_dir(&attempt).unwrap();
        fs::create_dir_all(&run.settings.runtime).unwrap();
        symlink(&outside, run.settings.runtime.join("q")).unwrap();
        crate::settle::sweep_tmp(&run).await;
        if !attempt.is_dir() {
            wrong.push("runtime/q: sweep removed a1 from the target".to_owned());
        }
        assert_eq!(
            wrong,
            Vec::<String>::new(),
            "attempt directories do not follow links"
        );
    }

    #[test]
    fn every_existing_attempt_directory_is_made_private() {
        use std::os::unix::fs::PermissionsExt;

        let home = helpers::test_folder("attempt-modes");
        let names = ["work", "work/q", "work/q/a1"];
        fs::create_dir_all(home.join("work/q/a1")).unwrap();
        for name in names {
            fs::set_permissions(home.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        make_folders(&home, "q", 1).unwrap();
        let mut wrong = Vec::new();
        for name in names {
            let mode = fs::metadata(home.join(name)).unwrap().permissions().mode() & 0o777;
            if mode != 0o700 {
                wrong.push(format!("{name}: {mode:o}"));
            }
        }
        assert_eq!(
            wrong,
            Vec::<String>::new(),
            "attempt directories must be private"
        );
    }
}
