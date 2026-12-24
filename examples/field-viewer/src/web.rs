//! The web page: the same viewer on the canvas of `web/index.html`.

use eframe::wasm_bindgen::JsCast as _;
use eframe::web_sys;

use crate::state::State;
use crate::viewer::Viewer;

/// The state in the page's query, such as `?lid=on&field=bump`.
fn state(window: &web_sys::Window) -> Result<State, String> {
    let query = window.location().search().unwrap_or_default();
    let mut state = State::default();
    for word in query.trim_start_matches('?').split('&') {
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
        let opened = match state(&window) {
            Ok(state) => open(&document, state).await,
            Err(error) => Err(error),
        };
        if let Some(message) = document.get_element_by_id("message") {
            message.set_text_content(opened.err().as_deref());
        }
    });
}
