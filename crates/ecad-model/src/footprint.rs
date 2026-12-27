//! From a part on a board to its footprint as a library has it, and back.

use crate::board::{
    Board, BoardText, Component, ComponentId, Graphic, Hole, Jumper, ModelSource, Pad, PadShape,
    Track, Via, Zone,
};
use crate::geometry::{Contour, Point, Polygon, Shape, normalize_degrees};
use crate::layer::{Layer, LayerSpan, Side};

impl Board {
    /// The layer on which the artwork of a part is after the part changed sides. An inner copper layer counts from the
    /// other side of this board then, and layers of [`Board::layer_pairs`] are exchanged. A layer without a
    /// counterpart stays.
    #[must_use]
    pub fn flipped_layer(&self, layer: Layer) -> Layer {
        for &[a, b] in &self.layer_pairs {
            if a == layer {
                return b;
            }
            if b == layer {
                return a;
            }
        }
        match layer {
            Layer::Copper(n) if n > 0 && n < u8::MAX => {
                let last = self.copper_layer_count.saturating_sub(1);
                last.checked_sub(n)
                    .filter(|&other| other > 0)
                    .map_or(layer, Layer::Copper)
            }
            _ => layer.flipped(),
        }
    }

    /// A part of this board as a footprint: a board with this one component at the origin, on the top side and not
    /// turned, and with all that belongs to it. `None` when there is no such component.
    ///
    /// Of the component it has what a footprint has: its name and library, the 3D models, the height, what it is
    /// left out of and its net ties. Designator, value, properties, nets, pin names and ids are those of the placed part and stay
    /// behind. The text of an inscription is as on the board, also for a [designator](crate::board::TextRole). The
    /// layers are those of the board. A drawing of a bottom part on a layer that
    /// [does not change](Board::flipped_layer) with the side stays there.
    #[must_use]
    pub fn footprint_of(&self, component: ComponentId) -> Option<Board> {
        let part = self.components.get(component)?;
        let way = Way {
            part,
            home: true,
            layers: self,
        };
        let mut out = way.items(self, |owner| owner == Some(component), 0);
        out.thickness = self.thickness;
        out.layers.clone_from(&self.layers);
        out.copper_layer_count = self.copper_layer_count;
        let mut own = Component {
            footprint: part.footprint.clone(),
            library: part.library.clone(),
            models: part.models.clone(),
            analysis_models: part.analysis_models.clone(),
            height: part.height,
            exclude_from_bom: part.exclude_from_bom,
            exclude_from_position: part.exclude_from_position,
            board_only: part.board_only,
            net_ties: part.net_ties.clone(),
            ..Component::default()
        };
        way.bodies(&mut own);
        out.components.push(own);
        Some(out)
    }

    /// Puts a footprint on this board: the inverse of [`Board::footprint_of`]. `footprint` is a board as a library
    /// has it, with one component at the origin on the top side; all its pads, tracks, vias, zones, drawings, texts
    /// and holes become those of the new part. `rotation` is as in [`Component::rotation`].
    ///
    /// The part has no net, no id and no designator yet beside what the component of the footprint has: the caller
    /// sets them, and the text of its designator.
    ///
    /// ```
    /// use ecad_model::board::{Board, Component, Pad};
    /// use ecad_model::{Point, Side};
    ///
    /// let pad = Pad { component: Some(0), position: Point::from_mm(1.0, 2.0), ..Pad::default() };
    /// let footprint = Board { components: vec![Component::default()], pads: vec![pad], ..Board::new(2) };
    /// let mut board = Board::new(4);
    /// let part = board.place_footprint(&footprint, Point::from_mm(10.0, 10.0), 0.0, Side::Bottom);
    /// board.components[part].designator = "R1".into();
    /// assert_eq!(board.pads[0].position, Point::from_mm(11.0, 8.0));
    /// assert_eq!(board.footprint_of(part).unwrap().pads, footprint.pads);
    /// ```
    pub fn place_footprint(
        &mut self,
        footprint: &Board,
        at: Point,
        rotation: f64,
        side: Side,
    ) -> ComponentId {
        let index = self.components.len();
        let mut part = footprint.components.first().cloned().unwrap_or_default();
        part.position = at;
        part.rotation = normalized(rotation);
        part.side = side;
        part.id = None;
        let way = Way {
            part: &part,
            home: false,
            layers: self,
        };
        let new = way.items(footprint, |_| true, index);
        let mut placed = part.clone();
        way.bodies(&mut placed);
        let first_pad = self.pads.len();
        self.components.push(placed);
        self.pads.extend(new.pads);
        self.tracks.extend(new.tracks);
        self.vias.extend(new.vias);
        self.zones.extend(new.zones);
        self.graphics.extend(new.graphics);
        self.texts.extend(new.texts);
        self.holes.extend(new.holes);
        self.jumpers.extend(new.jumpers.into_iter().map(|mut j| {
            j.pads.iter_mut().for_each(|pad| *pad += first_pad);
            j
        }));
        index
    }
}

