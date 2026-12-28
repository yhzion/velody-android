//! What the judge in the sealed world cannot play: a request that is taken back while a job is written down.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use tokio::task::LocalSet;
use velody_gateway::agent_jobs::{self, Job};
use velody_gateway::config::Config;
use velody_gateway::deps::Deps;
use velody_gateway::gateway::Core;
use velody_gateway::spawn::Tasks;
use velody_serve::{Cancel, Chance, Clock, Ids};

fn heard_job() -> Job {
    Job {
        id: "0101-000000-0001".to_owned(),
        order: "일".to_owned(),
        device: String::new(),
        tabs: false,
        agreed: false,
        at: 1.0,
        state: "done".to_owned(),
        ended: 2.0,
        told: false,
        chore: false,
        private: false,
        launched: true,
        result: String::new(),
        work: String::new(),
        came: serde_json::Map::new(),
        files: Vec::new(),
        places: indexmap::IndexMap::new(),
        acts: Vec::new(),
        waits: String::new(),
        looked: 0.0,
        gone: false,
    }
}

/// He has heard the news and says something else at once, while another job holds the table: who asked is gone at once,
/// and that he has been told is written down all the same, or he would hear it again after a restart.
#[tokio::test(flavor = "current_thread")]
async fn told_is_written_down_although_who_asked_is_cancelled() {
    let room = std::env::temp_dir().join(format!("velody-jobs-test-{}", std::process::id()));
    let mut config = Config::read().expect("surroundings");
    config.agent_state = room.join("state");
    config.agent_run = room.join("run");
    let folder = config.agent_state.join("jobs/0101-000000-0001");
    std::fs::create_dir_all(&folder).expect("a folder");
    let core = Core::new(config, Clock::system(), Ids::Random, Chance::Random, Deps::default()).expect("a gateway");
    let job = Rc::new(RefCell::new(heard_job()));
    LocalSet::new()
        .run_until(async {
            let place = core.jobs.borrow().lock.enter();
            let held = place.await;
            let tasks = Tasks::new(&Cancel::new());
            let asker = tasks.spawn("asks", {
                let (core, job) = (Rc::clone(&core), Rc::clone(&job));
                move |_| async move { agent_jobs::told(&core, &job).await }
            });
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            asker.cancel();
            tokio::time::timeout(Duration::from_secs(5), asker.done()).await.expect("who asked does not wait for the table");
            drop(held);
            let place = core.jobs.borrow().lock.enter();
            drop(place.await);
        })
        .await;
    let written = std::fs::read_to_string(folder.join("job.json")).expect("written down");
    std::fs::remove_dir_all(&room).expect("removed");
    assert!(written.contains(r#""told": true"#), "{written}");
}
