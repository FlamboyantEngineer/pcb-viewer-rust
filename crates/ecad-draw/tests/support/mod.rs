//! A font made in memory, for text that the bundled faces cannot set.

/// Units per em, and the advance of every glyph.
const EM: u16 = 1000;

/// A static TrueType font whose only character is `ch`: a filled box 800 units wide and 700
/// high that stands on the baseline, 100 units from the start.
pub fn box_font(ch: char) -> Vec<u8> {
    let code = u16::try_from(u32::from(ch)).expect("a character of the basic plane");
    let words = |w: &[u16]| -> Vec<u8> { w.iter().flat_map(|v| v.to_be_bytes()).collect() };
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&EM.to_be_bytes());
    let mut hhea = vec![0; 36];
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
    // One contour of four corners, all on the curve, as steps of 16 bits.
    let mut glyf = words(&[1, 100, 0, 900, 700, 3, 0]);
    glyf.extend([1; 4]);
    glyf.extend(words(&[100, 0, 800, 0, 0, 700, 0, 700_u16.wrapping_neg()]));
    // Format 4: the segment of the character, then the one that ends the map.
    let to_first = 1u16.wrapping_sub(code);
    let map = [
        4,
        32,
        0,
        4,
        4,
        1,
        0,
        code,
        u16::MAX,
        0,
        code,
        u16::MAX,
        to_first,
        1,
        0,
        0,
    ];
    let mut cmap = words(&[0, 1, 3, 1, 0, 12]);
    cmap.extend(words(&map));
    let tables: [(&[u8; 4], Vec<u8>); 7] = [
        (b"cmap", cmap),
        (b"glyf", glyf.clone()),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", words(&[EM, 0, 0])),
        // The first glyph has no ink. Offsets are halved.
        (b"loca", words(&[0, 0, (glyf.len() / 2) as u16])),
        (b"maxp", words(&[1, 0, 2])),
    ];
    let mut font = words(&[1, 0, tables.len() as u16, 0, 0, 0]);
    let mut data = Vec::new();
    let start = 12 + 16 * tables.len();
    for (tag, table) in &tables {
        font.extend_from_slice(*tag);
        font.extend(0u32.to_be_bytes());
        font.extend(((start + data.len()) as u32).to_be_bytes());
        font.extend((table.len() as u32).to_be_bytes());
        data.extend_from_slice(table);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    font.extend(data);
    font
}
