//! What the two servers rely on: order, cancel, clean-up, full queues and a clock that a person can set.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::future::{pending, ready};
use std::io;
use std::rc::Rc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::{LocalSet, yield_now};
use tokio::time::advance;
use velody_serve::{Cancel, Cancelled, Chance, Clock, Ids, Queue, TaskSet, Turnstile, WhenFull, ask, until};

thread_local! {
    static SAID: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn report(line: fmt::Arguments<'_>) {
    SAID.with_borrow_mut(|said| said.push(line.to_string()));
}

fn tasks() -> TaskSet {
    TaskSet::new(&Cancel::new(), report)
}

/// Lets everything that can run, run.
async fn settle() {
    for _ in 0..64 {
        yield_now().await;
    }
}

type Log<T> = Rc<RefCell<Vec<T>>>;

#[tokio::test(start_paused = true)]
async fn the_wall_clock_jumps_back_and_a_sleeper_wakes_when_it_should() {
    LocalSet::new()
        .run_until(async {
            let clock = Clock::by_hand(1000.0, 5000.0);
            let set = tasks();
            let sleeping = clock.clone();
            let sleeper = set.spawn("sleeper", |_| async move {
                sleeping.sleep_until(1010.0).await;
                Ok(())
            });
            settle().await;
            advance(Duration::from_millis(9900)).await;
            clock.clone().jump(-3600.0);
            settle().await;
            assert!(!sleeper.is_done());
            assert!((clock.mono() - 1009.9).abs() < 0.01, "{}", clock.mono());
            assert!((clock.wall() - 1409.9).abs() < 0.01, "{}", clock.wall());
            advance(Duration::from_millis(200)).await;
            settle().await;
            assert!(sleeper.is_done());
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_sleep_of_nothing_lets_the_others_run_and_a_limit_ends_a_wait() {
    LocalSet::new()
        .run_until(async {
            let clock = Clock::by_hand(50.0, 0.0);
            let set = tasks();
            let other = set.spawn("other", |_| ready(Ok(())));
            clock.sleep(-1.0).await;
            assert!(other.is_done());
            assert_eq!(clock.mono().to_bits(), 50.0_f64.to_bits(), "time moved");
            assert_eq!(clock.timeout(0.0, ready(7)).await.ok(), Some(7));
            assert!(clock.timeout(30.0, pending::<()>()).await.is_err());
            assert!((clock.mono() - 80.0).abs() < 0.01, "{}", clock.mono());
        })
        .await;
}

#[test]
fn the_system_clocks_are_the_ones_python_reads() {
    let clock = Clock::system();
    assert!(clock.wall() > 1_700_000_000.0);
    // Far from zero, or "0.0 was long ago" would not hold.
    assert!(clock.mono() > 1.0);
    clock.jump(-1000.0);
    assert!(clock.wall() < Clock::system().wall() - 999.0);
}

#[tokio::test]
async fn what_is_ready_wins_over_a_cancel_and_what_must_wait_does_not() {
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(until(&cancel, ready(7)).await, Ok(7));
    assert_eq!(until(&cancel, pending::<()>()).await, Err(Cancelled));
    assert_eq!(until(&cancel.child_token(), yield_now()).await, Err(Cancelled));
}

#[tokio::test]
async fn a_cancel_between_two_awaits_is_heard_at_the_next_and_the_clean_up_still_waits() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let log: Log<&str> = Log::default();
            let (step, stepped) = oneshot::channel::<()>();
            let (clean, cleaned) = oneshot::channel::<()>();
            let seen = Rc::clone(&log);
            let task = set.spawn("two", |cancel| async move {
                stepped.await?; // shielded: a cancel does not end it
                seen.borrow_mut().push("first");
                if until(&cancel, pending::<()>()).await.is_err() {
                    cleaned.await?; // as in `finally`
                    seen.borrow_mut().push("cleaned");
                }
                Ok(())
            });
            settle().await;
            task.cancel();
            settle().await;
            assert!(log.borrow().is_empty());
            assert!(step.send(()).is_ok());
            settle().await;
            assert_eq!(*log.borrow(), ["first"]);
            assert!(!task.is_done());
            assert!(clean.send(()).is_ok());
            task.done().await;
            assert_eq!(*log.borrow(), ["first", "cleaned"]);
        })
        .await;
}

#[tokio::test]
async fn an_answer_that_came_together_with_the_cancel_is_not_acted_on() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let got: Log<Option<u32>> = Log::default();
            let (answer, answered) = oneshot::channel();
            let seen = Rc::clone(&got);
            let task = set.spawn("waiter", |cancel| async move {
                let out = until(&cancel, answered).await;
                seen.borrow_mut().push(out.ok().and_then(Result::ok));
                Ok(())
            });
            settle().await;
            assert!(answer.send(5).is_ok());
            task.cancel();
            task.done().await;
            assert_eq!(*got.borrow(), [None]);
        })
        .await;
}

