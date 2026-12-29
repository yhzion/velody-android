//! G11, what an answer may do: the checks (`actions.py`): `barred`, `own`, `check_dev`, `check_agent`, `may_read`,
//! `check_allow`, `check_job`, `check_memory`, `check_navigate`, `check_clear`, `check_song`, `wish`, `check_music`,
//! `check_decision`, `decide`, `withdraw`, `own_question`, `update_question`, `decline`, `update`, `no_update`.
//! Needs G8 and calls what it allows. What is decided is `velody_logic::actions::{checks, offers, songs}`; here what they
//! read is looked up, and what they say is done.

use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_logic::actions::words::{self, Proof};
use velody_logic::actions::{self as rules, checks, offers, songs, turns as turn_rules};
use velody_logic::answer::claims;
use velody_logic::means::{self, Means};
use velody_logic::memory::Role;
use velody_logic::py::{text, value};
use velody_logic::{consent, protocol, sys};
use velody_out::microsoft::Scope;
use velody_serve::Stop;
use velody_store::means::Settings;
use velody_store::memory::Memory;

use crate::actions::{ActionsRef, asking, dev, find, phones, play, songs as songs_ready};
use crate::answer::{Checked, Deed, Question, QuestionRef, Ready, Refused, Remake, TurnRef, mind};
use crate::deps::Later;
use crate::device::{Offer, OfferRef, Song};
use crate::gateway::Core;
use crate::passed::{About, Errand, JobRef, NavError, ShowWhat, SongError};
use crate::phone::{Answer, Button, PhoneRef};
use crate::shared::{AGREED, ALLOW, ALLOW_LABEL, APP_NEWS, DANCE_S, DANCES, HANDED_OVER, HANDED_S, NO_MODEL, UPDATE, UPDATE_LABEL, YES_NO};
use crate::spawn::{self, Tasks};
use crate::{agent_jobs, line, navigation, question, speak};

const LOG: &str = "velody.actions";
/// The stage says at once what of a wish cannot be done.
const WISH_S: f64 = 2.0;
/// So long the queue has to say that it has stopped something.
const STOPPED_S: f64 = 0.8;
const CLEARED: &str = "처음 화면으로 들어갈게요.";
const WAITS_FOR_TURN: &str = "맡겼다. 다른 일이 끝나야 시작할 수 있어서 차례를 기다리는 중. 아직 바꾸거나 보낸 것은 없다";
/// What the mind is told, to tell him.
const TOLD_IT_WAITS: &str =
    "에이전트에게 맡겼다. 아직 시작하지 못했다. 다른 일이 끝나야 시작할 수 있어서 차례를 기다린다. 보스가 다시 말할 필요는 없다";
const LISTEN: (&str, &str) = ("이대로 듣기", "이대로 틀어 줘");
const OTHERS: (&str, &str) = ("다른 곡으로", "다른 곡으로 골라 줘");
const LATER: (&str, &str) = ("나중에", "업데이트를 나중에 하기");

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The last order for his agent, and when (`time.time`).
    pub last_order: Option<(String, f64)>,
}

/// What an order does once it is his: the phone, the order, whether he has agreed to it, the button he pressed.
type Order = Rc<dyn Fn(PhoneRef, String, bool, Option<Answer>) -> Later<Result<bool, Refused>>>;

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn device_of(phone: &PhoneRef) -> String {
    phone.borrow().device.clone()
}

fn no(why: impl Into<String>) -> Refused {
    Refused::No(why.into())
}

fn failed(why: impl Into<String>) -> Stop {
    Stop::Failed(why.into().into())
}

fn broken(why: impl fmt::Debug) -> Stop {
    failed(format!("a rule of the actions failed: {why:?}"))
}

/// A rule's answer as a check gives it.
fn rule(why: rules::Wrong) -> Refused {
    match why {
        rules::Wrong::Refused(why) => Refused::No(why),
        other @ (rules::Wrong::Pattern(_)
        | rules::Wrong::Consent(_)
        | rules::Wrong::Answer(_)
        | rules::Wrong::Missing
        | rules::Wrong::NoButton
        | rules::Wrong::NotPressed
        | rules::Wrong::NoWish) => Refused::Stop(broken(other)),
    }
}

fn deed<F, Done>(does: F) -> Deed
where
    F: Fn(PhoneRef, Option<Answer>) -> Done + 'static,
    Done: Future<Output = Result<bool, Refused>> + 'static,
{
    Rc::new(move |phone, proof| Box::pin(does(phone, proof)))
}

fn ready(run: Deed) -> Ready {
    Ready { run, after_words: false, told: String::new(), done: String::new(), remake: None, propose: None, settled: false, aloud: false }
}

fn shared(question: Question) -> QuestionRef {
    Rc::new(RefCell::new(question))
}

fn button((label, answer): (&str, &str)) -> Button {
    Button { label: label.to_owned(), answer: answer.to_owned() }
}

/// A question of the code's own: what is at stake and the thing named in it.
fn asks(text: String, buttons: Vec<Button>, pressed: Vec<Option<Deed>>, kind: &str, told: &str) -> Question {
    let mut question = Question::new(text, buttons, pressed);
    kind.clone_into(&mut question.kind);
    told.clone_into(&mut question.told);
    question
}

fn settings(core: &Core) -> Settings<'_> {
    Settings { path: &core.config.means_file }
}

/// `company.reads`: whether his `name` ("mail", "calendar") is read somewhere, and he lets it be.
fn company_reads(core: &Core, name: &str) -> Result<bool, rules::Wrong> {
    let scope = Scope::ALL.into_iter().find(|scope| scope.name() == name).ok_or(rules::Wrong::Missing)?;
    core.accounts.company.reads(scope, || settings(core).reads_company(name)).map_err(|why| {
        // Python falls over a sign-in that it cannot read, with a `KeyError`
        tracing::warn!(target: LOG, "whether his {name} is read is not known: {why}");
        rules::Wrong::Missing
    })
}

/// The services she reads for him, as the settings of the app show them (`connectors.cards`).
fn connector_cards(core: &Core, device: &str) -> Result<Vec<Value>, Stop> {
    core.accounts.connectors.cards(device, None, "").map_err(|why| Stop::Failed(Box::new(why)))
}

/// Whether what `order` wants read is shut to the job that would read it.
pub(super) fn barred(core: &Core, needs: &Means, order: &str) -> Result<bool, rules::Wrong> {
    if settings(core).allowed(needs) {
        return Ok(false);
    }
    // his own account is read by no way of his company
    let google = words::barred(&core.patterns.actions, false, true, order)?;
    Ok(google || !company_reads(core, needs.name)?)
}

/// The offer of `kind` that waits, as it stands in the phone's context.
fn offer_of(phone: &PhoneRef, kind: &str) -> Option<OfferRef> {
    let phone = phone.borrow();
    let context = phone.context.borrow();
    match kind {
        "action" => context.offers.action.clone(),
        "update" => context.offers.update.clone(),
        "dev" => context.offers.dev.clone(),
        _ => None,
    }
}

fn drop_offer(phone: &PhoneRef, kind: &str) -> Option<OfferRef> {
    let phone = phone.borrow();
    let mut context = phone.context.borrow_mut();
    match kind {
        "action" => context.offers.action.take(),
        "update" => context.offers.update.take(),
        "dev" => context.offers.dev.take(),
        _ => None,
    }
}

