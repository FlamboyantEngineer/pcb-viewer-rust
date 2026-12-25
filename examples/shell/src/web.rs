//! The start on the canvas of a web page.

use eframe::wasm_bindgen::JsCast as _;

async fn open<A: eframe::App + 'static, E: ToString>(
    page: &web_sys::Document,
    canvas: &str,
    query: &str,
    make: impl FnOnce(&[String]) -> Result<A, E>,
) -> Result<(), String> {
    let element = page.get_element_by_id(canvas);
    let element = element.and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok());
    let element = element.ok_or_else(|| format!("the page has no canvas named {canvas}"))?;
    let written = element.get_attribute("data-state").unwrap_or_default();
    let app = make(&crate::words(&written, query)).map_err(|e| e.to_string())?;
    let options = eframe::WebOptions {
        depth_buffer: 24,
        ..eframe::WebOptions::default()
    };
    let runner = eframe::WebRunner::new();
    let started = runner.start(element, options, Box::new(|_| Ok(Box::new(app))));
    started.await.map_err(|e| format!("{e:?}"))
}

/// Starts a viewer on the canvas with this id. `make` gets the words of the state, such as `lid=on`:
/// those in the canvas's `data-state`, for a page that is hosted where it gets no query, then those
/// of the query. What fails is written into the page's `message` element.
pub fn start<A: eframe::App + 'static, E: ToString>(
    canvas: &'static str,
    make: impl FnOnce(&[String]) -> Result<A, E> + 'static,
) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(page) = window.document() else {
        return;
    };
    let query = window.location().search().unwrap_or_default();
    wasm_bindgen_futures::spawn_local(async move {
        let opened = open(&page, canvas, &query, make).await;
        if let Some(message) = page.get_element_by_id("message") {
            message.set_text_content(opened.err().as_deref());
        }
    });
}
