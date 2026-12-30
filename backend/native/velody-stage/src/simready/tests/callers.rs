//! Run the normal planning, concurrent jobs, finder and presentation rules with no network, real cache or mount.

use super::*;
use crate::lookup::LookUp;
use crate::lookup::house::{Fail, House, Later, Others, Places};
use crate::lookup::look::look_up;
use crate::models::Models;
use std::path::Path;
use velody_logic::lookup::Object;
use velody_logic::streams::Answer;
use velody_out::net::StreamEvent;

struct Home(Rc<House>);

impl Homes for Home {
    fn house(self: &Rc<Self>) -> Result<Rc<House>, Fail> {
        Ok(Rc::clone(&self.0))
    }
}

struct Providers {
    stage: Rc<RefCell<Stage>>,
    library: Rc<Catalog>,
    calls: Rc<RefCell<Vec<String>>>,
}

impl Others for Providers {
    fn photos(&self, _en: String, ko: String, free: bool, product: bool) -> Later<Result<Vec<Value>, Fail>> {
        self.calls.borrow_mut().push(format!("photos:{free}:{product}"));
        Box::pin(async move { Ok(vec![json!({"key":"new.png", "of":ko, "source":"Photo"})]) })
    }

    fn cut(&self, photo: String) -> Later<Result<String, Fail>> {
        Box::pin(async move { Ok(format!("cut-{photo}")) })
    }

    fn solid(&self, en: String, ko: String) -> Later<Result<Option<Object>, Fail>> {
        let (stage, library, calls) = (Rc::clone(&self.stage), Rc::clone(&self.library), Rc::clone(&self.calls));
        Box::pin(async move {
            let note = Staged::kit(&stage).places.house.join("known").join(known_name(&en, &ko));
            sys::replace_file(&note, 0o600, b"null")?;
            let found = solid(&stage, Some(&library), en, ko, &Cancel::new()).await.unwrap();
            let page = found.as_ref().and_then(|model| model.get("page")).and_then(Value::as_str).unwrap_or("miss");
            calls.borrow_mut().push(page.to_owned());
            Ok(found)
        })
    }

    fn order(&self, photo: String) -> Later<Result<Option<String>, Fail>> {
        self.calls.borrow_mut().push(format!("order:{photo}"));
        Box::pin(async move { if photo == "person.png" { Err(Fail::Person) } else { Ok(Some("made.glb".into())) } })
    }

    fn making(&self, _file: &Path) -> bool {
        false
    }

    fn paint(&self, _lat: Value, _lon: Value, _zoom: u32) -> Later<Result<String, Fail>> {
        Box::pin(async { Err(Fail::Lookup) })
    }
}

