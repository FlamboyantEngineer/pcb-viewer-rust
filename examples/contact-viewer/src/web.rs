//! The web page: the same viewer on the canvas of `web/index.html`.

use eframe::wasm_bindgen::JsCast as _;

use crate::viewer::Viewer;

/// Starts the viewer on the page. What fails is written into the page's `message` element.
pub fn start() {
    wasm_bindgen_futures::spawn_local(async {
        let Some(page) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let canvas = page.get_element_by_id("assembly");
        let outcome = match canvas.and_then(|c| c.dyn_into().ok()) {
            None => Err("the page has no canvas named assembly".to_owned()),
            Some(canvas) => {
                let options = eframe::WebOptions {
                    depth_buffer: 24,
                    ..eframe::WebOptions::default()
                };
                let make = Box::new(|_: &eframe::CreationContext<'_>| {
                    Ok(Box::new(Viewer::new()?) as Box<dyn eframe::App>)
                });
                let started = eframe::WebRunner::new().start(canvas, options, make).await;
                started.map_err(|e| format!("{e:?}"))
            }
        };
        if let Some(message) = page.get_element_by_id("message") {
            message.set_text_content(outcome.err().as_deref());
        }
    });
}
