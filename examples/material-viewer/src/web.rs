//! The web page: the same window on the canvas of `examples/field-viewer/web/index.html`.

use eframe::wasm_bindgen::JsCast as _;
use eframe::web_sys::{Document, HtmlCanvasElement, window};

use crate::app::App;

/// The app in the state of the query, `?show=isolated`, or of the canvas's `data-state` where a page
/// gets no query.
async fn open(document: &Document, query: &str) -> Result<(), String> {
    let canvas = document.get_element_by_id("board");
    let canvas = canvas.ok_or("the page has no canvas named board")?;
    let written = canvas.get_attribute("data-state").unwrap_or_default();
    let mut app = App::new().map_err(|e| e.to_string())?;
    let words = query.trim_start_matches('?').split('&');
    if let Some(name) = words
        .chain([&*written])
        .find_map(|w| w.strip_prefix("show="))
        && !app.show_state(name).map_err(|e| e.to_string())?
    {
        return Err(format!("there is no state {name}"));
    }
    let canvas = canvas.dyn_into::<HtmlCanvasElement>();
    let canvas = canvas.map_err(|_| "the element named board is no canvas")?;
    let options = eframe::WebOptions {
        depth_buffer: 24,
        ..eframe::WebOptions::default()
    };
    let runner = eframe::WebRunner::new();
    let started = runner.start(canvas, options, Box::new(|_| Ok(Box::new(app))));
    started.await.map_err(|e| format!("{e:?}"))
}

/// Starts the example on the page. What fails is written into its `message` element.
pub fn start() {
    let Some(window) = window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let query = window.location().search().unwrap_or_default();
    wasm_bindgen_futures::spawn_local(async move {
        let failed = open(&document, &query).await.err();
        if let Some(message) = document.get_element_by_id("message") {
            message.set_text_content(failed.as_deref());
        }
    });
}