async fn run(ask: &str, plan: Value, have: Value, facts_only: bool) -> (Value, Vec<String>) {
    let (stage, home) = stage();
    let kit = Staged::kit(&stage);
    fs::create_dir_all(kit.places.house.join("known")).unwrap();
    let at = Places {
        state: home.path().join("no-location"),
        work_log: home.path().join("unused"),
        materials: kit.places.materials.clone(),
        models_file: home.path().join("models.json"),
        stage_url: String::new(),
        map_credit: "",
    };
    sys::replace_file(&at.models_file, 0o600, br#"{"fast":"planner"}"#).unwrap();
    let mut models = Models::new(Default::default(), kit.clock.clone(), "");
    models.line = Rc::new(move |_request, _stop, mut heard| {
        let plan = plan.to_string();
        Box::pin(async move {
            heard(StreamEvent::Delta(plan));
            Ok(())
        })
    });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let providers = Providers { stage, library: Rc::new(library()), calls: Rc::clone(&calls) };
    let house = House::new(kit.clock.clone(), models, Default::default(), at, Box::new(providers)).unwrap();
    let asked = LookUp {
        ask: ask.into(),
        model: "planner".into(),
        have: have.as_object().cloned(),
        location: None,
        said: String::new(),
        guests: false,
        facts_only,
        ahead: false,
    };
    let facts = look_up(&Rc::new(Home(house)), asked, &Cancel::new()).await.unwrap();
    assert!(kit.searching.borrow().is_empty());
    let mut calls = calls.take();
    calls.sort();
    (Value::Object(facts), calls)
}

const PAGE: &str = "https://huggingface.co/datasets/nvidia/simready-assets/tree/c87614185fef57102b9c9dc1d44b5fa7a2a5d844/Cup_a01";
const PHOTO: &str = "photos:true:false";
const EXPLICIT: &str = "머그컵 3D로 보여 줘";

#[tokio::test(start_paused = true)]
async fn both_library_calls_use_the_pair_without_changing_photos_products_or_facts() {
    tokio::task::LocalSet::new().run_until(async {
        let plan = json!({"see":{"ko":"머그 컵", "en":"Coffee Mug"}});
        let model = json!({"key":"3d-e84265e805b8.glb","kind":"solid","of":"머그 컵","by":"NVIDIA Corporation","source":"SimReady Assets, CC BY 4.0"});
        for ask in ["머그컵 보여 줘", EXPLICIT] {
            let (facts, calls) = run(ask, plan.clone(), Value::Null, false).await;
            assert_eq!(calls, [PAGE, PHOTO]);
            let materials = facts["materials"].as_array().unwrap();
            assert!(materials.contains(&model), "the library, not a made-up object: {facts}");
            assert!(materials.contains(&json!({"kind":"photo","key":"new.png","of":"머그 컵","source":"Photo"})));
        }
        let mut product = plan.clone();
        product["goods"] = json!(true);
        let (data, calls) = run("머그컵 제품 보여 줘", product, Value::Null, false).await;
        assert_eq!(calls, [PAGE, "photos:false:true"]);
        let mut answer = Answer { data, ..Default::default() };
        answer.choose().unwrap();
        assert_eq!(answer.thing.unwrap().0["key"], "cut-new.png", "product photo, not the faster library answer");
        let (facts, calls) = run(EXPLICIT, plan, Value::Null, true).await;
        assert!(calls.is_empty());
        assert!(facts.get("materials").is_none());
    }).await;
}

#[tokio::test(start_paused = true)]
async fn followups_refusal_and_new_photo_fallback_take_their_own_paths() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let plan = json!({"see":{"ko":"머그컵", "en":"coffee mug"}});
            let held = json!({"kind":"solid", "of":"머그컵", "key":"held.glb"});
            let photo = json!({"kind":"photo", "of":"머그컵", "key":"held.png"});
            for shown in [json!(["held.glb"]), json!([])] {
                let have = json!({"materials":[photo,held], "on_screen":shown});
                let (facts, calls) = run(EXPLICIT, plan.clone(), have, false).await;
                assert_eq!(calls, [PHOTO]);
                assert!(facts["materials"].as_array().unwrap().contains(&held));
            }
            for shown in [json!(["held.png"]), json!([])] {
                let have = json!({"materials":[photo], "on_screen":shown});
                let (_, calls) = run(EXPLICIT, plan.clone(), have, false).await;
                assert_eq!(calls, ["order:held.png", PHOTO]);
            }
            let pointed = "이거 3D로 보여 줘";
            let (facts, calls) = run(pointed, plan, json!({"on_screen":["person.png"]}), false).await;
            assert_eq!(calls, ["order:person.png", PHOTO]);
            assert_eq!(facts["cannot"], "실제 사람의 사진은 3D로 만들지 않는다");
            let (_, calls) = run(pointed, json!({"follows":true}), json!({"on_screen":["old.png"]}), false).await;
            assert_eq!(calls, ["order:old.png"]);
            let qualified = json!({"see":{"ko":"머그컵", "en":"Acme mug"}});
            let (facts, calls) = run(EXPLICIT, qualified, Value::Null, false).await;
            assert_eq!(calls, ["miss", "order:new.png", PHOTO]);
            assert!(facts["materials"].as_array().unwrap().iter().any(|m| m["key"] == "made.glb"));
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_shown_picture_beats_a_held_solid_but_not_the_shown_solid() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let plan = json!({"see":{"ko":"머그컵", "en":"coffee mug"}});
            let mut have = json!({
                "materials":[{"kind":"solid","of":"머그컵","key":"held.glb"},{"kind":"photo","of":"머그컵","key":"shown.png"}],
                "on_screen":["shown.png"]
            });
            let (_, calls) = run(EXPLICIT, plan.clone(), have.clone(), false).await;
            assert_eq!(calls, ["order:shown.png", PHOTO]);
            have["on_screen"] = json!(["held.glb", "shown.png"]);
            let (_, calls) = run(EXPLICIT, plan, have, false).await;
            assert_eq!(calls, [PHOTO]);
        })
        .await;
}