/// The question as the rules read it.
pub(super) fn waiting_of(question: &Question) -> offers::Waiting {
    let said = |button: &Button| offers::Said { label: button.label.clone(), answer: button.answer.clone() };
    offers::Waiting {
        text: question.text.clone(),
        buttons: question.buttons.iter().map(said).collect(),
        waits: question.waits.clone(),
        button: question.button,
        counted: question.counted,
        kind: question.kind.clone(),
        hint: question.hint.clone(),
        repeated: question.repeated,
        until: question.until,
        readings: i64::from(question.readings),
        read: question.read,
        heard: question.heard.clone(),
        told: question.told.clone(),
    }
}

/// A call that has a clean-up of its own, given `limit` seconds (`asyncio.timeout`): it runs as a task, which is cancelled
/// when the time is up and waited for. `None`: the time was up.
async fn within<T: 'static>(
    actions: &ActionsRef,
    limit: f64,
    work: impl Future<Output = Result<T, Stop>> + 'static,
) -> Result<Option<T>, Stop> {
    let done = Rc::new(RefCell::new(None));
    let told = Rc::clone(&done);
    let task = background(actions).spawn("with a limit", move |_| async move {
        let result = work.await;
        *told.borrow_mut() = Some(result);
        Ok(())
    });
    let clock = core_of(actions).clock.clone();
    let waited = spawn::wait(clock.timeout(limit, task.done())).await;
    if !matches!(waited, Ok(Ok(()))) {
        task.cancel();
        task.done().await;
    }
    if let Err(cancelled) = waited {
        return Err(cancelled.into());
    }
    match done.borrow_mut().take() {
        Some(Ok(result)) => Ok(Some(result)),
        Some(Err(Stop::Failed(why))) => Err(Stop::Failed(why)),
        Some(Err(Stop::Cancelled)) | None => Ok(None),
    }
}

/// What the makers of an order's question hold.
struct Owner {
    turn: TurnRef,
    run: Order,
    kind: offers::Kind,
    way: &'static str,
}

fn carries(owner: &Owner, told: &str, agreed: bool) -> Deed {
    let (run, told) = (Rc::clone(&owner.run), told.to_owned());
    Rc::new(move |phone, proof| run(phone, told.clone(), agreed, proof))
}

/// The question that puts `told` to him to the letter. `button`: only its button does it.
fn order_question(owner: &Rc<Owner>, told: &str, button: bool) -> Question {
    let does = carries(owner, told, true);
    let buttons = offers::yes_no().into_iter().map(|b| Button { label: b.label, answer: b.answer }).collect();
    let text = format!("'{told}' {}", owner.way);
    let mut question = asks(text, buttons, vec![Some(Rc::clone(&does)), None], owner.kind.word(), told);
    question.does = (!button).then_some(does);
    AGREED.clone_into(&mut question.say);
    question.remake = Some(remake(owner));
    question.button = button;
    question
}

fn remake(owner: &Rc<Owner>) -> Remake {
    let owner = Rc::clone(owner);
    Rc::new(move |told| {
        let unsure = owner.turn.borrow().rule.unsure;
        // a rule that fails leaves it to his button
        let button = offers::only_by_button(owner.kind, told, unsure).unwrap_or(true);
        order_question(&owner, told, button)
    })
}

/// Makes what the mind wrote an order of the boss's: carried out at once when it stands in his own words, and otherwise
/// put to him to the letter, which is then what is done. `tabs`: those there are now.
#[allow(clippy::too_many_arguments, reason = "the arguments of `Actions.own`")]
fn own(
    actions: &ActionsRef,
    phone: &PhoneRef,
    turn: &TurnRef,
    raw: Option<&Value>,
    run: Order,
    kind: offers::Kind,
    way: &'static str,
    tabs: &[String],
) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let written = offers::takes_orders(raw.and_then(Value::as_str), turn.borrow().strange).map_err(rule)?;
    dev::live_offers(phone);
    let on = turn.borrow().on.clone();
    let waiting = on.filter(|on| {
        !on.borrow().told.is_empty()
            && offer_of(phone, "action").is_some_and(|offer| offer.borrow().again.as_ref().is_some_and(|again| Rc::ptr_eq(again, on)))
    });
    let last = phone.borrow().context.borrow().check.last_order.clone();
    let owned = {
        let told = waiting.as_ref().map(|on| on.borrow().told.clone());
        let mut turn = turn.borrow_mut();
        let sent = turn.utterance.borrow().sent.clone();
        turn.rule.sent = sent;
        let order =
            offers::Order { written, kind, tabs, last: last.as_ref().map(|(order, at)| (order.as_str(), *at)), waiting: told.as_deref() };
        offers::own(&core.patterns.actions, &turn.rule, &order).map_err(rule)?
    };
    let owner = Rc::new(Owner { turn: Rc::clone(turn), run, kind, way });
    let sends = |told: &str| owner.turn.borrow().utterance.borrow_mut().sent.push(told.to_owned());
    match owned {
        offers::Owned::Yes => {
            let on = waiting.ok_or_else(|| failed("a yes to no question"))?;
            decide(actions, phone, turn, &on, true, true) // his yes to that order, written as an order
        }
        offers::Owned::Run(told) => {
            sends(&told);
            let mut ready = ready(carries(&owner, &told, false));
            ready.told = told;
            ready.remake = Some(remake(&owner));
            Ok(Checked::Ready(ready))
        }
        offers::Owned::Ask { told, button, ran } => {
            sends(&told);
            if ran && owner.kind != offers::Kind::Memory && turn.borrow().rule.unsure {
                tracing::info!(target: LOG, "an order is put to him: no thought was given to it");
            }
            Ok(Checked::Ask(shared(order_question(&owner, &told, button))))
        }
    }
}

/// Work on the app, as he asked for it.
///
/// # Errors
/// Why it is refused.
pub async fn check_dev(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    if actions.borrow().devloop.is_none() {
        return Err(no("지금은 고치는 일을 맡을 수 없다"));
    }
    let at_work = Rc::clone(actions);
    let change: Order = Rc::new(move |phone, order, _, _| {
        let actions = Rc::clone(&at_work);
        Box::pin(async move {
            let data = Map::from_iter([("state".to_owned(), "만들기 시작함".into())]);
            let optional = phone.borrow().music_playing(); // over the stage of a song it would stay
            phones::show(&actions, &phone, APP_NEWS, ShowWhat { data: Some(data), optional, ..ShowWhat::default() });
            let beside = Rc::clone(&actions);
            background(&actions).spawn("change begun", move |_| async move { dev::start_dev(&beside, &phone, &order).await });
            Ok(true)
        })
    });
    own(actions, phone, turn, raw.get("order"), change, offers::Kind::Build, "이렇게 할까요?", &[])
}

/// What an order for his agent is handed over with.
#[derive(Clone)]
struct Hand {
    actions: ActionsRef,
    turn: TurnRef,
    /// The job it goes on with.
    after: Option<JobRef>,
    /// It reads what is his alone, or goes on from that.
    private: bool,
    /// "task", or "order" for what goes to a tab.
    kind: &'static str,
}

