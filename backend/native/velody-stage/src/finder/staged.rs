//! The finder of the stage itself: its places from the configuration, its backgrounds cut by the painter.

use super::kit::{Cutter, Kit, Places, Staged};
use crate::painter;
use crate::state::Stage;
use std::cell::RefCell;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use velody_serve::Stop;

/// `painter.cut`; the stage holds the finder, so the finder holds the stage weakly.
struct Painter(Weak<RefCell<Stage>>);

impl Cutter for Painter {
    fn cut(&self, photo: String, patience_s: f64) -> Pin<Box<dyn Future<Output = Result<String, Stop>>>> {
        let stage = self.0.upgrade();
        Box::pin(async move {
            let Some(stage) = stage else { return Ok(photo) };
            let studio = painter::studio(&stage);
            Ok(studio.cut(&photo, patience_s).await?)
        })
    }
}

impl Staged for Stage {
    fn kit(this: &Rc<RefCell<Self>>) -> Rc<Kit> {
        let stage = this.borrow();
        stage.finder.kit(|| {
            let config = &stage.config;
            let places = Places {
                materials: config.materials.clone(),
                house: config.data.join("finder"),
                // `Path(__file__).resolve().parent / "web" / "vendor"`
                vendor: std::fs::canonicalize(&config.web).unwrap_or_else(|_missing| config.web.clone()).join("vendor"),
                chat_url: config.chat_url.clone(),
                choice: config.token.with_file_name("models.json"),
            };
            Kit::new(places, stage.clock.clone(), Rc::new(Painter(Rc::downgrade(this))))
        })
    }
}