#[tokio::test]
async fn the_turn_goes_in_the_order_of_the_calls_not_of_the_first_poll() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let line = Turnstile::default();
            let order: Log<u32> = Log::default();
            let inside = Rc::new(Cell::new(false));
            let places: Vec<_> = (0..200_u32).map(|n| (n, line.enter())).collect();
            for (n, place) in places.into_iter().rev() {
                let (order, inside) = (Rc::clone(&order), Rc::clone(&inside));
                set.spawn("in line", |_| async move {
                    let _turn = place.await;
                    assert!(!inside.replace(true), "two have the turn");
                    yield_now().await; // held across an await
                    order.borrow_mut().push(n);
                    inside.set(false);
                    Ok(())
                });
            }
            set.join().await;
            assert_eq!(*order.borrow(), (0..200).collect::<Vec<_>>());
            assert!(!line.locked());
            assert!(SAID.with_borrow(Vec::is_empty), "{:?}", SAID.take());
        })
        .await;
}

#[tokio::test]
async fn a_waiter_that_is_dropped_or_cancelled_leaves_its_place() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let line = Turnstile::default();
            let first = line.enter().await;
            let never_asked = line.enter();
            let (cancelled, last) = (line.enter(), line.enter());
            let cut = set.spawn("cancelled", |cancel| async move {
                let _turn = until(&cancel, cancelled).await?;
                Ok(())
            });
            let got = set.spawn("last", |_| async move {
                drop(last.await);
                Ok(())
            });
            settle().await;
            drop(never_asked);
            cut.cancel();
            cut.done().await;
            assert!(line.locked() && !got.is_done());
            drop(first);
            settle().await;
            assert!(got.is_done());
            assert!(!line.locked());
        })
        .await;
}

/// As `asyncio.Lock`: between one speaker and the next nobody speaks, and the phone shows that she listens.
#[tokio::test]
async fn between_two_turns_the_line_is_not_locked() {
    let line = Turnstile::default();
    let first = line.enter().await;
    let next = line.enter();
    assert!(line.locked());
    drop(first);
    assert!(!line.locked());
    let next = next.await;
    assert!(line.locked());
    drop(next);
    assert!(!line.locked());
}

#[tokio::test]
async fn a_turn_that_was_given_to_one_cancelled_before_it_ran_goes_to_the_next() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let line = Turnstile::default();
            let first = line.enter().await;
            let (second, third) = (line.enter(), line.enter());
            let taken = Rc::new(Cell::new(false));
            let seen = Rc::clone(&taken);
            let cut = set.spawn("second", |cancel| async move {
                let _turn = until(&cancel, second).await?;
                seen.set(true);
                Ok(())
            });
            let next = set.spawn("third", |_| async move {
                drop(third.await);
                Ok(())
            });
            settle().await;
            drop(first); // the second is woken, and cancelled before it runs
            cut.cancel();
            settle().await;
            assert!(next.is_done() && !taken.get());
        })
        .await;
}

