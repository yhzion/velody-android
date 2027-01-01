use super::look::finish_shape;
use serde_json::{Value, json};
use std::cell::RefCell;
use tokio::sync::oneshot;
use velody_logic::lookup::Object;
use velody_serve::Clock;

fn photograph() -> Object {
    Object::from_iter([("materials".into(), json!([{"key":"photo.webp","kind":"photo"}]))])
}

#[tokio::test(start_paused = true)]
async fn late_solid_follows_the_facts() {
    let mut answer = photograph();
    let (tx, rx) = oneshot::channel();
    let clock = Clock::by_hand(10.0, 10.0);
    let early = RefCell::new(Vec::new());
    let show = |part| early.borrow_mut().push(part);
    let model = json!({"key":"mill.glb","kind":"solid"});
    let make = async {
        clock.sleep(17.0).await;
        let sent = tx.send(json!([model]));
        assert!(sent.is_ok());
    };
    let (result, ()) = tokio::join!(finish_shape(&clock, &mut answer, rx, &show), make);
    result.unwrap();
    let sent = early.into_inner();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["pending"], json!([]));
    assert_eq!(sent[0]["materials"], photograph()["materials"]);
    assert_eq!(answer["materials"][1], model, "late solid lost its answer");
}

#[tokio::test(start_paused = true)]
async fn missed_or_expired_model_keeps_the_photo() {
    let clock = Clock::by_hand(10.0, 10.0);
    for result in [Some(json!([])), None] {
        let mut answer = photograph();
        let (tx, rx) = oneshot::channel::<Value>();
        let sent = RefCell::new(Vec::new());
        let show = |part| sent.borrow_mut().push(part);
        if let Some(models) = result {
            tx.send(models).unwrap();
            finish_shape(&clock, &mut answer, rx, &show).await.unwrap();
            assert!(sent.borrow().is_empty());
        } else {
            finish_shape(&clock, &mut answer, rx, &show).await.unwrap();
            assert!(tx.is_closed());
            assert_eq!(sent.borrow().len(), 1);
        }
        assert_eq!(answer, photograph());
    }
}
