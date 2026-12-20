//! Styled images and flat masks of chosen layers and nets, on one shared frame.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use ecad_draw::{DrawLayer, Drawing, LayerKind};
use ecad_model::{Board, Layer, Side};
use resvg::{tiny_skia, usvg};

use crate::color::fade;
use crate::direct;
use crate::raster::{BoardDrawing, ItemKind, drawing, layer_mask_in};
use crate::{Error, Frame, FrameSpec, Image, Mask, Result};

/// Most images one request may ask for: each costs the agent context.
pub const MAX_IMAGES: usize = 6;

/// How an image looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Look {
    /// The viewer's colours and text, anti-aliased, for looking at.
    #[default]
    Styled,
    /// White where the chosen layers (and nets) have anything, black elsewhere, no
    /// anti-aliasing: a pixel is covered or not. For comparing.
    Mask,
}

/// What happens to objects outside the requested nets and kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Others {
    /// Faded toward the background, as the viewer's net highlight does.
    #[default]
    Dim,
    /// Nonmatching copper is left out and other layers are faded.
    Hide,
    /// Drawn as usual.
    Show,
}

/// One image of a request.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct ImageSpec {
    /// Styled or mask.
    pub look: Look,
    /// Layers to draw. `None` draws what the viewer shows when a board opens (copper,
    /// silkscreen, outline) for a styled image, and every copper layer for a mask.
    /// `Layer::Drill` draws the drill holes.
    pub layers: Option<Vec<Layer>>,
    /// Nets to highlight (styled) or to keep (mask), by index in `Board::nets`. Empty
    /// highlights nothing and keeps everything.
    pub nets: BTreeSet<usize>,
    /// Styled: how to draw everything outside the net and kind selection.
    pub others: Others,
    /// Styled: which side's layers are in front. The frame decides mirroring.
    pub side: Side,
    /// Styled: draw drill holes on top. Masks always cut holes out of copper.
    pub hide_holes: bool,
    /// Object kinds to highlight on styled copper layers or retain in a mask.
    /// When supplied with nets, both filters must match. `None` accepts all kinds.
    pub kinds: Option<Vec<ItemKind>>,
}

/// Images that share a frame.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct CaptureRequest {
    /// The shared frame.
    pub frame: FrameSpec,
    /// Up to [`MAX_IMAGES`] images.
    pub images: Vec<ImageSpec>,
}

/// The images of a request and the frame they share.
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    /// Pixel grid of every image.
    pub frame: Frame,
    /// One image per [`ImageSpec`], in order.
    pub images: Vec<Image>,
}

/// Draws every image of `request` on one frame.
///
/// # Errors
///
/// Fails with no images or more than [`MAX_IMAGES`], an unknown net, or a frame that
/// cannot be made ([`Frame::for_board`]).
pub fn capture(board: &Board, request: &CaptureRequest) -> Result<Captured> {
    if request.images.is_empty() {
        return Err(Error::new("no_images", "Ask for at least one image"));
    }
    if request.images.len() > MAX_IMAGES {
        return Err(Error::new(
            "too_many_images",
            format!(
                "At most {MAX_IMAGES} images per request; split it (the frame stays the same for the same frame settings)"
            ),
        ));
    }
    let frame = Frame::for_board(board, &request.frame)?;
    let mut top: Option<BoardDrawing> = None;
    let mut bottom: Option<BoardDrawing> = None;
    let mut images = Vec::new();
    for spec in &request.images {
        check_nets(board, &spec.nets)?;
        let slot = if spec.side == Side::Top {
            &mut top
        } else {
            &mut bottom
        };
        let d = slot.get_or_insert_with(|| drawing(board, spec.side));
        images.push(match spec.look {
            Look::Styled => styled_in(d, &frame, spec)?,
            Look::Mask => mask_in(board, d, &frame, spec).to_image(),
        });
    }
    Ok(Captured { frame, images })
}

