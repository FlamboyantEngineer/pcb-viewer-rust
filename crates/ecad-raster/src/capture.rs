//! Styled images and flat masks of chosen layers and nets, on one shared frame.

use std::collections::BTreeSet;

use ecad_draw::board::HOLES_KEY;
use ecad_draw::{DrawLayer, Drawing, LayerKind};
use ecad_model::{Board, Layer, Side};

use crate::color::fade;
use crate::direct;
use crate::raster::{BoardDrawing, ItemKind, layer_mask_in};
use crate::renderer::BoardRenderer;
use crate::{Error, ErrorCode, Frame, FrameSpec, Image, Mask, Result};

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

impl Look {
    /// Every look, the default first.
    pub const ALL: [Look; 2] = [Look::Styled, Look::Mask];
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

impl Others {
    /// Every choice, the default first.
    pub const ALL: [Others; 3] = [Others::Dim, Others::Hide, Others::Show];
}

/// One image of a request.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct ImageSpec {
    /// Styled or mask.
    pub look: Look,
    /// Layers to draw. `None` draws what the viewer shows when a board opens (copper,
    /// silkscreen, outline) for a styled image, and every copper layer for a mask.
    /// `Layer::Drill` draws the drill holes, in a mask those of the chosen nets and kinds.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
    pub layers: Option<Vec<Layer>>,
    /// Nets to highlight (styled) or to keep (mask), by index in `Board::nets`. Empty
    /// highlights nothing and keeps everything.
    pub nets: BTreeSet<usize>,
    /// Styled: how to draw everything outside the net and kind selection.
    pub others: Others,
    /// Styled: which side's layers are in front. The frame decides mirroring.
    pub side: Side,
    /// Styled: leave out the drill holes, which are drawn on top by default. Masks always cut
    /// holes out of copper.
    pub hide_holes: bool,
    /// Object kinds to highlight on styled copper layers or retain in a mask.
    /// When supplied with nets, both filters must match. `None` accepts all kinds.
    pub kinds: Option<Vec<ItemKind>>,
}

/// Images that share a frame.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct CaptureRequest {
    /// The shared frame.
    pub frame: FrameSpec,
    /// The images, one at least. [`Limits`](crate::Limits) bound them.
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
/// Fails with no images, an unknown net, an empty list of layers or kinds (`invalid_request`), a
/// frame that cannot be made ([`Frame::for_board`]), or more than the [`Limits`](crate::Limits)
/// allow, which [`BoardRenderer::with_limits`] sets.
pub fn capture(board: &Board, request: &CaptureRequest) -> Result<Captured> {
    BoardRenderer::new(board).capture(request)
}

pub(crate) fn capture_in(on: &BoardRenderer<'_>, request: &CaptureRequest) -> Result<Captured> {
    if request.images.is_empty() {
        return Err(Error::new(ErrorCode::NoImages, "Ask for at least one image").at("images"));
    }
    let frame = on.frame(&request.frame)?;
    on.limits
        .check(&frame, request.images.len(), true)
        .map_err(|e| e.at("images"))?;
    for (i, spec) in request.images.iter().enumerate() {
        check_nets(on.board, "nets", &spec.nets)
            .and_then(|()| check_choice("layers", spec.layers.as_deref()))
            .and_then(|()| check_choice("kinds", spec.kinds.as_deref()))
            .map_err(|e| e.within(&format!("images[{i}].")))?;
    }
    let images = request.images.iter().map(|spec| match spec.look {
        Look::Styled => on.styled(&frame, spec),
        Look::Mask => Ok(on.mask(&frame, spec).to_image()),
    });
    Ok(Captured {
        frame,
        images: images.collect::<Result<_>>()?,
    })
}

/// Refuses a filter that is there and lets nothing through: a caller that leaves a filter open
/// leaves it out.
pub(crate) fn check_choice<T>(field: &str, chosen: Option<&[T]>) -> Result<()> {
    if chosen.is_some_and(<[T]>::is_empty) {
        return Err(Error::invalid(
            field,
            "An empty choice lets nothing through: name at least one or leave it out",
        ));
    }
    Ok(())
}

/// [`check_choice`] and [`check_nets`] of an optional choice of nets.
pub(crate) fn check_net_choice(
    board: &Board,
    field: &str,
    nets: Option<&BTreeSet<usize>>,
) -> Result<()> {
    let Some(nets) = nets else { return Ok(()) };
    if nets.is_empty() {
        return check_choice::<usize>(field, Some(&[]));
    }
    check_nets(board, field, nets)
}

/// Refuses a length that is not finite and positive, or with `zero` not negative.
pub(crate) fn check_length(field: &str, mm: Option<f32>, zero: bool) -> Result<()> {
    match mm {
        Some(v) if !(v.is_finite() && (v > 0.0 || (zero && v == 0.0))) => Err(Error::invalid(
            field,
            if zero {
                "The length must be 0 or more"
            } else {
                "The length must be over 0"
            },
        )),
        _ => Ok(()),
    }
}

