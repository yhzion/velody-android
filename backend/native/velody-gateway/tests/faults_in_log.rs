//! The night's look at her own mistakes finds those of the gateway in what it really writes: this test runs itself as a child
//! that fails in every way there is, and reads the child's stderr as the journal would be read.

use std::io;
use std::process::Command;

use tokio::task::LocalSet;
use velody_gateway::log;
use velody_gateway::spawn::Tasks;
use velody_logic::growth;
use velody_serve::{Cancel, Stop};

const CHILD: &str = "VELODY_TEST_FAULTS";

#[expect(clippy::panic, reason = "a panic is one of the faults that are looked for")]
fn fail_in_every_way() -> Result<(), Box<dyn std::error::Error>> {
    velody_serve::journal::init(false)?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    LocalSet::new().block_on(&runtime, async {
        let tasks = Tasks::new(&Cancel::new());
        tasks.spawn("find", |_| async { panic!("his words") }).done().await;
        tasks.spawn("ack", |_| async { Err(Stop::Failed(Box::new(io::Error::other("his words")))) }).done().await;
    });
    log::spared("a picture", false, Err::<(), _>("his words"));
    log::spared("another picture", true, Err::<(), _>("his words"));
    tracing::error!(target: log::GATEWAY, "session failed to handle: his words\nand more of them");
    tracing::warn!(target: log::GATEWAY, "his words");
    Ok(())
}

#[test]
#[expect(clippy::disallowed_methods, reason = "a test that waits for its own program")]
fn every_fault_of_the_gateway_is_found_in_its_log() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os(CHILD).is_some() {
        return fail_in_every_way();
    }
    let child = Command::new(std::env::current_exe()?)
        .args(["--exact", "every_fault_of_the_gateway_is_found_in_its_log", "--nocapture"])
        .env(CHILD, "1")
        .env_remove("RUST_BACKTRACE")
        .output()?;
    let written = String::from_utf8(child.stderr)?;
    assert!(child.status.success(), "{written}");
    let found = growth::errors("velody-gateway", written.lines()).map_err(|why| format!("{why:?}"))?.0;
    let here = "backend/native/velody-gateway/tests/faults_in_log.rs";
    assert_eq!(
        found,
        [
            (format!("velody-gateway: panic in {here}"), 1),
            ("velody-gateway: failure in task ack".to_owned(), 1),
            (format!("velody-gateway: error in {here}"), 2),
        ],
        "{written}"
    );
    Ok(())
}