pub(crate) fn check_nets(board: &Board, nets: &BTreeSet<usize>) -> Result<()> {
    match nets.iter().find(|n| **n >= board.nets.len()) {
        Some(n) => Err(Error::new(
            "unknown_net",
            format!(
                "Net {n} does not exist; the board has {} nets",
                board.nets.len()
            ),
        )),
        None => Ok(()),
    }
}

/// The styled image `spec` asks for on `frame`.
///
/// # Errors
///
/// Fails on an unknown net, or when the drawing cannot be rasterised.
pub fn render_styled(board: &Board, frame: &Frame, spec: &ImageSpec) -> Result<Image> {
    check_nets(board, &spec.nets)?;
    styled_in(&drawing(board, spec.side), frame, spec)
}

/// The mask `spec` asks for on `frame`: the union of its layers, only its nets when it
/// names any, with drill holes cut out of copper.
pub fn render_mask(board: &Board, frame: &Frame, spec: &ImageSpec) -> Mask {
    mask_in(board, &drawing(board, Side::Top), frame, spec)
}

fn mask_in(board: &Board, d: &BoardDrawing, frame: &Frame, spec: &ImageSpec) -> Mask {
    let layers = spec.layers.clone().unwrap_or_else(|| board.copper_layers());
    let nets = (!spec.nets.is_empty()).then_some(&spec.nets);
    let mut m = Mask::new(frame);
    for l in layers {
        m = m.or(&layer_mask_in(d, frame, l, nets, spec.kinds.as_deref()));
    }
    m
}

/// Share of a colour that stays when it is dimmed.
const DIM_KEEP: f32 = 0.35;

fn styled_in(d: &BoardDrawing, frame: &Frame, spec: &ImageSpec) -> Result<Image> {
    let base = &d.drawing;
    let wanted: Option<Vec<String>> = spec
        .layers
        .as_ref()
        .map(|ls| ls.iter().map(|l| l.key()).collect());
    let shown = |l: &DrawLayer| -> bool {
        if l.key == "holes" {
            return !spec.hide_holes;
        }
        match &wanted {
            Some(keys) => keys.contains(&l.key),
            None => l.visible,
        }
    };
    let bg = base.background;
    let selected = |it: &ecad_draw::Item| {
        (spec.nets.is_empty() || it.net.is_some_and(|n| spec.nets.contains(&n)))
            && spec
                .kinds
                .as_ref()
                .is_none_or(|kinds| kinds.contains(&ItemKind::of(it)))
    };
    let mut layers: Vec<DrawLayer> = Vec::new();
    let mut overlays: Vec<DrawLayer> = Vec::new();
    for l in base.layers.iter().filter(|l| shown(l)) {
        if l.key == "holes" {
            let mut holes = l.clone();
            if let Some(ls) = &spec.layers
                && !ls.contains(&Layer::Drill)
                && ls.iter().any(|l| l.is_copper())
            {
                let mut spans = d.spans.iter();
                holes.items.retain(|_| {
                    spans
                        .next()
                        .is_some_and(|s| ls.iter().any(|&l| s.contains(l)))
                });
            }
            layers.push(holes);
            continue;
        }
        if (spec.nets.is_empty() && spec.kinds.is_none()) || spec.others == Others::Show {
            layers.push(l.clone());
            continue;
        }
        let copper = l.kind == LayerKind::Copper;
        let mut dim = DrawLayer {
            items: Vec::new(),
            key: l.key.clone(),
            name: l.name.clone(),
            kind: l.kind,
            color: l.color,
            visible: l.visible,
            grid_pitch: l.grid_pitch,
        };
        for it in &l.items {
            if copper && !it.clear && spec.others == Others::Hide && !selected(it) {
                continue;
            }
            let mut it = it.clone();
            if !it.clear {
                it.color = Some(fade(
                    it.color.unwrap_or(l.color.with_alpha(255)),
                    bg,
                    DIM_KEEP,
                ));
            }
            dim.items.push(it);
        }
        layers.push(dim);
        if copper {
            // Repeat matching copper above every layer, keeping clear polarity in order.
            let mut over = l.clone();
            over.key = format!("{}#nets", l.key);
            over.color = l.color.with_alpha(255);
            over.items.retain(|it| it.clear || selected(it));
            if over.items.iter().any(|it| !it.clear) {
                overlays.push(over);
            }
        }
    }
    // Holes stay on top of the overlays.
    let holes = layers
        .iter()
        .position(|l| l.key == "holes")
        .map(|i| layers.remove(i));
    layers.extend(overlays);
    layers.extend(holes);
    let d = Drawing {
        targets: ecad_draw::SelectionTargets::default(),
        layers,
        frame: frame.bounds(),
        background: base.background,
        substrate: base.substrate.clone(),
        substrate_regions: base.substrate_regions.clone(),
        mirrored: frame.mirrored,
        images: base.images.clone(),
    };
    // Painted straight from the display list; the SVG renderer remains for pictures and
    // outline-font text.
    if direct::supported(&d)
        && let Some(image) = direct::render(&d, frame)
    {
        return Ok(image);
    }
    let svg = ecad_svg::render_drawing(&d, &|_| true);
    rasterize(&svg, frame)
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_font_data(ecad_draw::lettering::SANS.to_vec());
            db.load_font_data(ecad_draw::lettering::SERIF.to_vec());
            db.set_sans_serif_family("Liberation Sans");
            db.set_serif_family("Liberation Serif");
            db.set_monospace_family("Liberation Sans");
            Arc::new(db)
        })
        .clone()
}