impl Hand {
    async fn over(self, phone: PhoneRef, order: String, agreed: bool, proof: Option<Answer>) -> Result<bool, Refused> {
        let Self { actions, turn, after, private, kind } = self;
        let mut moment = turn.borrow().moment.clone();
        if moment.is_empty() {
            let data = Map::from_iter([("state".to_owned(), HANDED_OVER.into())]);
            moment = phones::show(&actions, &phone, &order, ShowWhat { data: Some(data), ..ShowWhat::default() });
        }
        turn.borrow_mut().moment.clone_from(&moment);
        let core = core_of(&actions);
        phone.borrow().context.borrow_mut().check.last_order = Some((order.clone(), core.clock.wall()));
        // What she has said may come from a page: it goes along only when the order points at it, or he has agreed to it.
        let all = agreed || after.is_some() || kind == "task" && consent::points(&turn.borrow().rule.words).map_err(broken)?;
        let turns: Vec<_> = if all || kind == "task" {
            turn.borrow().rule.turns.iter().filter(|(who, _)| all || who == "user").cloned().collect()
        } else {
            Vec::new()
        };
        let errand = Errand { order, kind: kind.to_owned(), turns, moment: moment.clone(), proof, after, private };
        let job = asking::entrust(&actions, &phone, errand, Some(&turn)).await?;
        if !job.borrow().launched {
            // something runs that it must not run beside: his words are kept, and he is not asked to say them again
            TOLD_IT_WAITS.clone_into(&mut turn.borrow_mut().later);
            let data = Map::from_iter([("state".to_owned(), WAITS_FOR_TURN.into())]);
            let stage = Rc::clone(&actions.borrow().stage);
            stage.facts(&moment, &data, private);
            // he pressed a button for it (`_settled`): she tells him there
            if let Some(handed) = actions.borrow_mut().handed.get_mut(&phone.borrow().id) {
                handed.push(job);
            }
        }
        Ok(true)
    }

    fn order(self) -> Order {
        Rc::new(move |phone, order, agreed, proof| Box::pin(self.clone().over(phone, order, agreed, proof)))
    }

    /// `partial(hand_over, order=order, agreed=True)`: no proof goes along.
    fn agreed(self, order: String) -> Deed {
        deed(move |phone, _| self.clone().over(phone, order.clone(), true, None))
    }
}

/// Work for the boss's agent. It takes from seconds to hours, and the conversation goes on meanwhile. It works in a box
/// and can only propose what changes anything outside, so an order in his own words goes out at once. One for a tab is for
/// an agent that is in no box: that has the rules of `consent`.
///
/// # Errors
/// Why it is refused.
pub async fn check_agent(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let patterns = &core.patterns.actions;
    let order = raw.get("order");
    let after = raw.get("job").and_then(value::int).and_then(|number| {
        let at = usize::try_from(number).ok()?.checked_sub(1)?;
        turn.borrow().jobs.get(at).cloned()
    });
    let mut hand = Hand { actions: Rc::clone(actions), turn: Rc::clone(turn), after: after.clone(), private: false, kind: "task" };
    let last = phone.borrow().context.borrow().check.last_order.clone();
    let for_a_tab = match order.and_then(Value::as_str) {
        Some(order) => {
            let turn = turn.borrow();
            let last = last.as_ref().map(|(order, at)| (order.as_str(), *at));
            checks::for_a_tab(&turn.rule.words, order, turn.rule.at, last).map_err(rule)?
        }
        None => false,
    };
    if for_a_tab {
        let tabs = match dev::tab_names(actions).await {
            Ok(tabs) => tabs,
            Err(Stop::Failed(why)) => {
                tracing::error!(target: LOG, "no tabs are known: {why}");
                Vec::new()
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled.into()),
        };
        hand.kind = "order";
        return own(actions, phone, turn, order, hand.order(), offers::Kind::Order, "이렇게 할까요?", &tabs);
    }
    let written = offers::takes_orders(order.and_then(Value::as_str), turn.borrow().strange).map_err(rule)?;
    if agent_jobs::full(&core) {
        return Err(no("이미 여러 일을 한꺼번에 하고 있어서 더 맡을 수 없었다. 하나가 끝나거나 하나를 멈추면 할 수 있다"));
    }
    let hers = !dev::confides(actions, phone);
    // now: another request may have started it while this one was thought about
    let at_work: Vec<String> = agent_jobs::recent(&core)
        .iter()
        .filter_map(|job| {
            let job = job.borrow();
            (job.state == "working").then(|| job.order.clone())
        })
        .collect();
    let worded = {
        let mut turn = turn.borrow_mut();
        let sent = turn.utterance.borrow().sent.clone();
        turn.rule.sent = sent;
        let worded = checks::agent_words(patterns, &turn.rule, turn.instead > 0, written, hers, &at_work).map_err(rule)?;
        turn.utterance.borrow_mut().sent.push(worded.said().to_owned());
        worded
    };
    let needs = means::private(worded.said()).map_err(broken)?;
    let about_after = needs.is_none() && after.as_ref().is_some_and(|after| dev::about_his(actions, after));
    let (private_last, private_until) = {
        let phone = phone.borrow();
        let context = phone.context.borrow();
        (context.private_last, context.private_until.unwrap_or(0.0))
    };
    let (work, private) = {
        let turn = turn.borrow();
        let private = checks::agent_private(&turn.rule.words, needs.is_some(), about_after, private_last).map_err(rule)?;
        // What goes on from his mail or calendar, or from a change made to them, stays as shut in as they are.
        let confides_mail = turn_rules::confides_mail(core.clock.wall(), private_until);
        let shut = |order: &str| needs.map_or(Ok(false), |needs| barred(&core, needs, order));
        let work = checks::agent_work(patterns, &worded, turn.rule.overheard, private, confides_mail, shut).map_err(rule)?;
        (work, private)
    };
    hand.private = private;
    match work {
        checks::Work::MayRead(order) => {
            let needs = needs.ok_or_else(|| failed("nothing to ask his leave for"))?;
            Ok(Checked::Ask(shared(may_read(actions, needs.name, Some(hand.agreed(order)))?)))
        }
        checks::Work::Run(told) => {
            let mut ready = ready(deed({
                let told = told.clone();
                move |phone, _| hand.clone().over(phone, told.clone(), false, None)
            }));
            ready.told = told;
            ready.settled = true;
            Ok(Checked::Ready(ready))
        }
        checks::Work::Ask { told, button } => {
            let does = hand.agreed(told.clone());
            let pressed = {
                let does = Rc::clone(&does);
                deed(move |phone, proof| {
                    let does = Rc::clone(&does);
                    async move {
                        if button {
                            pressed_for(proof.as_ref())?;
                        }
                        does(phone, None).await
                    }
                })
            };
            let text = format!("'{told}' 이렇게 할까요?");
            let mut question = asks(text, YES_NO.map(self::button).into(), vec![Some(pressed), None], "task", &told);
            question.does = (!button).then_some(does);
            AGREED.clone_into(&mut question.say);
            question.button = button;
            Ok(Checked::Ask(shared(question)))
        }
    }
}

/// Stops whatever only a button may do when no button was pressed (`pressed_for`).
pub(super) fn pressed_for(proof: Option<&Answer>) -> Result<(), Stop> {
    let proof = if proof.is_some_and(|proof| proof.pressed.is_some()) { Proof::Pressed } else { Proof::Words };
    words::pressed_for(&proof).map_err(broken)
}

/// Asks him once whether what `needs` names (`means.py`) may be read; `then`: what he wanted it for.
///
/// # Errors
/// When he has been asked before.
pub fn may_read(actions: &ActionsRef, needs: &str, then: Option<Deed>) -> Result<Question, Refused> {
    let core = core_of(actions);
    let needs = means::switched(needs).ok_or_else(|| failed("no means of this name"))?;
    if settings(&core).asked_before(needs.name) {
        let title = needs.title;
        return Err(no(format!(
            "보스가 {title} 읽기를 허용하지 않아서 하지 않았다. '{title} 읽어도 돼'라고 말하면 할 수 있다고 알려 준다"
        )));
    }
    let written = |why: velody_store::Error| failed(format!("the means were not written: {why}"));
    let allow = {
        let core = Rc::clone(&core);
        deed(move |phone, _| {
            let (core, then) = (Rc::clone(&core), then.clone());
            async move {
                settings(&core).allow(needs.name, true).map_err(written)?;
                if let Some(then) = then {
                    then(phone, None).await?;
                }
                Ok(true)
            }
        })
    };
    settings(&core).allow(needs.name, false).map_err(written)?; // he is asked by itself only this once
    let buttons = vec![button((ALLOW_LABEL, ALLOW)), button(YES_NO[1])];
    let mut question = asks(needs.allows.to_owned(), buttons, vec![Some(Rc::clone(&allow)), None], "allow", needs.name);
    question.does = Some(allow);
    AGREED.clone_into(&mut question.say);
    Ok(question)
}

