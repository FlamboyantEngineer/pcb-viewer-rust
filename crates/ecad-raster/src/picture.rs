//! Whole drawings as pictures: a schematic sheet or a board view at a chosen size, painted
//! from the display list as `ecad_svg::render_drawing` writes it.

use std::borrow::Cow;

use ecad_draw::board::{BoardOptions, board_drawing_with};
use ecad_draw::lettering::{Fonts, Typeface};
use ecad_draw::sheet::{SheetTheme, sheet_drawing, sheet_drawing_in};
use ecad_draw::tess::resolve_fill;
use ecad_draw::{DrawLayer, Drawing, Item, Prim};
use ecad_model::schematic::Sheet;
use ecad_model::{Board, Layer, Side};

use crate::frame::invalid_frame;
use crate::lettering::{inked_text, is_outline_text, typeface};
use crate::{Frame, Image, Limits, Result, direct};

/// Size and fonts of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureSpec<'a> {
    /// Length of the longer side, pixels. The other side follows from the drawing's frame.
    pub max_px: u32,
    /// A static TrueType font for monospace text, which has no bundled face. `None`, or bytes
    /// that are not such a font, sets it in the font of the process
    /// (`ecad_draw::lettering::set_mono`), or without one in the bundled sans face. Without the
    /// feature `liberation-fonts` all text is drawn in strokes.
    pub mono_font: Option<&'a [u8]>,
}

impl Default for PictureSpec<'_> {
    fn default() -> Self {
        Self {
            max_px: 1568,
            mono_font: None,
        }
    }
}

/// The layers of `drawing` for which `visible` holds, back to front, over its background and
/// substrate and framed by [`Drawing::frame`]: the picture `ecad_svg::render_drawing`
/// describes, without writing and reading an SVG document. Outline-font text is filled ink
/// in the bundled faces. An embedded picture is drawn with the feature `images`; without it, or
/// when it cannot be read, a crossed frame with its type stands in its place.
///
/// # Errors
///
/// Fails when the picture would have no pixels.
pub fn render_drawing(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    spec: &PictureSpec<'_>,
) -> Result<Image> {
    render_fitted(drawing, visible, spec, &Limits::default())
}

/// [`render_drawing`] within `limits`.
pub(crate) fn render_fitted(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    spec: &PictureSpec<'_>,
    limits: &Limits,
) -> Result<Image> {
    let area = drawing.picture_frame();
    let mut frame = Frame::fit_within(area, spec.max_px, spec.max_px, limits)?;
    frame.mirrored = drawing.mirrored;
    render_on(drawing, visible, &frame, spec.mono_font)
}

/// [`render_drawing`] on a frame of the caller's: a window of the drawing at a scale, such as
/// [`Frame::with_scale`] gives. [`Frame::to_px`] then says where a point of the drawing is in the
/// picture. The frame decides whether left and right are swapped, not [`Drawing::mirrored`]. For
/// monospace text see [`PictureSpec::mono_font`].
///
/// # Errors
///
/// Fails on a frame that does not fit the default [`Limits`] ([`Frame::fits`]).
pub fn render_drawing_on(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    frame: &Frame,
    mono_font: Option<&[u8]>,
) -> Result<Image> {
    if !frame.fits(&Limits::default()) {
        return Err(invalid_frame());
    }
    render_on(drawing, visible, frame, mono_font)
}

fn render_on(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    frame: &Frame,
    mono_font: Option<&[u8]>,
) -> Result<Image> {
    let mono = mono_font.and_then(typeface);
    let shown = drawing.layers.iter().filter(|l| visible(l));
    let layers: Vec<_> = shown
        .map(|l| paintable(l, |it| inked_text(it, mono.as_ref())))
        .collect();
    direct::render(drawing, &layers, frame)
}

