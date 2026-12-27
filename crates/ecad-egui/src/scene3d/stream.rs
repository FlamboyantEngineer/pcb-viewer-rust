//! Bringing the models that load in the background into a view.

use ecad_scene::ModelStream;

use super::Scene3dView;

impl Scene3dView {
    /// Shows the models that `stream` has loaded since the last call. The view keeps its camera and layers.
    /// Returns whether it has something new. Call it in each frame, before the view is shown.
    ///
    /// ```no_run
    /// # use std::sync::Arc;
    /// # use ecad_egui::{ModelStream, Scene3dData, Scene3dView};
    /// # use pcb_scene3d::loaders::{LoadedModel, ModelError};
    /// # fn decode(_: &ecad_model::board::Model3d) -> Result<LoadedModel, ModelError> { Err(ModelError::Unknown) }
    /// # fn start(ctx: &egui::Context, board: Arc<ecad_model::Board>) {
    /// let mut scene = pcb_scene3d::build_scene(&board, &Default::default());
    /// scene.repeated_models_first(&board);
    /// let bare = Arc::new(Scene3dData::board_only(&scene));
    /// let mut view = Scene3dView::new(Arc::clone(&bare));
    /// let repaint = ctx.clone();
    /// let mut models = ModelStream::start(
    ///     bare,
    ///     Arc::new(scene),
    ///     board,
    ///     3,
    ///     |model, _stop| decode(model),
    ///     move || repaint.request_repaint(),
    /// );
    /// // In each frame:
    /// view.load_from(&mut models);
    /// if let Some((done, total)) = models.progress() { /* show it */ }
    /// # }
    /// ```
    pub fn load_from(&mut self, stream: &mut ModelStream) -> bool {
        stream.poll().map(|data| self.set_data(data)).is_some()
    }
}