/// Lets her read his mail or calendar, or no longer.
///
/// # Errors
/// Why it is refused.
pub async fn check_allow(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let what = raw.get("means").and_then(Value::as_str).and_then(means::switched);
    let (Some(what), Some(on)) = (what, raw.get("on").and_then(Value::as_bool)) else {
        return Err(no("무엇을 허용하거나 막으라는 것인지 알 수 없다. 메일인지 일정인지 묻는다"));
    };
    let switch = {
        let core = Rc::clone(&core);
        deed(move |phone, _| {
            let core = Rc::clone(&core);
            async move {
                settings(&core).switch(what.name, on).map_err(|why| failed(format!("the means were not written: {why}")))?;
                let items = connector_cards(&core, &device_of(&phone))?; // the settings may be open
                line::send_json(&phone, protocol::msg("connectors", [("items", Value::Array(items))])).await?;
                Ok(true)
            }
        })
    };
    if !on {
        return Ok(Checked::Ready(ready(switch)));
    }
    dev::live_offers(phone);
    let offer = offer_of(phone, "action");
    {
        let turn = turn.borrow();
        if turn.strange || turn.rule.overheard || turn.rule.sounded {
            return Err(no("노래나 화면에서 나온 말일 수 있어서 켜지 않았다. 다시 한번 말해 달라고 한다"));
        }
    }
    let waits = offer.as_ref().and_then(|offer| offer.borrow().again.clone());
    if let Some(offer) = offer
        && waits.is_some_and(|waits| {
            let waits = waits.borrow();
            waits.kind == "allow" && waits.told == what.name
        })
    {
        let run = offer.borrow().run.clone().ok_or_else(|| failed("an offer that nothing carries out"))?;
        let actions = Rc::clone(actions);
        let carry = deed(move |phone, _| {
            let (actions, offer, run) = (Rc::clone(&actions), Rc::clone(&offer), Rc::clone(&run));
            async move { asking::carry_out(&actions, &phone, &offer, run).await }
        });
        return Ok(Checked::Ready(ready(carry)));
    }
    if checks::permits(&core.patterns.actions, what.title, &turn.borrow().rule.words).map_err(broken)? {
        return Ok(Checked::Ready(ready(switch)));
    }
    Ok(Checked::Ask(shared(may_read(actions, what.name, None)?)))
}

fn said<'m>(map: &'m Map<String, Value>, key: &str) -> Result<&'m str, Stop> {
    map.get(key).and_then(Value::as_str).ok_or_else(|| failed(format!("a job of the queue without its {key}")))
}

/// Stops or cancels what was handed over.
///
/// # Errors
/// Why it is refused.
pub async fn check_job(actions: &ActionsRef, _phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    // an int that is no bool, and above 0
    let number = raw.get("stop").filter(|number| !number.is_boolean()).and_then(value::int);
    let number = number.and_then(|number| usize::try_from(number).ok()).and_then(|number| number.checked_sub(1));
    let queue = actions.borrow().queue.clone();
    let (jobs, queued) = {
        let turn = turn.borrow();
        let queued = number.and_then(|at| at.checked_sub(turn.jobs.len())).and_then(|at| turn.queued.get(at).cloned());
        (number.and_then(|at| turn.jobs.get(at).cloned()), queued)
    };
    let overheard = turn.borrow().rule.overheard;
    let heard = || if overheard { Err(no("노래에서 나온 말일 수 있어서 멈추지 않았다")) } else { Ok(()) };
    if let (Some(queue), Some(queued)) = (queue, queued) {
        heard()?;
        let id = said(&queued, "id")?.to_owned();
        let stopped = |reply: &str, state: &str| reply.is_empty() && ["cancelling", "cancelled"].contains(&state);
        let actions = Rc::clone(actions);
        let run = if queued.get("kind").and_then(Value::as_str) == Some("podcast") {
            let device = said(&queued, "device")?.to_owned();
            deed(move |_, _| {
                let (actions, queue, id, device) = (Rc::clone(&actions), Rc::clone(&queue), id.clone(), device.clone());
                async move {
                    // of the phone (#79): holds also for a job that a restore of the queue brings back
                    find::set_asked(&actions, &device, false);
                    actions.borrow_mut().making.remove(&device);
                    match queue.stop(&id).await {
                        Ok(()) => {}
                        Err(Stop::Failed(_)) => {
                            return Err(no("멈추고는 있지만 아직 적어 두지 못했다. 다시 말하지 않아도 된다고 한다"));
                        }
                        Err(Stop::Cancelled) => return Err(Stop::Cancelled.into()),
                    }
                    // at once when the queue is there; else the client sends it later
                    let answers = within(&actions, STOPPED_S, async move { queue.send_stops().await }).await?;
                    let reply = answers.iter().flatten().find(|(job, _)| *job == id);
                    if reply.is_some_and(|(_, reply)| reply.code.is_empty() && !stopped(&reply.code, &reply.state)) {
                        return Err(no("그 일을 멈췄다는 확인을 받지 못했다"));
                    }
                    Ok(true)
                }
            })
        } else {
            deed(move |_, _| {
                let (actions, queue, id) = (Rc::clone(&actions), Rc::clone(&queue), id.clone());
                async move {
                    let reply = within(&actions, STOPPED_S, async move { queue.cancel(&id).await }).await?;
                    if reply.is_some_and(|reply| stopped(&reply.code, &reply.state)) {
                        Ok(true)
                    } else {
                        Err(no("그 일을 멈췄다는 확인을 받지 못했다"))
                    }
                }
            })
        };
        let mut ready = ready(run);
        "맡긴 일을 멈췄다".clone_into(&mut ready.done);
        return Ok(Checked::Ready(ready));
    }
    let job = jobs.ok_or_else(|| no("멈출 일을 찾지 못했다"))?;
    heard()?;
    if job.borrow().state != "working" {
        return Err(no("그 일은 이미 끝나 있어서 멈출 것이 없었다"));
    }
    let done = format!("맡긴 일을 멈췄다: {}", job.borrow().order);
    let core = core_of(actions);
    let stop = deed(move |phone, _| {
        let (core, job) = (Rc::clone(&core), Rc::clone(&job));
        async move {
            dev::live_offers(&phone);
            let waits = offer_of(&phone, "action").and_then(|offer| offer.borrow().again.clone());
            let asked = {
                let job = job.borrow();
                !job.waits.is_empty() && waits.is_some_and(|waits| waits.borrow().told == job.waits)
            };
            if asked {
                drop_offer(&phone, "action");
                if phone.borrow().question.is_some() {
                    question::end_question(&phone, None, None).await?;
                }
            }
            agent_jobs::stop(&core, &job).await?;
            Ok(true)
        }
    });
    let mut ready = ready(stop);
    ready.done = done;
    Ok(Checked::Ready(ready))
}

/// The memory's own wait, off the loop.
async fn kept<T: Send + 'static>(
    memory: &std::sync::Arc<Memory>,
    work: impl FnOnce(&Memory) -> velody_store::Result<T> + Send + 'static,
) -> Result<T, Stop> {
    let memory = std::sync::Arc::clone(memory);
    let done = sys::blocking(move || work(&memory)).await;
    done.map_err(|why| failed(format!("the memory: {why}")))?.map_err(|why| failed(format!("the memory: {why}")))
}