#[tokio::test]
async fn a_failure_or_a_panic_is_reported_by_name_and_the_others_go_on() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let done = Rc::new(Cell::new(false));
            set.spawn("sky", |_| async { panic!("made by the test") });
            set.spawn(format!("{}/answer", "phone"), |_| async { Err(io::Error::other("disk full").into()) });
            set.spawn("stopped", |_| async { Err(Cancelled.into()) });
            let seen = Rc::clone(&done);
            set.spawn("fine", |_| async move {
                yield_now().await;
                seen.set(true);
                Ok(())
            });
            set.join().await;
            assert!(done.get());
            assert_eq!(SAID.take(), ["task sky panicked", "task phone/answer: disk full"]);
        })
        .await;
}

#[tokio::test]
async fn cancel_and_join_waits_for_the_clean_ups_and_what_has_not_begun_never_runs() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let log: Log<&str> = Log::default();
            let seen = Rc::clone(&log);
            set.spawn("begun", |cancel| async move {
                seen.borrow_mut().push("begun");
                if until(&cancel, pending::<()>()).await.is_err() {
                    yield_now().await;
                    seen.borrow_mut().push("cleaned");
                }
                Ok(())
            });
            settle().await;
            let seen = Rc::clone(&log);
            set.spawn("not begun", |_| async move {
                seen.borrow_mut().push("ran");
                Ok(())
            });
            set.cancel_and_join().await;
            assert_eq!(*log.borrow(), ["begun", "cleaned"]);
            // The set stays cancelled.
            let seen = Rc::clone(&log);
            set.spawn("late", |_| async move {
                seen.borrow_mut().push("late");
                Ok(())
            })
            .done()
            .await;
            assert_eq!(*log.borrow(), ["begun", "cleaned"]);
        })
        .await;
}

#[tokio::test]
async fn one_task_its_set_or_the_parent_can_be_cancelled_and_a_dropped_set_is() {
    LocalSet::new()
        .run_until(async {
            let parent = Cancel::new();
            let (ours, other, dropped) = (TaskSet::new(&parent, report), tasks(), tasks());
            let waiting = |set: &TaskSet| {
                set.spawn("waiting", |cancel| async move {
                    until(&cancel, pending::<()>()).await?;
                    Ok(())
                })
            };
            let (one, two, theirs, lost) = (waiting(&ours), waiting(&ours), waiting(&other), waiting(&dropped));
            settle().await;
            one.cancel();
            settle().await;
            assert!(one.is_done() && !two.is_done());
            parent.cancel();
            drop(dropped);
            settle().await;
            assert!(two.is_done() && lost.is_done() && !theirs.is_done());
        })
        .await;
}

tokio::task_local! {
    static REQUEST: u32;
}

#[tokio::test]
async fn join_waits_for_what_a_task_started_and_a_task_can_carry_its_request() {
    LocalSet::new()
        .run_until(async {
            let set = Rc::new(tasks());
            let got: Log<u32> = Log::default();
            let (inner, seen) = (Rc::clone(&set), Rc::clone(&got));
            set.spawn("outer", |_| {
                REQUEST.scope(7, async move {
                    yield_now().await;
                    let request = REQUEST.get();
                    inner.spawn("inner", |_| async move {
                        yield_now().await;
                        seen.borrow_mut().push(request);
                        Ok(())
                    });
                    Ok(())
                })
            });
            set.join().await;
            assert_eq!(*got.borrow(), [7]);
        })
        .await;
}

