//! The web page: the same viewer on the canvas of `web/index.html`.

use eframe::wasm_bindgen::JsCast as _;
use eframe::web_sys;

use crate::viewer::Viewer;

async fn open(document: &web_sys::Document) -> Result<(), String> {
    let canvas = document.get_element_by_id("board");
    let canvas = canvas.and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok());
    let viewer = Viewer::new().map_err(|e| e.to_string())?;
    let options = eframe::WebOptions {
        depth_buffer: 24,
        ..eframe::WebOptions::default()
    };
    let runner = eframe::WebRunner::new();
    let started = runner.start(
        canvas.ok_or("the page has no canvas named board")?,
        options,
        Box::new(|_| Ok(Box::new(viewer))),
    );
    started.await.map_err(|e| format!("{e:?}"))
}

/// Starts the viewer on the page. What fails is written into the page's `message` element.
pub fn start() {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        let opened = open(&document).await;
        if let Some(message) = document.get_element_by_id("message") {
            message.set_text_content(opened.err().as_deref());
        }
    });
}
