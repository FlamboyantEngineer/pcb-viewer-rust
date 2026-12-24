//! The web page: the same viewer on the canvas of `web/index.html`.

use eframe::wasm_bindgen::JsCast as _;
use eframe::web_sys;

use crate::state::State;
use crate::viewer::Viewer;

/// The state in the page's query, such as `?lid=on&field=bump`. A page that is hosted where it gets
/// no query can have the same words in the canvas's `data-state`; the query is read after them.
fn state(window: &web_sys::Window, document: &web_sys::Document) -> Result<State, String> {
    let written = document
        .get_element_by_id("board")
        .and_then(|e| e.get_attribute("data-state"))
        .unwrap_or_default();
    let query = window.location().search().unwrap_or_default();
    let mut state = State::default();
    for word in (written.split('&')).chain(query.trim_start_matches('?').split('&')) {
        if !word.is_empty() {
            state
                .set(&word.replace("%2C", ","))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(state)
}

async fn open(document: &web_sys::Document, state: State) -> Result<(), String> {
    let canvas = document
        .get_element_by_id("board")
        .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        .ok_or("the page has no canvas named board")?;
    let viewer = Viewer::new(state).map_err(|e| e.to_string())?;
    let options = eframe::WebOptions {
        depth_buffer: 24,
        ..eframe::WebOptions::default()
    };
    eframe::WebRunner::new()
        .start(canvas, options, Box::new(|_| Ok(Box::new(viewer))))
        .await
        .map_err(|e| format!("{e:?}"))
}

/// Starts the viewer on the page. What fails is written into the page's `message` element.
pub fn start() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        let opened = match state(&window, &document) {
            Ok(state) => open(&document, state).await,
            Err(error) => Err(error),
        };
        if let Some(message) = document.get_element_by_id("message") {
            message.set_text_content(opened.err().as_deref());
        }
    });
}
