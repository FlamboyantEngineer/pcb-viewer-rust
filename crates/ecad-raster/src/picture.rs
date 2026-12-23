//! Whole drawings as pictures: a schematic sheet or a board view at a chosen size, painted
//! from the display list as `ecad_svg::render_drawing` writes it.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::lettering::Typeface;
use ecad_draw::sheet::{SheetTheme, sheet_drawing, sheet_drawing_in};
use ecad_draw::tess::resolve_fill;
use ecad_draw::{DrawLayer, Drawing, Item, Prim};
use ecad_model::schematic::Sheet;
use ecad_model::{Board, Layer, Side};

use crate::raster::inked_text;
use crate::{Error, Frame, Image, Result, direct};

/// Size and fonts of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureSpec<'a> {
    /// Length of the longer side, pixels. The other side follows from the drawing's frame.
    pub max_px: u32,
    /// A static TrueType font for monospace text, which has no bundled face. `None`, or bytes
    /// that are not such a font, sets it in the bundled sans face.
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
/// in the bundled faces. Embedded pictures are not drawn.
///
/// # Errors
///
/// Fails when the picture would have no pixels.
pub fn render_drawing(
    drawing: &Drawing,
    visible: &dyn Fn(&DrawLayer) -> bool,
    spec: &PictureSpec<'_>,
) -> Result<Image> {
    let mut frame = Frame::fit(drawing.picture_frame(), spec.max_px, spec.max_px)?;
    frame.mirrored = drawing.mirrored;
    let mono = spec.mono_font.and_then(Typeface::parse);
    let layers = drawing
        .layers
        .iter()
        .filter(|l| visible(l))
        .map(|l| DrawLayer {
            items: l
                .items
                .iter()
                .flat_map(|it| inked_text(it.clone(), mono.as_ref()))
                .map(simple_fill)
                .collect(),
            key: l.key.clone(),
            name: l.name.clone(),
            kind: l.kind,
            color: l.color,
            visible: l.visible,
            grid_pitch: l.grid_pitch,
        })
        .collect();
    let shown = Drawing {
        targets: ecad_draw::SelectionTargets::default(),
        layers,
        frame: drawing.frame,
        background: drawing.background,
        substrate: drawing.substrate.clone(),
        substrate_regions: drawing.substrate_regions.clone(),
        mirrored: drawing.mirrored,
        images: Vec::new(),
    };
    direct::render(&shown, &frame).ok_or_else(|| Error::new("render_failed", "empty image"))
}

/// A fill whose rings cross or overlap as the shapes it covers, which the painter's even-odd
/// rule then fills as every other view does.
fn simple_fill(mut it: Item) -> Item {
    if let Prim::Fill { rings } = &it.prim
        && let Some(shapes) = resolve_fill(rings)
    {
        it.prim = Prim::Fill {
            rings: shapes.concat(),
        };
    }
    it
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
    let d = board_drawing(
        board,
        &BoardOptions {
            side,
            ..BoardOptions::default()
        },
    );
    let wanted: Option<Vec<String>> = layers.map(|ls| ls.iter().map(|l| l.key()).collect());
    render_drawing(
        &d,
        &|l| {
            l.key == "holes"
                || match &wanted {
                    Some(keys) => keys.contains(&l.key),
                    None => l.visible,
                }
        },
        spec,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::geometry::{Point, Text, TextStyle, mm};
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

    fn outline_text(font: &str, text: &str) -> Text {
        Text {
            text: text.into(),
            position: Point::from_mm(20.0, 30.0),
            rotation: 0.0,
            visible: true,
            style: TextStyle {
                height: mm(5.0),
                font: Some(font.into()),
                ..TextStyle::default()
            },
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
    #[test]
    fn outline_text_is_ink_and_monospace_text_takes_the_given_face() {
        let theme = SheetTheme::kicad();
        let spec = PictureSpec {
            max_px: 800,
            ..PictureSpec::default()
        };
        let bare = ink(&render_sheet(&sheet(), None, &theme, &spec).unwrap());
        let with = |t: Text, spec: &PictureSpec<'_>| {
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
}