/// The way of a footprint between its own frame and its place on a board.
struct Way<'a> {
    /// Its place on the board.
    part: &'a Component,
    /// Off the board, rather than onto it.
    home: bool,
    /// The board that says which layers are the other side of each other.
    layers: &'a Board,
}

impl Way<'_> {
    fn is_over(&self) -> bool {
        self.part.side == Side::Bottom
    }

    fn point(&self, p: Point) -> Point {
        if self.home {
            self.part.board_to_local(p)
        } else {
            self.part.local_to_board(p)
        }
    }

    /// How far everything is turned, after it was mirrored for the other side.
    fn turn(&self) -> f64 {
        // To mirror, turn and mirror again is to turn the other way: over the bottom both ways are the same.
        if self.home && !self.is_over() {
            -self.part.rotation
        } else {
            self.part.rotation
        }
    }

    fn angle(&self, angle: f64) -> f64 {
        normalized(self.turn() + if self.is_over() { -angle } else { angle })
    }

    fn layer(&self, layer: Layer) -> Layer {
        if self.is_over() {
            self.layers.flipped_layer(layer)
        } else {
            layer
        }
    }

    fn span(&self, span: LayerSpan) -> LayerSpan {
        if self.is_over() {
            LayerSpan {
                from: self.layer(span.to),
                to: self.layer(span.from),
            }
        } else {
            span
        }
    }

    fn contour(&self, contour: &Contour) -> Contour {
        contour.mapped(|p| self.point(p), self.is_over())
    }

    fn polygon(&self, polygon: &Polygon) -> Polygon {
        Polygon {
            outline: self.contour(&polygon.outline),
            holes: polygon.holes.iter().map(|h| self.contour(h)).collect(),
        }
    }

    fn shape(&self, shape: &Shape) -> Shape {
        shape.mapped(|p| self.point(p), self.turn(), self.is_over())
    }

    /// Moves the bodies that are drawn in board coordinates. Other models are in the frame of the part already.
    fn bodies(&self, part: &mut Component) {
        for model in part.all_models_mut() {
            if let ModelSource::Extruded { outline, .. } = &mut model.source {
                *outline = self.contour(outline);
            }
        }
    }

    /// The items of `from` that `is_own` takes, moved and as those of the component `owner`.
    fn items(
        &self,
        from: &Board,
        is_own: impl Fn(Option<ComponentId>) -> bool,
        owner: ComponentId,
    ) -> Board {
        let component = Some(owner);
        let mut out = Board::default();
        let mut pad_places = vec![None; from.pads.len()];
        let pads = from.pads.iter().zip(&mut pad_places);
        for (pad, place) in pads.filter(|(p, _)| is_own(p.component)) {
            *place = Some(out.pads.len());
            out.pads.push(self.pad(pad, component));
        }
        let place_of = |pad: &usize| pad_places.get(*pad).copied().flatten();
        let jumpers = from.jumpers.iter().filter_map(|jumper| {
            let pads: Option<Vec<usize>> = jumper.pads.iter().map(place_of).collect();
            Some(Jumper {
                pads: pads.filter(|pads| !pads.is_empty())?,
                ..jumper.clone()
            })
        });
        out.jumpers = jumpers.collect();
        let tracks = from.tracks.iter().filter(|t| is_own(t.component));
        let tracks = tracks.map(|t| Track {
            layer: self.layer(t.layer),
            width: t.width,
            shape: self.shape(&t.shape),
            net: None,
            component,
            id: None,
        });
        out.tracks = tracks.collect();
        let vias = from.vias.iter().filter(|v| is_own(v.component));
        out.vias = vias.map(|v| self.via(v, component)).collect();
        let zones = from.zones.iter().filter(|z| is_own(z.component));
        let zones = zones.map(|z| Zone {
            layer: self.layer(z.layer),
            net: None,
            outline: self.contour(&z.outline),
            holes: z.holes.iter().map(|h| self.contour(h)).collect(),
            fill: z.fill.iter().map(|p| self.polygon(p)).collect(),
            component,
            id: None,
            ..z.clone()
        });
        out.zones = zones.collect();
        let graphics = from.graphics.iter().filter(|g| is_own(g.component));
        let graphics = graphics.map(|g| Graphic {
            layer: self.layer(g.layer),
            shape: self.shape(&g.shape),
            component,
            net: None,
            id: None,
            ..g.clone()
        });
        out.graphics = graphics.collect();
        let texts = from.texts.iter().filter(|t| is_own(t.component));
        out.texts = texts.map(|t| self.text(t, component)).collect();
        let holes = from.holes.iter().filter(|h| is_own(h.component));
        out.holes = holes.map(|h| self.hole(h, component)).collect();
        out
    }

    fn text(&self, text: &BoardText, component: Option<ComponentId>) -> BoardText {
        let mut text = text.clone();
        text.layer = self.layer(text.layer);
        text.component = component;
        text.id = None;
        text.text.position = self.point(text.text.position);
        text.text.rotation = self.angle(text.text.rotation);
        if self.is_over() {
            // To mirror about the axis along a text is to turn it by half and mirror it across.
            text.text.rotation = normalized(text.text.rotation + 180.0);
            text.text.style.mirrored = !text.text.style.mirrored;
        }
        text
    }

    fn pad(&self, pad: &Pad, component: Option<ComponentId>) -> Pad {
        let mut pad = pad.clone();
        pad.component = component;
        pad.net = None;
        pad.id = None;
        pad.function = None;
        pad.position = self.point(pad.position);
        pad.rotation = self.angle(pad.rotation);
        if !self.is_over() {
            return pad;
        }
        turn_over(&mut pad.shape);
        for (layer, copper) in &mut pad.layer_overrides {
            *layer = self.layer(*layer);
            turn_over(&mut copper.shape);
            copper.offset.y = copper.offset.y.saturating_neg();
        }
        pad.copper = pad.copper.map(|span| self.span(span));
        pad.mask.reverse();
        pad.paste.reverse();
        if let Some(drill) = &mut pad.drill {
            drill.offset.y = drill.offset.y.saturating_neg();
            drill.slot_rotation = normalized(-drill.slot_rotation);
        }
        pad
    }

    fn via(&self, via: &Via, component: Option<ComponentId>) -> Via {
        let mut via = via.clone();
        via.component = component;
        via.net = None;
        via.id = None;
        via.position = self.point(via.position);
        via.span = self.span(via.span);
        for (layer, _) in &mut via.layer_diameters {
            *layer = self.layer(*layer);
        }
        if self.is_over() {
            via.mask.reverse();
            via.protection.plugged.reverse();
            via.protection.covered.reverse();
        }
        via
    }

    /// The drill of a hole has its angle and its offset on the axes of the board.
    fn hole(&self, hole: &Hole, component: Option<ComponentId>) -> Hole {
        let mut hole = hole.clone();
        hole.component = component;
        hole.id = None;
        let center = self.point(hole.position + hole.drill.offset);
        hole.position = self.point(hole.position);
        hole.drill.offset = center - hole.position;
        hole.drill.slot_rotation = self.angle(hole.drill.slot_rotation);
        hole.span = hole.span.map(|span| self.span(span));
        if self.is_over() {
            hole.protection.plugged.reverse();
            hole.protection.covered.reverse();
        }
        hole
    }
}

/// An angle from 0 up to 360 degrees. A negative zero would be written with its sign.
fn normalized(angle: f64) -> f64 {
    normalize_degrees(angle) + 0.0
}

/// Mirrors a pad's shape about its own X axis.
fn turn_over(shape: &mut PadShape) {
    match shape {
        PadShape::Chamfered { corners, .. } => {
            let [top_left, top_right, bottom_left, bottom_right] = *corners;
            *corners = [bottom_left, bottom_right, top_left, top_right];
        }
        PadShape::Trapezoid { delta } => delta.height = delta.height.saturating_neg(),
        PadShape::Custom { polygons } => {
            let over = |p: Point| Point::new(p.x, p.y.saturating_neg());
            for polygon in polygons {
                polygon.outline = polygon.outline.mapped(over, true);
                for hole in &mut polygon.holes {
                    *hole = hole.mapped(over, true);
                }
            }
        }
        PadShape::Circle
        | PadShape::Rect
        | PadShape::Oval
        | PadShape::RoundRect { .. }
        | PadShape::Octagon => {}
    }
}