/// `l` with its outline text as `inked` makes it and with simple fills; borrowed when it is that
/// already.
fn paintable(l: &DrawLayer, inked: impl Fn(Item) -> Vec<Item>) -> Cow<'_, DrawLayer> {
    let mut items: Option<Vec<Item>> = None;
    for (i, it) in l.items.iter().enumerate() {
        let changed = if is_outline_text(it) {
            inked(it.clone())
                .into_iter()
                .map(|it| simple_fill(&it).unwrap_or(it))
                .collect()
        } else if let Some(simple) = simple_fill(it) {
            vec![simple]
        } else {
            if let Some(items) = &mut items {
                items.push(it.clone());
            }
            continue;
        };
        items
            .get_or_insert_with(|| l.items[..i].to_vec())
            .extend(changed);
    }
    items.map_or(Cow::Borrowed(l), |items| {
        Cow::Owned(DrawLayer {
            items,
            ..l.emptied()
        })
    })
}

/// A fill whose rings cross or overlap as the shapes it covers, which the painter's even-odd
/// rule then fills as every other view does. `None` for any other item.
fn simple_fill(it: &Item) -> Option<Item> {
    let Prim::Fill { rings } = &it.prim else {
        return None;
    };
    let rings = resolve_fill(rings)?.concat();
    Some(Item {
        prim: Prim::Fill { rings },
        ..it.clone()
    })
}

/// One schematic sheet. With `path`, each symbol shows the unit and designator of that sheet
/// instance ([`sheet_drawing_in`]).
///
/// # Errors
///
/// Fails when the picture would have no pixels.
pub fn render_sheet(
    sheet: &Sheet,
    path: Option<&str>,
    theme: &SheetTheme,
    spec: &PictureSpec<'_>,
) -> Result<Image> {
    let d = match path {
        Some(path) => sheet_drawing_in(sheet, path, theme),
        None => sheet_drawing(sheet, theme),
    };
    render_drawing(&d, &|l| l.visible, spec)
}

/// The board seen from `side` (the bottom mirrored) with a margin of 2 mm and its drill
/// holes. `layers` chooses the layers; `None` draws what the viewer shows when a board opens:
/// copper, silkscreen and the board edge.
///
/// For images that share a pixel grid, highlight nets or keep the bottom unmirrored, use
/// [`capture`](crate::capture).
///
/// # Errors
///
/// Fails when the picture would have no pixels.
pub fn render_board(
    board: &Board,
    side: Side,
    layers: Option<&[Layer]>,
    spec: &PictureSpec<'_>,
) -> Result<Image> {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    render_board_with(board, &options, layers, spec)
}

/// `board` drawn with the text that is drawn as areas in the font of `spec`.
pub(crate) fn board_shapes(
    board: &Board,
    options: &BoardOptions,
    spec: &PictureSpec<'_>,
) -> Drawing {
    let mono = (spec.mono_font)
        .filter(|_| cfg!(feature = "liberation-fonts"))
        .and_then(Typeface::parse);
    let fonts = Fonts {
        mono: mono.as_ref(),
        ..Fonts::default()
    };
    board_drawing_with(board, options, &fonts)
}

