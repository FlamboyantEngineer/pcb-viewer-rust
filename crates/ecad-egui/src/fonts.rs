//! Outline fonts metric-compatible with the ones ECAD files name.
//!
//! Altium schematics are set in Times New Roman by default and Altium boards may use Arial;
//! KiCad can name TrueType faces too. [`install`] adds Liberation Serif and Liberation Sans
//! (SIL Open Font License 1.1, see `ecad-draw/fonts/OFL.txt`), which have the same glyph widths as
//! Times New Roman and Arial, so text runs as long as it does in the source tool. Without
//! them the views fall back to egui's proportional font.
//!
//! The fonts (0.8 MB) are bundled only with the `liberation-fonts` feature; without it
//! [`install`] does nothing and the views use egui's proportional font.
//!
//! That font is the application's: this crate does not turn on egui's `default_fonts` (eframe
//! has a feature of that name). A context without any font panics on the first text, as with
//! every egui widget.

use ecad_draw::TextFont;
#[cfg(feature = "liberation-fonts")]
use egui::FontData;
#[cfg(feature = "liberation-fonts")]
use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontFamily};

const SANS: &str = "ecad-sans";
const SERIF: &str = "ecad-serif";
#[cfg(all(windows, feature = "liberation-fonts"))]
const COURIER: &str = "ecad-courier";

/// Adds the outline fonts to `ctx` unless it has them. Fonts added after text was laid
/// out in a pass take effect from the next pass. Returns whether fonts were added, so
/// a caller knows when another pass is needed (never without `liberation-fonts`).
pub fn install(ctx: &Context) -> bool {
    #[cfg(feature = "liberation-fonts")]
    if !is_installed(ctx) {
        add_bundled(ctx);
        return true;
    }
    let _ = ctx;
    false
}

#[cfg(feature = "liberation-fonts")]
fn add_bundled(ctx: &Context) {
    // Use the original face for fixed-column Altium tables when installed. Keep
    // it private to ECAD drawings so the application's UI fonts don't change.
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot")
        && let Ok(data) = std::fs::read(std::path::Path::new(&root).join("Fonts/cour.ttf"))
    {
        ctx.add_font(FontInsert::new(
            COURIER,
            FontData::from_owned(data),
            vec![InsertFontFamily {
                family: FontFamily::Name(COURIER.into()),
                priority: FontPriority::Highest,
            }],
        ));
    }
    for (name, data) in [
        (SANS, ecad_draw::lettering::SANS),
        (SERIF, ecad_draw::lettering::SERIF),
    ] {
        ctx.add_font(FontInsert::new(
            name,
            FontData::from_static(data),
            vec![InsertFontFamily {
                family: FontFamily::Name(name.into()),
                priority: FontPriority::Highest,
            }],
        ));
    }
}

/// Whether `ctx`'s current fonts include the outline fonts.
pub fn is_installed(ctx: &Context) -> bool {
    ctx.fonts(|f| {
        let families = &f.definitions().families;
        families.contains_key(&FontFamily::Name(SANS.into()))
            && families.contains_key(&FontFamily::Name(SERIF.into()))
    })
}

/// The egui family that draws `font`; `installed` says whether [`is_installed`] holds.
pub fn family(installed: bool, font: TextFont) -> FontFamily {
    match font {
        TextFont::Serif if installed => FontFamily::Name(SERIF.into()),
        TextFont::Sans | TextFont::Stroke if installed => FontFamily::Name(SANS.into()),
        TextFont::Mono => FontFamily::Monospace,
        _ => FontFamily::Proportional,
    }
}

pub(crate) fn table_family(ctx: &Context) -> FontFamily {
    #[cfg(all(windows, feature = "liberation-fonts"))]
    {
        let courier = FontFamily::Name(COURIER.into());
        if ctx.fonts(|f| f.definitions().families.contains_key(&courier)) {
            return courier;
        }
    }
    let _ = ctx;
    FontFamily::Monospace
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The outline fonts are only usable once a pass has run with them.
    fn after_pass(ctx: &Context) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
    }

    #[test]
    fn install_adds_both_outline_families() {
        let ctx = Context::default();
        after_pass(&ctx);
        assert!(!is_installed(&ctx));
        install(&ctx);
        after_pass(&ctx);
        assert_eq!(is_installed(&ctx), cfg!(feature = "liberation-fonts"));
        assert_eq!(
            family(true, TextFont::Serif),
            FontFamily::Name(SERIF.into())
        );
        assert_eq!(family(true, TextFont::Sans), FontFamily::Name(SANS.into()));
        assert_eq!(family(false, TextFont::Serif), FontFamily::Proportional);
    }
}