/// What she is to remember or put right.
///
/// # Errors
/// Why it is refused.
pub async fn check_memory(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let memory = core.deps.memory.clone().ok_or_else(|| no("지금은 기억할 수 없다"))?;
    if raw.get("correct").is_some_and(value::truthy) {
        // from his own words only
        let found = memory.detect_correction(&turn.borrow().rule.words).map_err(|why| failed(format!("the memory: {why}")))?;
        // A one-letter "word" is a scrap of a sentence; learning it would rewrite everything he says.
        let found = found.filter(|(wrong, right)| wrong.chars().count().min(right.chars().count()) >= 2);
        let Some((wrong, right)) = found else {
            return Err(no("무엇을 무엇으로 바로잡으라는 말인지 알 수 없다. 맞는 말로 다시 말해 달라고 한다"));
        };
        let learn = deed(move |_, _| {
            let (core, memory, wrong, right) = (Rc::clone(&core), std::sync::Arc::clone(&memory), wrong.clone(), right.clone());
            async move {
                let now = core.clock.wall();
                kept(&memory, move |memory| memory.learn_correction(&wrong, &right, now)).await?;
                Ok(true)
            }
        });
        return Ok(Checked::Ready(ready(learn)));
    }
    let at_work = Rc::clone(actions);
    let remember: Order = Rc::new(move |phone, order, _, _| {
        let (actions, core, memory) = (Rc::clone(&at_work), Rc::clone(&core), std::sync::Arc::clone(&memory));
        Box::pin(async move {
            let (id, now, said) = (phone.borrow().id.clone(), core.clock.wall(), order.clone());
            kept(&memory, move |memory| memory.record(Role::User, &said, &id, "remember", now)).await?;
            let data = Map::from_iter([("remembered".to_owned(), order.clone().into())]);
            phones::show(&actions, &phone, &order, ShowWhat { data: Some(data), optional: true, ..ShowWhat::default() });
            Ok(true)
        })
    });
    own(actions, phone, turn, raw.get("remember"), remember, offers::Kind::Memory, "이걸 기억할까요?", &[])
}

/// Guides him somewhere, or ends that.
///
/// # Errors
/// Why it is refused.
pub async fn check_navigate(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let at_work = Rc::clone(actions);
    if raw.get("do").and_then(Value::as_str) == Some("stop") {
        let end = deed(move |phone, _| {
            let actions = Rc::clone(&at_work);
            async move {
                if navigation::stop(&actions, &device_of(&phone)) { Ok(true) } else { Err(no("지금 하고 있는 길 안내가 없다")) }
            }
        });
        return Ok(Checked::Ready(ready(end)));
    }
    let to = raw.get("to").and_then(Value::as_str).map(text::strip).filter(|to| !to.is_empty());
    let Some(to) = to else { return Err(no("어디로 갈지 적히지 않아서 안내할 수 없었다")) };
    if phones::location(actions, phone).is_none() {
        return Err(no("지금 계신 곳을 알 수 없어서 길을 안내할 수 없다. 휴대폰의 위치를 켜 달라고 한다"));
    }
    let to: String = to.chars().take(offers::ORDER_CHARS).collect();
    let is = |key| raw.get(key) == Some(&Value::Bool(true));
    let mode = if is("walk") {
        "walk"
    } else if is("drive") {
        "drive"
    } else {
        ""
    };
    let (nearest, turn) = (is("nearest"), Rc::clone(turn));
    let go = deed(move |phone, _| {
        let (actions, turn, to) = (Rc::clone(&at_work), Rc::clone(&turn), to.clone());
        async move {
            match navigation::start(&actions, &phone, &to, nearest, mode).await {
                Ok(say) => {
                    let mut turn = turn.borrow_mut();
                    turn.quiet = say.is_empty();
                    turn.rule.say = say;
                    Ok(true)
                }
                Err(NavError::NoWay(why)) => Err(Refused::No(why)),
                Err(NavError::Stop(stop)) => Err(stop.into()),
            }
        }
    });
    Ok(Checked::Ready(ready(go)))
}

/// Takes what is on the screen away.
///
/// # Errors
/// Why it is refused.
pub async fn check_clear(actions: &ActionsRef, _phone: &PhoneRef, turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let (actions, turn) = (Rc::clone(actions), Rc::clone(turn));
    let clear = deed(move |phone, _| {
        let (actions, turn) = (Rc::clone(&actions), Rc::clone(&turn));
        async move {
            navigation::stop(&actions, &device_of(&phone));
            let (sings, stops) = {
                let turn = turn.borrow();
                let utterance = turn.utterance.borrow();
                (!utterance.sings.is_empty(), utterance.stops)
            };
            if sings {
                // the song he asked for in the same breath has the screen already, and would be lost with it
                turn.borrow_mut().quiet = true; // nothing is cleared, so nothing says it was
            } else {
                let song = phone.borrow().music_playing() && !stops;
                play::clear_stage(&actions, &phone, true, song);
                // In set words, whatever the mind wrote. Over a song its screen stays, so it is not the first one she goes to.
                let say = if song { songs::AS_AT_FIRST } else { CLEARED };
                say.clone_into(&mut turn.borrow_mut().rule.say);
            }
            Ok(true)
        }
    });
    Ok(Checked::Ready(ready(clear)))
}

/// A song of her own.
///
/// # Errors
/// Why it is refused.
pub async fn check_song(actions: &ActionsRef, _phone: &PhoneRef, turn: &TurnRef, _raw: &Map<String, Value>) -> Result<Checked, Refused> {
    if !actions.borrow().stage.connected() {
        return Err(no("지금은 노래를 지을 수 없다"));
    }
    let (actions, turn) = (Rc::clone(actions), Rc::clone(turn));
    let make = deed(move |phone, _| {
        let (actions, turn) = (Rc::clone(&actions), Rc::clone(&turn));
        async move {
            let ask = turn.borrow().rule.ask.clone();
            phones::show(&actions, &phone, &ask, ShowWhat { look_up: true, ..ShowWhat::default() });
            play::song_due(&actions, &phone, &ask);
            turn.borrow().utterance.borrow_mut().sings.push(ask);
            Ok(true)
        }
    });
    Ok(Checked::Ready(ready(make)))
}

/// How the screen of the song that plays should look. The stage has a deed for each of them; it is no change of the app.
fn wish(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let wish = songs::wish(&core.patterns.actions, raw, phone.borrow().music_playing()).map_err(rule)?;
    let cannot = songs::cannot(raw);
    let asked = match serde_json::to_value(&wish) {
        Ok(Value::Object(asked)) => asked,
        _ => return Err(failed("a wish that cannot be written").into()),
    };
    let (actions, turn) = (Rc::clone(actions), Rc::clone(turn));
    let tell = deed(move |phone, _| {
        let (actions, turn, core) = (Rc::clone(&actions), Rc::clone(&turn), Rc::clone(&core));
        let (wish, asked, cannot) = (wish.clone(), asked.clone(), cannot.clone());
        async move {
            let stage = Rc::clone(&actions.borrow().stage);
            let told = stage.wish(&device_of(&phone), &asked, WISH_S).await?;
            let Some(told) = told else { return Err(no("노래 화면이 대답하지 않아서 바뀌었는지 알 수 없다")) };
            if let Some(why) = checks::wish_unmet(&wish, &told, cannot.as_deref()) {
                return Err(Refused::No(why));
            }
            let mut turn = turn.borrow_mut();
            let say = songs::as_done(&core.patterns.actions, &wish, &turn.rule.say).map_err(rule)?.into_owned();
            turn.rule.say = say;
            Ok(true)
        }
    });
    Ok(Checked::Ready(ready(tell)))
}

