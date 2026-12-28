//! Check the SQL actually executed by the store, not a second copy of each query.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::json;

use crate::sched::{Runner, test_job, test_runner};
use crate::store::{self, Event, reads};

struct Plan {
    sql: String,
    steps: Vec<String>,
}

fn observe(run: &Runner, work: impl FnOnce()) -> Vec<Plan> {
    let statements = Arc::new(Mutex::new(BTreeSet::new()));
    let seen = Arc::clone(&statements);
    run.with(|conn| {
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: TraceEvent<'_>| {
                if let TraceEvent::Stmt(stmt, _) = event {
                    seen.lock().unwrap().insert(stmt.sql().into_owned());
                }
            }),
        )?;
        Ok(())
    })
    .unwrap();
    work();
    run.with(|conn| {
        conn.trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)?;
        let mut plans = Vec::new();
        for sql in std::mem::take(&mut *statements.lock().unwrap()) {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let mut rows = stmt.raw_query();
            let mut steps = Vec::new();
            while let Some(row) = rows.next()? {
                steps.push(row.get(3)?);
            }
            plans.push(Plan {
                sql: sql
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase(),
                steps,
            });
        }
        Ok(plans)
    })
    .unwrap()
}

fn require_seek(plans: &[Plan], operation: &str, table: &str, constraint: &str) {
    let search = format!("SEARCH {table} USING ");
    let mut found = false;
    for plan in plans.iter().filter(|p| p.sql.starts_with(operation)) {
        for step in &plan.steps {
            let mut words = step.split_whitespace();
            if words.next() == Some("SCAN") && words.next() == Some(table) {
                panic!("full scan in {}: {step}", plan.sql);
            }
            if step.starts_with(&search) && step.contains(constraint) && !step.contains("AUTOMATIC")
            {
                found = true;
            }
        }
    }
    assert!(found, "no indexed {table} {constraint} for {operation}");
}

#[test]
fn prune_seeks_expired_news_retries_and_each_jobs_children() {
    let (run, _home) = test_runner("prune-plan");
    let id = test_job(&run, "expired", 0);
    run.with(|conn| {
        conn.execute(
            "UPDATE jobs SET state='succeeded', ended_at=?1, told_at=?1 WHERE id=?2",
            ["2000-01-01T00:00:00Z", &id],
        )?;
        Ok(())
    })
    .unwrap();
    let plans = observe(&run, || assert!(super::prune(&run)));
    require_seek(&plans, "delete from news", "news", "(at<?)");
    require_seek(&plans, "select max(seq)", "news", "(job=?)");
    // The outer job walk is ordered by id. The lookup for each candidate must not scan.
    require_seek(&plans, "select", "r", "(retry_of=?)");
    for table in ["news", "attempts", "effects", "slots", "order_keys"] {
        require_seek(&plans, &format!("delete from {table}"), table, "(job=?)");
    }
    require_seek(&plans, "delete from jobs", "jobs", "(id=?)");
    run.with(|conn| {
        assert!(matches!(store::get(conn, &id), Err(store::Error::NotFound)));
        Ok(())
    })
    .unwrap();
}

#[test]
fn job_history_and_news_cursor_do_not_walk_unrelated_rows() {
    let (run, _home) = test_runner("read-plan");
    let id = test_job(&run, "history", 0);
    let plans = observe(&run, || {
        run.with(|conn| {
            store::get(conn, &id)?;
            let news = reads::news(conn, 0, 1)?.unwrap();
            assert_eq!(news.first().unwrap().seq, 1);
            Ok(())
        })
        .unwrap();
    });
    for table in ["attempts", "effects", "slots"] {
        require_seek(&plans, "select", table, "(job=?)");
    }
    require_seek(&plans, "select", "news", "(rowid>?)");
}

#[test]
fn repeated_retry_finds_the_existing_job_by_its_source() {
    let (run, _home) = test_runner("retry-plan");
    let id = test_job(&run, "retry", 0);
    let apply = |version, event| {
        run.with(|conn| store::apply(conn, &run.settings.prefix, &id, version, event))
            .unwrap()
    };
    apply(
        1,
        Event::Start {
            resource: "gpu0".into(),
        },
    );
    apply(2, Event::read("exit_fatal", json!({"attempt": 1})).unwrap());
    let retry = apply(3, Event::UserRetry {}).id.unwrap();
    let plans = observe(&run, || {
        let again = apply(3, Event::UserRetry {});
        assert!(again.already);
        assert_eq!(again.id, Some(retry));
    });
    require_seek(&plans, "select id, state, version", "jobs", "(retry_of=?)");
}
