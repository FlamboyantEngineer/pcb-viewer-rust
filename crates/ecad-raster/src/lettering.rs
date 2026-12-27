//! Outline text as shapes to paint: filled ink with the feature `liberation-fonts`, else the
//! strokes of the plotter font.

use ecad_draw::{Item, Prim, TextFont};

#[cfg(feature = "liberation-fonts")]
pub(crate) use ecad_draw::lettering::Typeface;

/// Stands for a font of the caller where none can be read.
#[cfg(not(feature = "liberation-fonts"))]
pub(crate) enum Typeface {}

/// The font in `bytes`, when it can be read.
#[cfg(feature = "liberation-fonts")]
pub(crate) fn typeface(bytes: &[u8]) -> Option<Typeface<'_>> {
    Typeface::parse(bytes)
}

/// No font: reading one needs the feature `liberation-fonts`.
#[cfg(not(feature = "liberation-fonts"))]
pub(crate) fn typeface(_: &[u8]) -> Option<Typeface> {
    None
}

pub(crate) fn is_outline_text(it: &Item) -> bool {
    matches!(it.prim, Prim::Text { font, .. } if font != TextFont::Stroke)
}

/// The filled shapes of an outline-font text, each with the item's owner, colour and
/// polarity; any other item unchanged. Monospace text is set in `mono` when given.
#[cfg(feature = "liberation-fonts")]
pub(crate) fn inked_text(it: Item, mono: Option<&Typeface<'_>>) -> Vec<Item> {
    if !is_outline_text(&it) {
        return vec![it];
    }
    ecad_draw::lettering::text_ink_in(&it.prim, mono)
        .unwrap_or_default()
        .into_iter()
        .map(|rings| Item {
            prim: Prim::Fill { rings },
            lettering: true,
            ..it.clone()
        })
        .collect()
}

/// The item with outline text set in the plotter font.
#[cfg(not(feature = "liberation-fonts"))]
pub(crate) fn inked_text(mut it: Item, _: Option<&Typeface>) -> Vec<Item> {
    if let Prim::Text { font, .. } = &mut it.prim {
        *font = TextFont::Stroke;
    }
    vec![it]
}