fn title_of(track: &Map<String, Value>) -> Result<(&str, Option<&str>), Stop> {
    let title = track.get("title").and_then(Value::as_str).ok_or_else(|| failed("a song without a title"))?;
    Ok((title, track.get("artist").and_then(Value::as_str)))
}

fn name_of(song: &Song) -> Result<String, Stop> {
    let track = song.borrow();
    let (title, artist) = title_of(&track)?;
    Ok(songs::song_name(title, artist))
}

fn song_button(core: &Core, song: &Song) -> Result<Button, Stop> {
    let track = song.borrow();
    let (title, artist) = title_of(&track)?;
    let track = songs::Track { title: title.to_owned(), artist: artist.map(str::to_owned), video: None };
    let button = songs::song_button(&core.patterns.actions, &track).map_err(broken)?;
    Ok(Button { label: button.label, answer: button.answer })
}

/// Whether he has not asked for other music since this request.
fn wanted(phone: &PhoneRef, turn: &TurnRef) -> bool {
    let counting = phone.borrow().context.borrow().music_request;
    turn_rules::wanted(turn.borrow().rule.request, Some(counting))
}

/// Plays `tracks` for the request, unless he has taken it back or asked for other music. `false`: it could not be done.
async fn plays(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, tracks: &[Song]) -> Result<bool, Refused> {
    let device = device_of(phone);
    let generation = || actions.borrow().generation.get(&device).copied().unwrap_or(0);
    let asked = generation();
    speak::let_boss_finish(&phones::phone(actions, phone), f64::INFINITY).await?; // what he is saying may take the song back
    if !wanted(phone, turn) {
        let counting = phone.borrow().context.borrow().music_request;
        tracing::info!(target: LOG, "music request {} superseded by {counting}", turn.borrow().rule.request);
        return Ok(true);
    }
    let first = tracks.first().ok_or_else(|| failed("no song to play"))?;
    let (dance, ask) = {
        let turn = turn.borrow();
        (turn.dance && (!turn.either.is_empty() || turn.rule.mood), turn.rule.ask.clone())
    };
    if dance {
        // it is known only now which song it is
        let stage = Rc::clone(&actions.borrow().stage);
        let track = first.borrow().clone();
        let known = stage.dance(&track, DANCE_S).await?;
        if known != "known" {
            let told = DANCES.iter().find(|(word, _)| *word == known).map_or(DANCES[3].1, |(_, told)| told);
            let mut about = About::new(ask.clone(), json!({"song": name_of(first)?, "dance": told}));
            about.asks = false;
            mind::tell_about(actions, phone, about).await?;
        }
    }
    if asked != generation() || !wanted(phone, turn) {
        return Ok(true);
    }
    let why = match play::play(actions, phone, tracks.to_vec(), &ask).await {
        Ok(true) => return Ok(true),
        Ok(false) => "곡을 받아 오다가 막혔다",
        Err(SongError::SignIn { signed, .. }) => words::youtube_refusal(signed),
        Err(SongError::Music(why)) => return Err(failed(why).into()),
        Err(SongError::Stop(stop)) => return Err(stop.into()),
    };
    let mut about = About::new(ask, json!({"failed": format!("{}: {why}", name_of(first)?)}));
    NO_MODEL.clone_into(&mut about.plain);
    mind::tell_about(actions, phone, about).await?;
    Ok(false)
}

fn play_deed(actions: &ActionsRef, turn: &TurnRef, tracks: Vec<Song>) -> Deed {
    let (actions, turn, tracks) = (Rc::clone(actions), Rc::clone(turn), Rc::<[Song]>::from(tracks));
    deed(move |phone, _| {
        let (actions, turn, tracks) = (Rc::clone(&actions), Rc::clone(&turn), Rc::clone(&tracks));
        async move { plays(&actions, &phone, &turn, &tracks).await }
    })
}

/// Pause, resume or the next song.
fn control(actions: &ActionsRef, phone: &PhoneRef, what: &'static str) -> Checked {
    let generation_of = |actions: &ActionsRef, phone: &PhoneRef| actions.borrow().generation.get(&device_of(phone)).copied().unwrap_or(0);
    let generation = generation_of(actions, phone);
    let actions = Rc::clone(actions);
    let control = deed(move |phone, _| {
        let actions = Rc::clone(&actions);
        async move {
            if what != "pause" {
                speak::music_requested(&phones::phone(&actions, &phone)).await?;
            }
            if generation != generation_of(&actions, &phone) {
                return Ok(true);
            }
            let order = [("action", what.into()), ("track", Value::Null), ("tracks", Value::Array(Vec::new()))];
            phones::send(&actions, &phone, protocol::msg("music", order), HANDED_S).await?;
            Ok(true)
        }
    });
    Checked::Ready(ready(control))
}

/// The song that played or has just ended, once more.
fn again(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef) -> Result<Checked, Refused> {
    let tracks = dev::once_more(actions, phone, turn);
    if tracks.is_empty() {
        return Err(no("지금 나오거나 방금 끝난 노래가 없어서 다시 틀 수 없었다"));
    }
    {
        let mut turn = turn.borrow_mut(); // the song is the answer
        turn.rule.question = Value::Null;
        turn.rule.say.clear();
    }
    dev::supersede(phone, turn);
    let (actions, turn, tracks) = (Rc::clone(actions), Rc::clone(turn), Rc::<[Song]>::from(tracks));
    let again = deed(move |phone, _| {
        let (actions, turn, tracks) = (Rc::clone(&actions), Rc::clone(&turn), Rc::clone(&tracks));
        async move {
            speak::let_boss_finish(&phones::phone(&actions, &phone), f64::INFINITY).await?;
            if wanted(&phone, &turn) {
                let playlist = phone.borrow().context.borrow().playlist.clone().ok_or_else(|| failed("no playlist"))?;
                let query = playlist.borrow().query.clone();
                match play::play(&actions, &phone, tracks.to_vec(), &query).await {
                    Ok(true) => {}
                    Ok(false) => return Err(no("그 노래를 다시 받아 오다가 막혔다")),
                    Err(SongError::SignIn { signed, .. }) => return Err(no(words::youtube_refusal(signed))),
                    Err(SongError::Music(why)) => return Err(failed(why).into()),
                    Err(SongError::Stop(stop)) => return Err(stop.into()),
                }
            }
            Ok(true)
        }
    });
    let mut ready = ready(again);
    ready.after_words = true;
    Ok(Checked::Ready(ready))
}

/// What he wants done with music.
///
/// # Errors
/// Why it is refused.
pub async fn check_music(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    match raw.get("do").and_then(Value::as_str) {
        Some("stop") => {
            let (actions, turn) = (Rc::clone(actions), Rc::clone(turn));
            let stop = deed(move |phone, _| {
                let (actions, turn) = (Rc::clone(&actions), Rc::clone(&turn));
                async move {
                    songs_ready::stop_music(&actions, &phone).await?;
                    turn.borrow().utterance.borrow_mut().stops = true;
                    Ok(true)
                }
            });
            Ok(Checked::Ready(ready(stop)))
        }
        Some("pause") => Ok(control(actions, phone, "pause")),
        Some("resume") => Ok(control(actions, phone, "resume")),
        Some("next") => Ok(control(actions, phone, "next")),
        Some("again") if turn.borrow().songs.is_empty() => again(actions, phone, turn),
        Some("wish") => {
            turn.borrow_mut().rule.question = Value::Null; // nothing to ask about
            if raw.get("text").is_some_and(value::truthy) && dev::confides(actions, phone) {
                let mut own = raw.clone();
                own.insert("text".to_owned(), turn.borrow().rule.heard.clone().into());
                wish(actions, phone, turn, &own)
            } else {
                wish(actions, phone, turn, raw)
            }
        }
        Some("play" | "again") => songs_chosen(actions, phone, turn, raw),
        _ => Err(no("노래로 무엇을 할지 틀리게 적혀서 할 수 없었다")),
    }
}