/// Refuses a net the board does not have.
pub(crate) fn check_nets(board: &Board, field: &str, nets: &BTreeSet<usize>) -> Result<()> {
    match nets.iter().find(|n| **n >= board.nets.len()) {
        Some(n) => Err(Error::unknown(ErrorCode::UnknownNet, "net", field, n)),
        None => Ok(()),
    }
}

/// The styled image `spec` asks for on `frame`.
///
/// # Errors
///
/// Fails on an unknown net, or a frame that is not valid ([`Frame::is_valid`]).
pub fn render_styled(board: &Board, frame: &Frame, spec: &ImageSpec) -> Result<Image> {
    BoardRenderer::new(board).styled(frame, spec)
}

/// The mask `spec` asks for on `frame`: the union of its layers, only its nets when it
/// names any, with drill holes cut out of copper. It has no pixels when the frame does not
/// fit the default [`Limits`](crate::Limits); [`BoardRenderer::mask`] has those of the host.
pub fn render_mask(board: &Board, frame: &Frame, spec: &ImageSpec) -> Mask {
    BoardRenderer::new(board).mask(frame, spec)
}

pub(crate) fn mask_in(board: &Board, d: &BoardDrawing, frame: &Frame, spec: &ImageSpec) -> Mask {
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

pub(crate) fn styled_in(d: &BoardDrawing, frame: &Frame, spec: &ImageSpec) -> Result<Image> {
    let base = &d.drawing;
    let shown = |l: &DrawLayer| l.is_chosen(spec.layers.as_deref(), !spec.hide_holes);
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
        if l.key == HOLES_KEY {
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
        let mut dim = l.emptied();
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
    // Holes, labels and missing connections stay on top of the overlays.
    let (tops, mut layers): (Vec<_>, Vec<_>) = layers.into_iter().partition(|l| l.layer.is_none());
    layers.extend(overlays);
    layers.extend(tops);
    let d = Drawing {
        targets: ecad_draw::SelectionTargets::default(),
        layers,
        frame: frame.bounds(),
        background: base.background,
        substrate: base.substrate.clone(),
        substrate_regions: base.substrate_regions.clone(),
        mirrored: frame.mirrored,
        images: Vec::new(),
    };
    direct::render(&d, &base.images, frame)
        .ok_or_else(|| Error::new(ErrorCode::RenderFailed, "The image has no pixels"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::drawing;
    use crate::raster::tests::slot_board;
    use ecad_draw::board::BoardOptions;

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

    /// PV-RAST-2.8: a filter that lets nothing through is refused by its name.
    #[test]
    fn an_empty_filter_is_an_error() {
        let refused = |spec| {
            let e = capture(&slot_board(), &req(vec![spec])).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidRequest);
            e.field
        };
        let layers = refused(ImageSpec {
            layers: Some(vec![]),
            ..ImageSpec::default()
        });
        assert_eq!(layers.as_deref(), Some("images[0].layers"));
        let kinds = refused(ImageSpec {
            kinds: Some(vec![]),
            ..ImageSpec::default()
        });
        assert_eq!(kinds.as_deref(), Some("images[0].kinds"));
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

    /// Every pixel of a styled image: the drawing's colours composited by hand.
    #[test]
    fn styled_layers_keep_cutouts_opacity_and_sides() {
        let b = slot_board();
        let f = Frame::for_board(&b, &req(Vec::new()).frame).unwrap();
        for side in [Side::Top, Side::Bottom] {
            let f = Frame {
                mirrored: side == Side::Bottom,
                ..f
            };
            let spec = ImageSpec {
                side,
                ..ImageSpec::default()
            };
            let image = render_styled(&b, &f, &spec).unwrap();
            let at = |p| {
                let (x, y) = f.pixel_of(p).unwrap();
                image.pixel(x, y)
            };
            let options = BoardOptions {
                side,
                ..BoardOptions::default()
            };
            let d = drawing(&b, &options).drawing;
            let over = |under: [u8; 4], c: ecad_draw::Rgba| {
                let a = f32::from(c.0[3]) / 255.0;
                std::array::from_fn::<u8, 4, _>(|i| match i {
                    3 => 255,
                    _ => (f32::from(under[i]) * (1.0 - a) + f32::from(c.0[i]) * a).round() as u8,
                })
            };
            let close = |got: [u8; 4], want: [u8; 4]| {
                assert!(
                    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2),
                    "{side:?}: {got:?} {want:?}"
                );
            };
            let page = over([0; 4], d.background);
            close(at([-1.0, 10.0]), page);
            // Through the slot of the plane: bare board.
            let board = d.substrate.as_ref().map_or(page, |s| over(page, s.1));
            close(at([20.0, 5.0]), board);
            // The plane at its layer's opacity, on the frame's own side of a mirrored view.
            let plane = d.layer(&Layer::BOTTOM_COPPER.key()).unwrap().color;
            close(at([10.0, 5.0]), over(board, plane));
            // The track crosses plane and slot.
            let track = d.layer(&Layer::TOP_COPPER.key()).unwrap().color;
            close(at([20.0, 10.0]), over(board, track));
            let crossed = if side == Side::Top {
                over(over(board, plane), track)
            } else {
                over(over(board, track), plane)
            };
            close(at([10.0, 10.0]), crossed);
        }
    }

    /// V7-1: TrueType text of a KiCad board is painted from the bundled faces.
    #[cfg(feature = "liberation-fonts")]
    #[test]
    fn styled_kicad_outline_text_is_painted() {
        use ecad_model::board::{BoardText, TextRole};
        use ecad_model::geometry::{HAlign, Point, Text, TextStyle, VAlign, mm};
        let mut b = slot_board();
        b.tracks.clear();
        b.zones.clear();
        let bare = capture(&b, &req(vec![ImageSpec::default()])).unwrap();
        b.texts.push(BoardText {
            layer: Layer::TOP_COPPER,
            text: Text {
                text: "HHH".into(),
                position: Point::from_mm(10.0, 10.0),
                rotation: 0.0,
                visible: true,
                style: TextStyle {
                    height: mm(3.0),
                    font: Some("Arial".into()),
                    h_align: HAlign::Left,
                    v_align: VAlign::Bottom,
                    ..TextStyle::default()
                },
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        });
        let drawn = capture(&b, &req(vec![ImageSpec::default()])).unwrap();
        let f = drawn.frame;
        let mut ink = Mask::new(&f);
        let (now, before) = (&drawn.images[0].rgba, &bare.images[0].rgba);
        for (bit, (a, b)) in ink
            .bits
            .iter_mut()
            .zip(now.as_chunks::<4>().0.iter().zip(before.as_chunks::<4>().0))
        {
            *bit = a != b;
        }
        let [lo, hi] = ink.bounds_mm(&f).expect("text pixels");
        // Three letters of a 4.2 mm em, 0.72 em wide and 0.73 em (the cap height) tall, on
        // the baseline KiCad puts 0.51 mm above a bottom anchor.
        assert!(
            lo[0] > 10.0 && hi[0] < 19.2 && hi[0] > 18.0,
            "{lo:?} {hi:?}"
        );
        assert!((lo[1] - 10.51).abs() < 0.2, "{lo:?}");
        assert!((hi[1] - lo[1] - 2.95).abs() < 0.3, "{lo:?} {hi:?}");
    }

    /// PV-RAST-1.8: a board with many layers has one image for each unless the host sets a limit.
    #[test]
    fn a_host_limits_the_images_and_their_pixels() {
        use crate::Limits;
        let b = slot_board();
        let many = req(vec![ImageSpec::default(); 15]);
        assert_eq!(capture(&b, &many).unwrap().images.len(), 15);
        let within = |limits, request: &CaptureRequest| {
            BoardRenderer::new(&b).with_limits(limits).capture(request)
        };
        let six = Limits {
            images: Some(6),
            ..Limits::default()
        };
        let e = within(six, &many).unwrap_err();
        assert_eq!(
            (e.code, e.field.as_deref()),
            (ErrorCode::TooManyImages, Some("images"))
        );
        assert!(within(six, &req(vec![ImageSpec::default(); 6])).is_ok());
        // 400 × 219 px each.
        let small = Limits {
            total_pixels: 200_000,
            ..Limits::default()
        };
        assert_eq!(
            within(small, &many).unwrap_err().code,
            ErrorCode::ImageTooLarge
        );
        // A frame over the default is made when the host has room for it.
        let mut large = req(vec![ImageSpec::default()]);
        (large.frame.max_width, large.frame.max_height) = (6000, 6000);
        assert_eq!(
            capture(&b, &large).unwrap_err().code,
            ErrorCode::ImageTooLarge
        );
        let room = Limits {
            pixels: 6000 * 6000,
            ..Limits::default()
        };
        assert_eq!(within(room, &large).unwrap().frame.width, 6000);
    }

    #[test]
    fn a_net_the_board_does_not_have_is_named() {
        let bad = ImageSpec {
            nets: BTreeSet::from([9]),
            ..ImageSpec::default()
        };
        let e = capture(&slot_board(), &req(vec![bad])).unwrap_err();
        assert_eq!(e.code, "unknown_net");
        assert_eq!(e.field.as_deref(), Some("images[0].nets"));
        assert_eq!(e.given.as_deref(), Some("9"));
    }
}