/// Renders an SVG whose view box is exactly `frame` onto `frame`'s pixels.
fn rasterize(svg: &str, frame: &Frame) -> Result<Image> {
    let opt = usvg::Options {
        fontdb: fonts(),
        font_family: "Liberation Sans".into(),
        ..usvg::Options::default()
    };
    let tree =
        usvg::Tree::from_str(svg, &opt).map_err(|e| Error::new("render_failed", e.to_string()))?;
    let size = tree.size();
    let mut pixmap = tiny_skia::Pixmap::new(frame.width, frame.height)
        .ok_or_else(|| Error::new("render_failed", "empty image"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(
            frame.width as f32 / size.width(),
            frame.height as f32 / size.height(),
        ),
        &mut pixmap.as_mut(),
    );
    Ok(Image::from_pixmap(&pixmap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::slot_board;

    fn req(images: Vec<ImageSpec>) -> CaptureRequest {
        CaptureRequest {
            frame: FrameSpec {
                max_width: 400,
                max_height: 400,
                ..FrameSpec::default()
            },
            images,
        }
    }

    #[test]
    fn styled_copper_intersects_kinds_with_nets_and_keeps_context() {
        let mut board = slot_board();
        // The front track and the rear zone now share a net.
        board.tracks[0].net = Some(0);
        let all = ImageSpec {
            nets: BTreeSet::from([0]),
            ..Default::default()
        };
        let tracks = ImageSpec {
            kinds: Some(vec![ItemKind::Track]),
            ..all.clone()
        };
        let result = capture(
            &board,
            &req(vec![
                all,
                tracks.clone(),
                ImageSpec {
                    others: Others::Hide,
                    ..tracks.clone()
                },
                ImageSpec {
                    nets: BTreeSet::from([1]),
                    ..tracks.clone()
                },
                ImageSpec {
                    nets: BTreeSet::new(),
                    ..tracks
                },
            ]),
        )
        .unwrap();
        let pixel = |i: usize, at| {
            let (x, y) = result.frame.pixel_of(at).unwrap();
            result.images[i].pixel(x, y)
        };
        let track = [12.0, 10.0];
        let zone = [10.0, 5.0];
        assert_eq!(pixel(1, track), pixel(2, track));
        assert_ne!(pixel(1, track), pixel(3, track));
        assert_ne!(pixel(1, zone), pixel(0, zone));
        assert_ne!(pixel(1, zone), pixel(2, zone));
        assert_eq!(pixel(1, zone), pixel(3, zone));
        assert_eq!(pixel(1, track), pixel(4, track));
        assert_eq!(pixel(1, zone), pixel(4, zone));
    }

    #[test]
    fn images_share_the_frame_and_dim_other_nets() {
        let b = slot_board();
        let out = capture(
            &b,
            &req(vec![
                ImageSpec::default(),
                ImageSpec {
                    nets: BTreeSet::from([1]),
                    ..ImageSpec::default()
                },
                ImageSpec {
                    look: Look::Mask,
                    layers: Some(vec![Layer::BOTTOM_COPPER]),
                    ..ImageSpec::default()
                },
                ImageSpec {
                    side: Side::Bottom,
                    ..ImageSpec::default()
                },
            ]),
        )
        .unwrap();
        let f = out.frame;
        // 44 × 24 mm with the margin, fitted to 400 px wide.
        assert_eq!((f.width, f.height), (400, 219));
        assert!(
            out.images
                .iter()
                .all(|i| (i.width, i.height) == (f.width, f.height))
        );
        let (x, y) = f.pixel_of([10.0, 5.0]).unwrap();
        let plain = out.images[0].pixel(x, y);
        let dimmed = out.images[1].pixel(x, y);
        let sum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
        assert!(sum(dimmed) < sum(plain), "{plain:?} {dimmed:?}");
        // The highlighted track keeps its colour (top copper red).
        let (tx, ty) = f.pixel_of([12.0, 10.0]).unwrap();
        let track = out.images[1].pixel(tx, ty);
        assert!(track[0] > 150 && track[1] < 90, "{track:?}");
        // The mask is flat white on the plane, black in the slot.
        assert_eq!(out.images[2].pixel(x, y), [255, 255, 255, 255]);
        let (sx, sy) = f.pixel_of([20.0, 5.0]).unwrap();
        assert_eq!(out.images[2].pixel(sx, sy), [0, 0, 0, 255]);
    }

    /// Styled images are painted from the display list; they match what the SVG writer
    /// and resvg draw for the same drawing, cut-outs, layer opacity and both sides included.
    #[test]
    fn direct_painting_matches_the_svg_rendering() {
        let b = slot_board();
        for side in [Side::Top, Side::Bottom] {
            let d = drawing(&b, side);
            let frame = Frame::for_board(&b, &req(Vec::new()).frame).unwrap();
            let frame = Frame {
                mirrored: side == Side::Bottom,
                ..frame
            };
            let mut d2 = d.drawing;
            d2.frame = frame.bounds();
            d2.mirrored = frame.mirrored;
            assert!(direct::supported(&d2));
            let direct = direct::render(&d2, &frame).unwrap();
            let svg = rasterize(&ecad_svg::render_drawing(&d2, &|_| true), &frame).unwrap();
            let total: u64 = direct
                .rgba
                .iter()
                .zip(&svg.rgba)
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            let far = direct
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(svg.rgba.as_chunks::<4>().0)
                .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 48))
                .count();
            let mean = total as f64 / direct.rgba.len() as f64;
            assert!(
                mean < 0.5 && far * 1000 < direct.rgba.len() / 4,
                "{side:?}: {mean} {far}"
            );
        }
    }

    #[test]
    fn limits() {
        let b = slot_board();
        assert_eq!(
            capture(&b, &req(vec![ImageSpec::default(); 7]))
                .unwrap_err()
                .code,
            "too_many_images"
        );
        let bad = ImageSpec {
            nets: BTreeSet::from([9]),
            ..ImageSpec::default()
        };
        assert_eq!(
            capture(&b, &req(vec![bad])).unwrap_err().code,
            "unknown_net"
        );
    }
}