/// The songs found, or those offered before: the mind has chosen among them by their numbers.
fn songs_chosen(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    dev::live_offers(phone);
    let offered = offer_of(phone, "action").map(|offer| offer.borrow().tracks.clone()).unwrap_or_default();
    let (numbers, known): (Vec<i64>, Vec<Song>) = {
        let turn = turn.borrow();
        if turn.songs.is_empty() {
            (1..).zip(offered).unzip()
        } else {
            turn.songs.iter().map(|(number, song)| (*number, Rc::clone(song))).unzip()
        }
    };
    let chosen = {
        let turn = turn.borrow();
        let patterns = &core.patterns.actions;
        checks::chosen(patterns, &numbers, raw.get("songs"), raw.get("only"), &turn.rule.words).map_err(rule)?
    };
    let chosen: Vec<Song> = chosen.iter().filter_map(|&at| known.get(at).cloned()).collect();
    let first = Rc::clone(chosen.first().ok_or_else(|| failed("no song was chosen"))?);
    let (at_work, session) = (Rc::clone(actions), Rc::clone(phone));
    // downloads while the answer is spoken
    background(actions).spawn("song ready", move |_| async move { songs_ready::get_ready(&at_work, &session, first).await.map(drop) });
    let play = play_deed(actions, turn, chosen);
    let (either, mood, found) = {
        let turn = turn.borrow();
        (turn.either.clone(), turn.rule.mood, !turn.songs.is_empty())
    };
    let propose = if found && !either.is_empty() {
        {
            let mut turn = turn.borrow_mut(); // nothing plays yet, and the buttons play the very songs that were found
            turn.rule.question = Value::Null;
            turn.rule.say.clear();
        }
        let names = either.iter().map(name_of).collect::<Result<Vec<_>, _>>()?;
        let text = format!("{}, 어느 걸 틀까요?", names.join(", 아니면 "));
        let buttons = either.iter().map(|song| song_button(&core, song)).collect::<Result<_, _>>()?;
        let pressed = either.iter().map(|song| Some(play_deed(actions, turn, vec![Rc::clone(song)]))).collect();
        let mut question = Question::new(text, buttons, pressed);
        question.does = Some(Rc::clone(&play));
        Some(question)
    } else if found && mood {
        let buttons = vec![button(LISTEN), button(OTHERS)];
        let mut question = Question::new("이대로 틀까요?".to_owned(), buttons, vec![Some(Rc::clone(&play)), None]);
        question.does = Some(Rc::clone(&play));
        Some(question)
    } else {
        None
    };
    let mut ready = ready(play);
    ready.after_words = true;
    ready.propose = propose.map(shared);
    ready.aloud = turn.borrow().dance;
    Ok(Checked::Ready(ready))
}

/// His yes or no to something that waits, as the mind reads it. It is about the question on the screen that he answers,
/// whatever the mind calls it; without one, what the mind means is put to him again.
///
/// # Errors
/// Why it is refused.
pub async fn check_decision(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, raw: &Map<String, Value>) -> Result<Checked, Refused> {
    let core = core_of(actions);
    let patterns = &core.patterns.actions;
    let approved = turn.borrow().rule.template == "approve";
    let on = turn.borrow().on.clone();
    dev::live_offers(phone);
    let mut name = checks::decision_target(raw.get("target")).map_err(rule)?;
    let on_screen = on.clone().filter(|on| {
        let on = on.borrow();
        on.does.is_some() || on.button
    });
    if let Some(question) = &on_screen {
        let waits = question.borrow().waits.clone();
        let offered = offer_of(phone, &waits).and_then(|offer| offer.borrow().again.clone());
        if !offered.is_some_and(|again| Rc::ptr_eq(&again, question)) {
            return Err(no("그 일은 이미 정리됐다"));
        }
        name = match waits.as_str() {
            "dev" => "dev",
            "update" => "update",
            _ => "action",
        };
    } else {
        name = checks::meant_offer(name, approved, |kind| offer_of(phone, kind).is_some());
        let turn = turn.borrow();
        let last = match &on {
            Some(on) => on.borrow().text.clone(),
            None => {
                turn.rule.turns.iter().rev().find(|(role, _)| role == "assistant").map(|(_, line)| line.text.clone()).unwrap_or_default()
            }
        };
        let offered = offer_of(phone, name).and_then(|offer| offer.borrow().question.clone());
        if checks::another_question(&last, offered.as_deref(), turn.rule.touched, &turn.rule.words) {
            return Err(no(
                "방금 물은 것은 다른 일이고, 그 일은 이 대답만으로 할 수 없다. 무엇을 어떻게 할지 한 문장으로 말해 달라고 한다",
            ));
        }
    }
    if name == "dev" {
        let gone = || failed("the offer of a change is gone");
        let task_id = offer_of(phone, "dev").ok_or_else(gone)?.borrow().task_id.clone();
        let Some(task) = dev::waiting_change(actions, &task_id).await? else {
            drop_offer(phone, "dev");
            return Err(no("그 변경은 이미 정리됐다"));
        };
        if let Some(on) = &on_screen {
            return decide(actions, phone, turn, on, approved, true);
        }
        let old = offer_of(phone, "dev").ok_or_else(gone)?.borrow().old;
        let (changes, refuses) = {
            let turn = turn.borrow();
            (checks::of_a_change(&turn.rule.words), patterns.consent.refuses(&turn.rule.words).map_err(broken)?)
        };
        if old && !changes {
            return Err(no(
                "전부터 기다리던 변경은 보스가 그것을 적용하거나 돌려보내라고 말할 때만 다시 묻는다. 무엇에 대한 대답인지 묻는다",
            ));
        }
        if !approved && refuses {
            let mut nothing = ready(deed(|_, _| std::future::ready(Ok(true)))); // the change goes on waiting
            "변경을 적용하지 않았다. 돌려보내지도 않았고, 그 변경은 그대로 보스의 결정을 기다린다".clone_into(&mut nothing.done);
            return Ok(Checked::Ready(nothing));
        }
        let question = dev::dev_question(actions, &task);
        let offer = offer_of(phone, "dev").ok_or_else(gone)?;
        let text = question.borrow().text.clone();
        let mut offer = offer.borrow_mut();
        offer.question = Some(text);
        offer.again = Some(Rc::clone(&question));
        return Ok(Checked::Ask(question));
    }
    if name == "update" {
        if let Some(on) = &on_screen {
            return decide(actions, phone, turn, on, approved, true);
        }
        if !approved {
            return Err(no("새 버전을 받을지 묻고 있지 않다. 아무것도 바꾸지 않았다고 한다"));
        }
        if claims::declines(&patterns.answer, &turn.borrow().rule.words).map_err(broken)? {
            return Err(no("보스가 업데이트하라고 분명히 말하지 않았다"));
        }
        let version = offer_of(phone, "update").map(|offer| offer.borrow().version.clone()).unwrap_or_default();
        return Ok(Checked::Ask(update_question(actions, phone, &version, "")));
    }
    let offer = offer_of(phone, "action").ok_or_else(|| no("기다리는 제안이 없다"))?;
    let again = offer.borrow().again.clone().ok_or_else(|| failed("an offer without its question"))?;
    decide(actions, phone, turn, &again, approved, on_screen.is_some())
}