#[test]
fn a_full_queue_refuses_or_drops_the_oldest_as_the_call_says() {
    let queue = Queue::bounded(2);
    assert_eq!(queue.put(1, WhenFull::DropOldest), None);
    assert_eq!(queue.put(2, WhenFull::Refuse), None);
    assert_eq!(queue.put(3, WhenFull::Refuse), Some(3));
    assert_eq!(queue.put(4, WhenFull::DropOldest), Some(1));
    assert_eq!((queue.try_get(), queue.clone().try_get()), (Some(2), Some(4)));
    assert!(queue.is_empty() && queue.try_get().is_none());
    let endless = Queue::unbounded();
    assert!((0..10_000).all(|n| endless.put(n, WhenFull::Refuse).is_none()));
    assert_eq!(endless.try_get(), Some(0));
}

#[tokio::test]
async fn every_waiter_gets_one_and_a_cancelled_one_takes_none_along() {
    LocalSet::new()
        .run_until(async {
            let set = tasks();
            let queue: Queue<u32> = Queue::unbounded();
            let got: Log<(&str, u32)> = Log::default();
            let take = |name: &'static str| {
                let (queue, got) = (queue.clone(), Rc::clone(&got));
                set.spawn(name, |cancel| async move {
                    let item = until(&cancel, queue.get()).await?;
                    got.borrow_mut().push((name, item));
                    Ok(())
                })
            };
            let (a, b) = (take("a"), take("b"));
            settle().await;
            assert!(queue.put(1, WhenFull::Refuse).is_none() && queue.put(2, WhenFull::Refuse).is_none());
            a.done().await;
            b.done().await;
            assert_eq!(got.take(), [("a", 1), ("b", 2)]);

            let (cut, next) = (take("cut"), take("next"));
            settle().await;
            assert!(queue.put(3, WhenFull::Refuse).is_none()); // wakes the first waiter
            cut.cancel();
            settle().await;
            assert!(next.is_done());
            assert_eq!(got.take(), [("next", 3)]);
        })
        .await;
}

#[tokio::test]
async fn a_question_to_the_loop_gets_one_answer_or_none() {
    LocalSet::new()
        .run_until(async {
            let (to_loop, mut questions) = mpsc::channel::<(u32, oneshot::Sender<u32>)>(1);
            let set = tasks();
            set.spawn("loop", |_| async move {
                while let Some((n, answer)) = questions.recv().await {
                    if n == 0 {
                        break; // the question is dropped, and the loop ends
                    }
                    assert!(answer.send(n * 2).is_ok());
                }
                Ok(())
            });
            assert_eq!(ask(&to_loop, |answer| (21, answer)).await, Some(42));
            assert_eq!(ask(&to_loop, |answer| (0, answer)).await, None);
            set.join().await;
            assert_eq!(ask(&to_loop, |answer| (21, answer)).await, None);
        })
        .await;
}

#[test]
fn ids_and_chance_have_a_fixed_form_for_tests() -> Result<(), Box<dyn std::error::Error>> {
    let ids = Ids::Counted(Default::default());
    assert_eq!(ids.hex(12)?, "000000000001");
    assert_eq!(ids.clone().hex(6)?, "000002");
    let first = Chance::First;
    assert_eq!(first.choice(&["a", "b"])?, Some(&"a"));
    assert_eq!(first.sample(&[1, 2, 3], 2)?, [&1, &2]);
    assert_eq!(first.sample(&[1], 5)?, [&1]);
    assert_eq!(first.choice::<u8>(&[])?, None);
    Ok(())
}

#[test]
fn ids_and_chance_of_chance_differ_and_keep_their_form() -> Result<(), Box<dyn std::error::Error>> {
    let (one, two) = (Ids::Random.hex(25)?, Ids::Random.hex(25)?);
    assert!(one.len() == 25 && one.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{one}");
    assert_ne!(one, two);
    let all: Vec<u32> = (0..100).collect();
    let mut drawn: Vec<u32> = Chance::Random.sample(&all, 100)?.into_iter().copied().collect();
    assert_ne!(drawn, all);
    drawn.sort_unstable();
    assert_eq!(drawn, all);
    assert!(Chance::Random.choice(&all)?.is_some());
    Ok(())
}
