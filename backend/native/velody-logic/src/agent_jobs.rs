//! His agent's jobs, from `backend/agent_jobs.py`: what is said of documents that were not stored, and which job may begin beside which.

use std::collections::BTreeMap;

/// So many jobs at once.
pub const AT_ONCE: usize = 6;
/// So long what reads his mail or calendar, waiting for its turn, keeps other work from beginning; a longer wait holds nobody back.
pub const FIRST_TURN_S: f64 = 300.0;

/// What is said when not all documents were stored; empty when they were. `outcomes`: what came of each, by where it went.
pub fn placement_problem(places: &BTreeMap<String, String>, files: bool) -> &'static str {
    let came = |what: &str| places.values().any(|outcome| outcome == what);
    if came("unsure") {
        if files {
            "문서가 모두 저장됐는지 확인하지 못했어요."
        } else {
            "문서가 저장됐는지 확인하지 못했어요."
        }
    } else if came("not done") || came("partly") {
        if files || came("partly") { "일부 문서를 저장하지 못했어요." } else { "문서를 저장하지 못했어요." }
    } else {
        ""
    }
}

/// Another job, as it decides whether one may begin.
pub struct Other {
    pub private: bool,
    /// Whether its box may still be there.
    pub runs: bool,
    /// Whether it is to run and has not begun.
    pub waiting: bool,
    pub at: f64,
}

/// Two boxes that run at the same time are not wholly apart: what reads his mail or calendar runs beside nothing else, and no box starts
/// while one nobody knows any more may still run (`strays`). Nor does it wait behind what comes later: for its first `FIRST_TURN_S` of
/// waiting nothing else begins, and a later one of its kind yields to it. Kept waiting longer than that by a long run, it no longer holds
/// other work back.
pub fn may_launch(private: bool, at: f64, strays: bool, others: &[Other], now: f64) -> bool {
    !strays
        && !others.iter().any(|other| other.runs && (private || other.private))
        && !others.iter().any(|other| other.waiting && other.private && other.at < at && now - other.at < FIRST_TURN_S)
}

#[cfg(test)]
mod tests {
    use super::{Other, may_launch};

    #[test]
    fn what_reads_his_mail_runs_beside_nothing() {
        let other = |private, runs, waiting, at| [Other { private, runs, waiting, at }];
        assert!(may_launch(false, 10.0, false, &other(false, true, false, 1.0), 11.0));
        assert!(!may_launch(true, 10.0, false, &other(false, true, false, 1.0), 11.0));
        assert!(!may_launch(false, 10.0, false, &other(true, true, false, 1.0), 11.0));
        assert!(!may_launch(false, 10.0, true, &[], 11.0));
        assert!(!may_launch(false, 10.0, false, &other(true, false, true, 1.0), 11.0));
        assert!(may_launch(false, 10.0, false, &other(true, false, true, 1.0), 400.0));
    }
}