/// What his words, read as a yes or a no by the mind, do to `question`. A yes carries out what is harmless; for what only
/// a button does they take an order or an update back, and nothing else.
fn decide(
    actions: &ActionsRef,
    phone: &PhoneRef,
    turn: &TurnRef,
    question: &QuestionRef,
    approved: bool,
    on_screen: bool,
) -> Result<Checked, Refused> {
    let core = core_of(actions);
    dev::live_offers(phone);
    let waiting = waiting_of(&question.borrow());
    let offer = offer_of(phone, &waiting.waits).ok_or_else(|| failed("no offer of this kind"))?;
    let songs = !offer.borrow().tracks.is_empty();
    let patterns = &core.patterns.actions;
    let decided = offers::decide(patterns, &turn.borrow().rule, &waiting, approved, on_screen, songs).map_err(rule)?;
    let actions = Rc::clone(actions);
    match decided {
        offers::Decided::Withdraw => {
            let waits = waiting.waits;
            let take_back = deed(move |phone, _| {
                let (actions, waits) = (Rc::clone(&actions), waits.clone());
                async move {
                    withdraw(&actions, &phone, &waits).await?;
                    Ok(true)
                }
            });
            Ok(Checked::Ready(ready(take_back)))
        }
        offers::Decided::Run { later } => {
            let run = deed(move |phone, _| {
                let (actions, offer) = (Rc::clone(&actions), Rc::clone(&offer));
                async move {
                    let run = offer.borrow().run.clone().ok_or_else(|| failed("an offer that nothing carries out"))?;
                    asking::carry_out(&actions, &phone, &offer, run).await?;
                    Ok(true)
                }
            });
            let mut ready = ready(run);
            ready.after_words = later;
            Ok(Checked::Ready(ready))
        }
        offers::Decided::Again { hint, repeated, heard, readings, until } => {
            if waiting.waits == "action" {
                drop_offer(phone, "action");
            }
            let again = shared(Question {
                hint: hint.to_owned(),
                repeated,
                heard,
                voice: None,
                read: false,
                readings: u32::try_from(readings).unwrap_or(0),
                until,
                ..question.borrow().clone()
            });
            if waiting.waits != "action" {
                let mut offer = offer.borrow_mut();
                offer.question = Some(again.borrow().text.clone());
                offer.again = Some(Rc::clone(&again));
            }
            Ok(Checked::Ask(again))
        }
    }
}

/// He takes back what waits for his yes.
async fn withdraw(actions: &ActionsRef, phone: &PhoneRef, waits: &str) -> Result<(), Stop> {
    if waits == "action" {
        decline(actions, phone).await
    } else {
        dev::live_offers(phone);
        drop_offer(phone, waits);
        Ok(())
    }
}

async fn decline(actions: &ActionsRef, phone: &PhoneRef) -> Result<(), Stop> {
    dev::live_offers(phone);
    let Some(offer) = drop_offer(phone, "action") else { return Ok(()) };
    let asked = offer.borrow().again.clone();
    if let Some(asked) = asked {
        let refused = asked.borrow().refused.clone();
        if let Some(refused) = refused {
            refused().await?;
        }
        // he said it over a song, and it still stands on the screen
        if phone.borrow().question.as_ref().is_some_and(|waits| waits.text == asked.borrow().text) {
            question::end_question(phone, None, None).await?;
        }
    }
    if !offer.borrow().tracks.is_empty() {
        phone.borrow().context.borrow_mut().songs_found = None;
        let order = [("action", "offer".into()), ("track", Value::Null), ("tracks", Value::Array(Vec::new()))];
        phones::send(actions, phone, protocol::msg("music", order), HANDED_S).await?;
    }
    Ok(())
}

/// The code's own question in place of `question`, when the mind asks him for a decision that only buttons make.
///
/// # Errors
/// What looking at what waits raises.
pub async fn own_question(
    actions: &ActionsRef,
    phone: &PhoneRef,
    turn: &TurnRef,
    question: &Question,
    about: &str,
) -> Result<Option<QuestionRef>, Stop> {
    let core = core_of(actions);
    let patterns = &core.patterns.actions;
    let mut said = vec![about, question.text.as_str()];
    said.extend(question.buttons.iter().map(|button| button.answer.as_str()));
    let said = said.join(" ");
    if !checks::may_own(&turn.borrow().rule.template, &said) {
        return Ok(None);
    }
    dev::live_offers(phone);
    if let Some(offer) = offer_of(phone, "dev")
        && checks::speaks_of_applying(&said)
    {
        let (request, task_id) = {
            let offer = offer.borrow();
            (offer.request.clone(), offer.task_id.clone())
        };
        if offers::names_change(patterns, &request, &said).map_err(broken)?
            && let Some(task) = dev::waiting_change(actions, &task_id).await?
        {
            let own = dev::dev_question(actions, &task); // always in its own words: they name the change
            // by voice once, if that has named the change
            let named = consent::names_all(&question.heard, &task.request).map_err(broken)?;
            let asked = {
                let mut own = own.borrow_mut();
                own.heard = if named { question.heard.clone() } else { String::new() };
                if own.heard.is_empty() { own.text.clone() } else { own.heard.clone() }
            };
            let offer = offer_of(phone, "dev").ok_or_else(|| failed("the offer of a change is gone"))?;
            let mut offer = offer.borrow_mut();
            offer.question = Some(asked);
            offer.again = Some(Rc::clone(&own));
            return Ok(Some(Rc::clone(&own)));
        }
    }
    let update = offer_of(phone, "update");
    if !checks::speaks_of_version(&said, update.is_some()) {
        return Ok(None);
    }
    let version = update.map(|offer| offer.borrow().version.clone()).unwrap_or_default();
    let own = update_question(actions, phone, &version, &question.heard);
    own.borrow_mut().heard.clone_from(&question.heard);
    Ok(Some(own))
}

/// Taking a new version never waits for an offer: the phone installs the latest one, and asks him itself.
async fn update(actions: &ActionsRef, phone: &PhoneRef, version: &str, proof: Option<&Answer>) -> Result<(), Stop> {
    pressed_for(proof)?;
    dev::live_offers(phone);
    drop_offer(phone, "update");
    phones::send(actions, phone, protocol::msg("app_update", [("version", version.into())]), HANDED_S).await
}

/// The question whether to fetch the new `version` now.
pub fn update_question(actions: &ActionsRef, phone: &PhoneRef, version: &str, heard: &str) -> QuestionRef {
    let at_work = Rc::clone(actions);
    let wanted: Rc<str> = version.into();
    let fetch = deed(move |phone, proof| {
        let (actions, version) = (Rc::clone(&at_work), Rc::clone(&wanted));
        async move {
            update(&actions, &phone, &version, proof.as_ref()).await?;
            Ok(true)
        }
    });
    let at_work = Rc::clone(actions);
    let not_now = deed(move |phone, _| {
        let actions = Rc::clone(&at_work);
        async move {
            withdraw(&actions, &phone, "update").await?;
            Ok(true)
        }
    });
    let buttons = vec![button((UPDATE_LABEL, UPDATE)), button(LATER)];
    let mut question = asks("새 버전을 지금 받을까요?".to_owned(), buttons, vec![Some(fetch), Some(not_now)], "update", "");
    "update".clone_into(&mut question.waits);
    heard.clone_into(&mut question.heard);
    question.button = true;
    let asked = if heard.is_empty() { question.text.clone() } else { heard.to_owned() };
    let question = shared(question);
    let offer = Offer {
        at: 0.0,
        question: Some(asked),
        buttons: Vec::new(),
        run: None,
        again: Some(Rc::clone(&question)),
        tracks: Vec::new(),
        task_id: String::new(),
        version: version.to_owned(),
        request: String::new(),
        old: false,
    };
    asking::offer(actions, phone, "update", offer);
    question
}