/// [`render_board`] with its colours, margin and labels on pads
/// ([`BoardOptions::pad_labels`]) as `options` say.
///
/// # Errors
///
/// Fails when the picture would have no pixels.
pub fn render_board_with(
    board: &Board,
    options: &BoardOptions,
    layers: Option<&[Layer]>,
    spec: &PictureSpec<'_>,
) -> Result<Image> {
    let d = board_shapes(board, options, spec);
    render_drawing(&d, &|l| l.is_chosen(layers, true), spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;
    use ecad_model::geometry::{Point, mm};
    use ecad_model::schematic::Wire;

    fn sheet() -> Sheet {
        Sheet {
            wires: vec![Wire {
                points: vec![Point::from_mm(10.0, 10.0), Point::from_mm(60.0, 10.0)],
                ..Wire::default()
            }],
            ..Sheet::default()
        }
    }

    #[cfg(feature = "liberation-fonts")]
    fn outline_text(font: &str, text: &str) -> ecad_model::geometry::Text {
        use ecad_model::geometry::{Text, TextStyle};
        Text {
            style: TextStyle {
                height: mm(5.0),
                font: Some(font.into()),
                ..TextStyle::default()
            },
            ..Text::new(text, Point::from_mm(20.0, 30.0))
        }
    }

    /// Pixels that differ from the paper.
    fn ink(image: &Image) -> usize {
        let paper = image.pixel(0, 0);
        let (pixels, _) = image.rgba.as_chunks::<4>();
        pixels.iter().filter(|p| **p != paper).count()
    }

    /// PV-RAST-6.1 and 6.2: the longer side has the asked length, and a wire is drawn in the
    /// theme's colour at its place.
    #[test]
    fn a_sheet_fills_the_asked_size_and_shows_its_wire() {
        let theme = SheetTheme::kicad();
        let d = sheet_drawing(&sheet(), &theme);
        let image = render_sheet(&sheet(), None, &theme, &PictureSpec::default()).unwrap();
        assert_eq!(image.width.max(image.height), 1568);
        let [w, h] = d.frame.size();
        assert!((image.width as f32 / image.height as f32 - w / h).abs() < 0.01);
        let mut frame = Frame::fit(d.picture_frame(), 1568, 1568).unwrap();
        frame.mirrored = d.mirrored;
        let wire = d
            .layers
            .iter()
            .flat_map(|l| &l.items)
            .find_map(|it| match &it.prim {
                Prim::Stroke { points, .. } if points.len() == 2 => {
                    Some((points.clone(), it.color))
                }
                _ => None,
            })
            .unwrap();
        let middle = [
            f32::midpoint(wire.0[0][0], wire.0[1][0]),
            f32::midpoint(wire.0[0][1], wire.0[1][1]),
        ];
        let (x, y) = frame.pixel_of(middle).unwrap();
        assert_ne!(image.pixel(x, y), image.pixel(0, 0), "the wire has ink");
        let small = render_sheet(
            &sheet(),
            None,
            &theme,
            &PictureSpec {
                max_px: 200,
                ..PictureSpec::default()
            },
        )
        .unwrap();
        assert_eq!(small.width.max(small.height), 200);
    }

    /// PV-RAST-6.3: outline text is ink in the bundled faces, and monospace text takes the
    /// face it is given.
    #[cfg(feature = "liberation-fonts")]
    #[test]
    fn outline_text_is_ink_and_monospace_text_takes_the_given_face() {
        let theme = SheetTheme::kicad();
        let spec = PictureSpec {
            max_px: 800,
            ..PictureSpec::default()
        };
        let bare = ink(&render_sheet(&sheet(), None, &theme, &spec).unwrap());
        let with = |t: ecad_model::geometry::Text, spec: &PictureSpec<'_>| {
            let mut s = sheet();
            s.texts.push(t);
            ink(&render_sheet(&s, None, &theme, spec).unwrap())
        };
        let sans = with(outline_text("Arial", "WWWW"), &spec);
        assert!(sans > bare + 100, "{sans} {bare}");
        // The serif face stands in as the monospace font: its ink differs from the sans one,
        // which monospace text falls back to.
        let fallback = with(outline_text("Courier New", "WWWW"), &spec);
        assert_eq!(fallback, sans);
        let given = with(
            outline_text("Courier New", "WWWW"),
            &PictureSpec {
                mono_font: Some(ecad_draw::lettering::SERIF),
                ..spec
            },
        );
        assert_ne!(given, sans);
        assert!(given > bare + 100);
        let not_a_font = with(
            outline_text("Courier New", "WWWW"),
            &PictureSpec {
                mono_font: Some(b"no font"),
                ..spec
            },
        );
        assert_eq!(not_a_font, sans);
    }

    /// PV-RAST-6.4: a board view draws the chosen layers, mirrored from below.
    #[test]
    fn a_board_view_draws_chosen_layers_and_mirrors_the_bottom() {
        let board = crate::raster::tests::slot_board();
        let spec = PictureSpec {
            max_px: 400,
            ..PictureSpec::default()
        };
        let all = render_board(&board, Side::Top, None, &spec).unwrap();
        assert_eq!(all.width, 400);
        let edge_only =
            render_board(&board, Side::Top, Some(&[Layer::BoardOutline]), &spec).unwrap();
        assert_ne!(all, edge_only);
        let below = render_board(&board, Side::Bottom, None, &spec).unwrap();
        assert_eq!((below.width, below.height), (all.width, all.height));
        assert_ne!(below, all);
        let empty = render_board(&Board::default(), Side::Top, None, &spec);
        assert!(empty.is_ok(), "a board without anything still has a frame");
    }

    /// PV-RAST-6.5: pad numbers are written when asked, on the pads of the side in view only.
    #[test]
    fn pad_numbers_are_written_on_the_side_in_view() {
        use ecad_draw::board::PadLabels;
        use ecad_model::board::{Pad, PadShape};
        use ecad_model::geometry::Size;
        use ecad_model::layer::LayerSpan;
        let mut board = crate::raster::tests::slot_board();
        board.pads.push(Pad {
            number: "7".into(),
            shape: PadShape::Rect,
            size: Size::new(mm(4.0), mm(4.0)),
            position: Point::from_mm(10.0, 10.0),
            copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
            ..Pad::default()
        });
        let spec = PictureSpec::default();
        let picture = |side, pad_labels| {
            let options = BoardOptions {
                side,
                pad_labels,
                ..BoardOptions::default()
            };
            render_board_with(&board, &options, None, &spec).unwrap()
        };
        let white = |i: &Image| {
            let (pixels, _) = i.rgba.as_chunks::<4>();
            pixels.iter().filter(|p| **p == [255; 4]).count()
        };
        assert!(white(&picture(Side::Top, PadLabels::Numbers)) > 20);
        for (side, labels) in [
            (Side::Top, PadLabels::None),
            (Side::Bottom, PadLabels::Numbers),
        ] {
            assert_eq!(
                picture(side, labels),
                render_board(&board, side, None, &spec).unwrap()
            );
        }
    }

    /// A sheet with a picture of 80 x 50 mm in its middle, red with a see-through right half.
    fn sheet_with_picture(rotation: f32, opacity: f32) -> Drawing {
        let mut d = sheet_drawing(&Sheet::default(), &SheetTheme::kicad());
        let mut data = Vec::new();
        {
            let mut e = png::Encoder::new(&mut data, 2, 2);
            e.set_color(png::ColorType::Rgba);
            let (red, clear) = ([255, 0, 0, 255], [0, 255, 0, 0]);
            e.write_header()
                .unwrap()
                .write_image_data(&[red, clear, red, clear].concat())
                .unwrap();
        }
        d.images = vec![ecad_draw::Image {
            mime: "image/png".into(),
            data,
        }];
        d.layers[0].items = vec![Item::new(Prim::Image {
            min: [60.0, 75.0],
            max: [140.0, 125.0],
            image: 0,
            rotation,
            opacity,
        })];
        d
    }

    /// The colour at a point of the sheet.
    fn at(d: &Drawing, p: [f32; 2]) -> [u8; 4] {
        let image = render_drawing(d, &|_| true, &PictureSpec::default()).unwrap();
        let frame = Frame::fit(d.picture_frame(), 1568, 1568).unwrap();
        let (x, y) = frame.pixel_of(p).unwrap();
        image.pixel(x, y)
    }

    /// PV-RAST-6.6: an embedded picture is drawn at its place, turned and see-through.
    #[cfg(feature = "images")]
    #[test]
    fn an_embedded_picture_is_drawn() {
        let red = |p: [u8; 4]| p[0] > 250 && p[1] < 5 && p[2] < 5;
        let d = sheet_with_picture(0.0, 1.0);
        let paper = at(&d, [70.0, 130.0]);
        assert!(red(at(&d, [70.0, 100.0])), "{:?}", at(&d, [70.0, 100.0]));
        assert_eq!(at(&d, [135.0, 100.0]), paper);
        // Half a turn puts the red half on the right.
        let d = sheet_with_picture(180.0, 1.0);
        assert!(red(at(&d, [130.0, 100.0])));
        assert_eq!(at(&d, [65.0, 100.0]), paper);
        let faint = at(&sheet_with_picture(0.0, 0.5), [70.0, 100.0]);
        assert!(
            faint[0] > 200 && (100..200).contains(&faint[1]),
            "{faint:?}"
        );
        assert_eq!(at(&sheet_with_picture(0.0, 0.0), [70.0, 100.0]), paper);
    }

    /// PV-RAST-6.6: where a picture cannot be read, a crossed frame says that one is there.
    #[test]
    fn a_picture_that_is_not_read_leaves_a_crossed_frame() {
        let mut d = sheet_with_picture(0.0, 1.0);
        d.images[0].data.truncate(20);
        let paper = at(&d, [70.0, 130.0]);
        for on_line in [[60.0, 100.0], [140.0, 110.0], [100.0, 75.0], [100.0, 100.0]] {
            assert_ne!(at(&d, on_line), paper, "{on_line:?}");
        }
        assert_eq!(at(&d, [100.0, 85.0]), paper);
        // The type stands in the upper left corner.
        let with_type = render_drawing(&d, &|_| true, &PictureSpec::default()).unwrap();
        d.images[0].mime.clear();
        let without = render_drawing(&d, &|_| true, &PictureSpec::default()).unwrap();
        assert!(ink(&with_type) > ink(&without) + 50);
    }

    /// PV-RAST-6.7: a window of a sheet at a scale is that part of the whole sheet, and its frame
    /// says where things are.
    #[test]
    fn a_window_of_a_sheet_is_a_crop_of_the_whole() {
        let mut sheet = sheet();
        sheet.wires.push(Wire {
            points: vec![Point::from_mm(15.0, 2.0), Point::from_mm(15.0, 40.0)],
            ..Wire::default()
        });
        let d = sheet_drawing(&sheet, &SheetTheme::kicad());
        let draw = |area| {
            let frame = Frame::with_scale(area, 20.0).unwrap();
            let image = render_drawing_on(&d, &|l| l.visible, &frame, None).unwrap();
            (frame, image)
        };
        let corner = |[x, y]: [f64; 2]| ecad_draw::pt(Point::from_mm(x, y));
        let area = |[x, y]: [f64; 2], size: f64| {
            ecad_draw::Bounds::of([corner([x, y]), corner([x + size, y + size])])
        };
        let (window, part) = draw(area([10.0, 5.0], 10.0));
        assert_eq!((part.width, part.height), (200, 200));
        let (whole_frame, whole) = draw(area([0.0, 0.0], 50.0));
        let [x0, y0] = whole_frame.to_px(window.to_mm([0.0, 0.0]));
        let (x0, y0) = (x0.round() as u32, y0.round() as u32);
        let mut lines = 0;
        for y in 0..200 {
            for x in 0..200 {
                let (a, b) = (part.pixel(x, y), whole.pixel(x0 + x, y0 + y));
                assert!(
                    (0..4).all(|i| a[i].abs_diff(b[i]) < 8),
                    "{x},{y}: {a:?} {b:?}"
                );
                lines += usize::from(a != part.pixel(0, 0));
            }
        }
        assert!(lines > 400, "{lines}");
        let nowhere = Frame { width: 0, ..window };
        let e = render_drawing_on(&d, &|_| true, &nowhere, None).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidFrame);
    }
}
