//! A request of his and the tasks that work for it: what Python gets from `ContextVar` and `Task.cancel`.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use tokio::task::{LocalSet, yield_now};
use velody_gateway::handover::{Handed, Sentence};
use velody_gateway::spawn::{self, Tasks};
use velody_logic::handover::Said;
use velody_serve::{Cancel, Stop, Turnstile, until};

#[tokio::test(flavor = "current_thread")]
async fn a_request_taken_back_ends_what_works_for_it_and_what_that_started() {
    LocalSet::new()
        .run_until(async {
            let tasks = Rc::new(Tasks::new(&Cancel::new()));
            let sentence = Sentence::default();
            let handed = Handed::new("불 켜".to_owned(), 1.0, false, &sentence);
            let left = Rc::new(Cell::new(false));
            let child = Rc::new(RefCell::new(None));
            tasks.spawn("take", {
                let (tasks, handed, left, child) = (Rc::clone(&tasks), Rc::clone(&handed), Rc::clone(&left), Rc::clone(&child));
                |cancel| async move {
                    handed.enter()?;
                    tasks.spawn("caption", move |cancel| async move {
                        let same = spawn::current().is_some_and(|now| Rc::ptr_eq(&now, &handed));
                        let over = handed.sentence_over(&cancel).await;
                        *child.borrow_mut() = Some((same, over.is_err()));
                        Ok::<(), Stop>(())
                    });
                    until(&cancel, std::future::pending::<()>()).await?;
                    left.set(true);
                    Ok(())
                }
            });
            for _ in 0..3 {
                yield_now().await;
            }
            assert!(child.borrow().is_none(), "the child waits for the sentence");
            assert!(spawn::current().is_none(), "the request stays in its tasks");
            handed.withdraw();
            handed.gone().await;
            for _ in 0..3 {
                yield_now().await;
            }
            assert_eq!(*child.borrow(), Some((true, true)), "the child worked for the request and heard that it was taken back");
            assert!(!left.get(), "the task of the request did not go on");
            assert!(handed.enter().is_err(), "nothing works for it any more");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn one_sentence_is_acted_on_once_and_what_was_heard_is_seen_by_who_follows() {
    LocalSet::new()
        .run_until(async {
            let tasks = Tasks::new(&Cancel::new());
            let sentence = Sentence::default();
            let first = Handed::new("하나".to_owned(), 1.0, false, &sentence);
            let said = Rc::new(RefCell::new(Said { text: "네, 켰어요.".to_owned(), ..Said::default() }));
            tasks.spawn("take", {
                let (first, said) = (Rc::clone(&first), Rc::clone(&said));
                |_| async move {
                    first.enter()?;
                    first.rule.borrow_mut().words = "하나".to_owned();
                    first.speaks(&said)?;
                    Ok(())
                }
            });
            first.gone().await;
            for _ in 0..3 {
                yield_now().await;
            }
            let next = first.goes_on("둘".to_owned(), false);
            next.rule.borrow_mut().words = "둘".to_owned();
            said.borrow_mut().give();
            assert!(first.withdrawn() && !next.is_over());
            assert_eq!(next.all_words(), "하나 둘");
            assert!(next.answers().first().is_some_and(|heard| heard.borrow().given()), "it reads how far he has heard it now");
            next.settle();
            assert!(next.is_over());
            let again = Handed::new("둘".to_owned(), 2.0, false, &sentence);
            again.settle();
            assert!(again.withdrawn(), "a second request of the same sentence is not acted on");
        })
        .await;
}

/// A task started another way would know no request: nothing of it would be held back or ended.
#[test]
fn nothing_else_starts_a_task() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut folders = vec![source.clone()];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("the sources") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path == source.join("spawn.rs") {
                continue;
            }
            for line in fs::read_to_string(&path).expect("a source").lines().filter(|line| !line.trim_start().starts_with("//")) {
                if ["TaskSet", "sys::local", "sys::task(", "spawn_local", "tokio::spawn", "JoinSet"].iter().any(|way| line.contains(way)) {
                    found.push(format!("{}: {line}", path.display()));
                }
            }
        }
    }
    assert!(found.is_empty(), "start it through spawn::Tasks: {found:#?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_cancel_is_heard_once_where_the_task_waits_and_its_clean_up_waits_whole() {
    LocalSet::new()
        .run_until(async {
            let tasks = Rc::new(Tasks::new(&Cancel::new()));
            let seen = Rc::new(RefCell::new(Vec::new()));
            let note = |word: &'static str| {
                let seen = Rc::clone(&seen);
                move || seen.borrow_mut().push(word)
            };
            let (child_over, cleaned, after) = (note("child over"), note("cleaned"), note("after"));
            let task = tasks.spawn("asks", {
                let tasks = Rc::clone(&tasks);
                |_| async move {
                    let child = tasks.spawn("child", |_| async move {
                        let ended = spawn::wait(std::future::pending::<()>()).await;
                        spawn::wait(yield_now()).await?; // a clean-up that takes a moment
                        child_over();
                        Ok(ended?)
                    });
                    let ended = spawn::join(&child).await;
                    spawn::wait(yield_now()).await?;
                    cleaned();
                    ended?;
                    after();
                    Ok(())
                }
            });
            yield_now().await;
            yield_now().await;
            task.cancel();
            task.done().await;
            assert_eq!(*seen.borrow(), ["child over", "cleaned"]);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_taken_back_at_the_end_of_its_sentence_keeps_its_clean_up() {
    LocalSet::new()
        .run_until(async {
            let tasks = Rc::new(Tasks::new(&Cancel::new()));
            let sentence = Sentence::default();
            let handed = Handed::new("불 켜".to_owned(), 1.0, false, &sentence);
            let cleaned = Rc::new(Cell::new(false));
            let helper = Rc::new(RefCell::new(None));
            tasks.spawn("take", {
                let (tasks, handed, cleaned, helper) = (Rc::clone(&tasks), Rc::clone(&handed), Rc::clone(&cleaned), Rc::clone(&helper));
                |_| async move {
                    handed.enter()?;
                    // as `_handle`: a task of the request that is not entered in it, cancelled by the one that waits for it
                    let task = tasks.spawn("handle", move |_| async move {
                        let ended = velody_gateway::handover::sentence_over(&Cancel::new()).await;
                        spawn::wait(yield_now()).await?; // a clean-up that takes a moment
                        cleaned.set(true);
                        Ok(ended?)
                    });
                    *helper.borrow_mut() = Some(task.clone());
                    Ok(spawn::join(&task).await?)
                }
            });
            for _ in 0..3 {
                yield_now().await;
            }
            handed.withdraw();
            handed.gone().await;
            let helper = helper.borrow().clone().expect("started");
            helper.done().await;
            assert!(cleaned.get(), "what follows the sentence ran to its end");
        })
        .await;
}

/// The older request is done and has let go her voice, but who waited for it has not run yet: the next request lets it.
#[tokio::test(flavor = "current_thread")]
async fn the_next_request_does_not_overtake_who_waits_for_what_the_older_one_has_let_go() {
    LocalSet::new()
        .run_until(async {
            let tasks = Tasks::new(&Cancel::new());
            let handed = Handed::new("불 켜".to_owned(), 1.0, false, &Sentence::default());
            let (voice, order) = (Turnstile::default(), Rc::new(RefCell::new(Vec::new())));
            let had = voice.enter().await;
            let worked = tasks.spawn("answer", {
                let handed = Rc::clone(&handed);
                |_| async move { Ok(handed.enter()?) }
            });
            worked.done().await;
            tasks.spawn("song's end", {
                let (voice, order) = (voice.clone(), Rc::clone(&order));
                |_| async move {
                    let _turn = voice.enter().await;
                    order.borrow_mut().push("song's end");
                    Ok(())
                }
            });
            yield_now().await;
            let next = tasks.spawn("next request", {
                let order = Rc::clone(&order);
                |_| async move {
                    handed.withdraw();
                    drop(had);
                    handed.gone().await;
                    order.borrow_mut().push("next request");
                    Ok(())
                }
            });
            next.done().await;
            assert_eq!(*order.borrow(), ["song's end", "next request"]);
        })
        .await;
}
