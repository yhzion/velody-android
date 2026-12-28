//! When she may speak and what stands on the phone while he still goes on: what of G3 can be tried without other slices,
//! on a phone whose line is a pipe and a clock that the test moves.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::Value;
use tokio::io::{AsyncReadExt, DuplexStream};
use tokio::task::LocalSet;
use velody_gateway::config::Config;
use velody_gateway::deps::Deps;
use velody_gateway::gateway::Core;
use velody_gateway::handover::{Handed, Sentence};
use velody_gateway::phone::{Phone, PhoneRef};
use velody_gateway::spawn::Tasks;
use velody_gateway::{line, speak};
use velody_serve::socket::{self, Incoming, Limits};
use velody_serve::{Cancel, Chance, Clock, Ids, Stop};

/// A phone, the clock of its gateway and the far end of its line.
async fn phone(deps: Deps) -> Result<(PhoneRef, Clock, DuplexStream, Incoming), Stop> {
    let clock = Clock::by_hand(1000.0, 1.0e9);
    let core = Core::new(Config::read()?, clock.clone(), Ids::Random, Chance::Random, deps).map_err(|why| Stop::Failed(why.into()))?;
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let limits = Limits { ping_every: 1.0e6, ..Limits::new(1 << 16) };
    let (socket, incoming) = socket::open(ours, limits, clock.clone(), &Cancel::new()).await;
    let state = line::State { socket, aecho_declared: false };
    let phone = Rc::new(RefCell::new(Phone::new(core, "test".to_owned(), state, &Cancel::new())));
    Ok((phone, clock, theirs, incoming))
}

/// The next message the phone is sent.
async fn sent(wire: &mut DuplexStream) -> Result<Value, Stop> {
    let [_, short] = [wire.read_u8().await?, wire.read_u8().await?];
    let length = if short == 126 { usize::from(wire.read_u16().await?) } else { usize::from(short) };
    let mut payload = vec![0; length];
    wire.read_exact(&mut payload).await?;
    Ok(serde_json::from_slice(&payload)?)
}

/// An answer that waits for him, as a task of its own. Set when it may be spoken.
fn answer(tasks: &Tasks, phone: &PhoneRef) -> Rc<Cell<bool>> {
    let may = Rc::new(Cell::new(false));
    let (phone, set) = (Rc::clone(phone), Rc::clone(&may));
    tasks.spawn("answer", |_| async move {
        speak::let_boss_finish(&phone, f64::INFINITY).await?;
        set.set(true);
        Ok::<(), Stop>(())
    });
    may
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn she_does_not_speak_into_his_sentence_and_noise_does_not_hold_her_up_for_ever() -> Result<(), Stop> {
    LocalSet::new()
        .run_until(async {
            let (phone, clock, _wire, _incoming) = phone(Deps::default()).await?;
            let tasks = Tasks::new(&Cancel::new());
            {
                let mut phone = phone.borrow_mut();
                phone.aecho = true;
                phone.vad.active = true;
            }

            // a sound without words: PATIENCE_S
            let may = answer(&tasks, &phone);
            clock.sleep(4.9).await;
            assert!(!may.get(), "she began to speak into a sound that may be his sentence");
            clock.sleep(0.3).await;
            assert!(may.get(), "a sound without words held her up");

            // somebody talks on: TALK_S
            let may = answer(&tasks, &phone);
            for _ in 0..29 {
                phone.borrow_mut().words_at = clock.mono() + 0.01;
                clock.sleep(0.5).await;
            }
            assert!(!may.get(), "she spoke into words that were being recognised");
            clock.sleep(1.0).await;
            assert!(may.get(), "a television that talks on held her up for ever");

            // he has finished
            let may = answer(&tasks, &phone);
            clock.sleep(1.0).await;
            assert!(!may.get());
            phone.borrow_mut().vad.active = false;
            clock.sleep(0.1).await;
            assert!(may.get(), "she went on waiting after he had finished");
            Ok(())
        })
        .await
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn words_that_are_still_on_their_way_hold_the_voice_that_reads_a_question() -> Result<(), Stop> {
    LocalSet::new()
        .run_until(async {
            let (phone, _clock, _wire, _incoming) = phone(Deps::default()).await?;
            let handed = Handed::new("승인".to_owned(), 1.0, false, &Sentence::default());
            phone.borrow_mut().taking.push(Rc::clone(&handed));
            assert!(phone.borrow().words_on_their_way(None), "words handed over and not passed on");
            assert!(!phone.borrow().words_on_their_way(Some(&handed)), "the request does not wait for itself");
            handed.withdraw();
            assert!(!phone.borrow().words_on_their_way(None), "words that are taken back are not waited for");
            Ok(())
        })
        .await
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_correction_that_comes_late_does_not_replace_a_newer_caption() -> Result<(), Stop> {
    LocalSet::new()
        .run_until(async {
            let clock_of_polish = Clock::by_hand(0.0, 0.0);
            let deps = Deps {
                polish: Some(Rc::new(move |text: String, _lines| {
                    let clock = clock_of_polish.clone();
                    Box::pin(async move {
                        clock.sleep(1.0).await;
                        Ok(format!("{text}!"))
                    })
                })),
                ..Deps::default()
            };
            let (phone, clock, mut wire, _incoming) = phone(deps).await?;
            let handed = Handed::new("불".to_owned(), 1.0, false, &Sentence::default());

            speak::show_said(&phone, "불 켜", Some(Rc::clone(&handed))).await?;
            assert_eq!(sent(&mut wire).await?["seq"], 1);
            // he went on: the whole takes the place of its first half
            speak::show_said(&phone, "불 켜 줘", Some(Rc::clone(&handed))).await?;
            assert_eq!(sent(&mut wire).await?["seq"], 1);
            speak::show_said(&phone, "날씨", None).await?;
            assert_eq!(sent(&mut wire).await?["seq"], 2);
            // the older one is not taken down any more
            speak::unshow_said(&phone, Some(handed)).await?;
            clock.sleep(2.0).await;
            let corrected = sent(&mut wire).await?;
            assert_eq!((corrected["text"].as_str(), corrected["seq"].as_i64()), (Some("날씨!"), Some(2)));
            speak::show_said(&phone, "끝", None).await?;
            assert_eq!(sent(&mut wire).await?["text"], "끝", "an older caption was corrected over a newer one");
            Ok(())
        })
        .await
}
