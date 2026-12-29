//! Numbers of pins that stand for several pads (PV-DRAW-3.11, PV-DRAW-3.12).

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Bounds, Item, Prim, line_width};
use ecad_model::geometry::{Coord, mm};
use ecad_model::schematic::{Pin, PinStack, SchSymbol, Sheet, StackDisplay};

fn pin(length: Coord, direction: f64) -> Pin {
    Pin {
        number: "1".into(),
        name: "GND".into(),
        direction,
        length,
        show_name: true,
        show_number: true,
        name_offset: mm(0.508),
        name_size: mm(1.27),
        number_size: mm(1.27),
        ..Pin::default()
    }
}

fn stack(items: &[&str], count: usize, display: StackDisplay) -> PinStack {
    PinStack {
        items: items.iter().map(|&s| s.to_owned()).collect(),
        lowest: items[0].to_owned(),
        count,
        display,
        ..PinStack::default()
    }
}

fn draw(pins: Vec<Pin>, theme: &SheetTheme) -> Vec<Item> {
    let sheet = Sheet {
        symbols: vec![SchSymbol {
            designator: "U1".into(),
            pins,
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    };
    sheet_drawing(&sheet, theme).layers[0].items.clone()
}

fn texts(items: &[Item]) -> Vec<String> {
    let text = |i: &Item| match &i.prim {
        Prim::Text { text, .. } => Some(text.clone()),
        _ => None,
    };
    items.iter().filter_map(text).collect()
}

fn text_box(items: &[Item], wanted: &str) -> Bounds {
    let is = |i: &&Item| matches!(&i.prim, Prim::Text { text, .. } if text == wanted);
    let ink = |i: &Item| i.prim.stroke_bounds().unwrap_or_else(|| i.bounds());
    items
        .iter()
        .find(is)
        .map_or_else(|| panic!("no text {wanted}"), ink)
}

fn icon(items: &[Item]) -> Bounds {
    let mut all = Bounds::EMPTY;
    let mut bars = 0;
    for i in items.iter().filter(|i| matches!(i.prim, Prim::Fill { .. })) {
        all.union(&i.bounds());
        bars += 1;
    }
    assert!(bars == 0 || bars == 3, "{bars} bars");
    all
}

/// The two braces of a column: the strokes with five points.
fn braces(items: &[Item]) -> Vec<Bounds> {
    let brace = |i: &&Item| matches!(&i.prim, Prim::Stroke { points, .. } if points.len() == 5);
    items.iter().filter(brace).map(Item::bounds).collect()
}

#[test]
fn a_short_stack_is_one_line_in_brackets() {
    let mut p = pin(mm(7.62), 0.0);
    p.stack = Some(Box::new(stack(&["1", "2"], 2, StackDisplay::All)));
    let items = draw(vec![p], &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "[1,2]"]);
    assert!(text_box(&items, "[1,2]").center()[1] > 0.0);
    assert_eq!(braces(&items), []);

    // One range has no second line to go to, however short the pin is.
    let mut p = pin(mm(1.27), 0.0);
    p.stack = Some(Box::new(stack(&["101-109"], 9, StackDisplay::All)));
    let items = draw(vec![p], &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "[101-109]"]);
}

#[test]
fn a_long_stack_is_a_column_in_braces() {
    let mut p = pin(mm(2.54), 0.0);
    p.stack = Some(Box::new(stack(&["1", "2", "5-6"], 4, StackDisplay::All)));
    let items = draw(vec![p.clone()], &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "1", "2", "5-6"]);
    let rows = ["1", "2", "5-6"].map(|t| text_box(&items, t));
    let [first, second, last] = rows.map(|b| b.center()[1]);
    assert!(first > second && second > last);
    assert!(last > 0.0, "above the line: {rows:?}");
    let pitch = first - second;
    assert!((pitch - 1.27 * 1.3).abs() < 0.01, "{pitch}");
    let [left, right] = braces(&items)[..] else {
        panic!("two braces")
    };
    assert!(left.max[0] < rows[2].min[0] && right.min[0] > rows[2].max[0]);

    // A mirrored symbol has it below, in the same order from the top.
    if let Some(s) = &mut p.stack {
        s.flipped = true;
    }
    let items = draw(vec![p], &SheetTheme::kicad());
    let rows = ["1", "5-6"].map(|t| text_box(&items, t));
    assert!(rows[0].center()[1] < 0.0 && rows[1].center()[1] < rows[0].center()[1]);
}

#[test]
fn a_column_is_below_a_name_on_the_pin_and_left_of_a_vertical_pin() {
    let mut p = pin(mm(2.54), 0.0);
    p.name_offset = 0;
    p.stack = Some(Box::new(stack(&["10", "20", "30"], 3, StackDisplay::All)));
    let items = draw(vec![p.clone()], &SheetTheme::kicad());
    assert!(text_box(&items, "GND").center()[1] > 0.0);
    assert!(text_box(&items, "10").center()[1] < 0.0);

    p.name_offset = mm(0.508);
    p.direction = 90.0;
    let items = draw(vec![p], &SheetTheme::kicad());
    let columns = ["10", "20", "30"].map(|t| text_box(&items, t));
    let [first, second, last] = columns.map(|b| b.center()[0]);
    assert!(first < second && second < last && last < 0.0, "{columns:?}");
}

#[test]
fn the_symbol_chooses_how_much_of_a_stack_shows() {
    let shown = |display, direction| {
        let mut p = pin(mm(5.08), direction);
        p.stack = Some(Box::new(stack(&["2", "7-15"], 10, display)));
        draw(vec![p], &SheetTheme::kicad())
    };
    for direction in [0.0, 90.0, 180.0, 270.0] {
        let items = shown(StackDisplay::First, direction);
        assert_eq!(texts(&items), ["GND", "2"]);
        assert!(icon(&items).is_empty());

        let items = shown(StackDisplay::FirstAndIcon, direction);
        assert_eq!(texts(&items), ["GND", "2"]);
        assert!(!icon(&items).intersects(&text_box(&items, "2")));

        let items = shown(StackDisplay::FirstAndCount, direction);
        assert_eq!(texts(&items), ["GND", "2", "10"]);
        let (head, bars, tail) = (text_box(&items, "2"), icon(&items), text_box(&items, "10"));
        // It reads to the right, or upwards.
        let axis = usize::from(direction % 180.0 != 0.0);
        assert!(head.max[axis] < bars.min[axis] && bars.max[axis] < tail.min[axis]);

        let items = shown(StackDisplay::IconOnly, direction);
        assert_eq!(texts(&items), ["GND"]);
        assert!(!icon(&items).is_empty());
    }
}

#[test]
fn a_summary_longer_than_the_pin_stays_out_of_the_body() {
    for (direction, sign) in [(0.0, 1.0), (180.0, -1.0)] {
        let mut p = pin(mm(1.27), direction);
        p.stack = Some(Box::new(stack(
            &["100", "200"],
            2,
            StackDisplay::FirstAndCount,
        )));
        let items = draw(vec![p], &SheetTheme::kicad());
        for text in ["100", "2"] {
            let b = text_box(&items, text);
            let end = (b.min[0] * sign).max(b.max[0] * sign);
            assert!(end < 1.27 + 0.1, "{direction}: {text} {b:?}");
        }
    }
}

#[test]
fn the_icon_can_stand_beside_the_name() {
    for (offset, direction) in [(mm(0.508), 0.0), (mm(0.508), 180.0), (0, 0.0), (0, 270.0)] {
        let mut p = pin(mm(7.62), direction);
        p.name_offset = offset;
        p.stack = Some(Box::new(stack(&["1", "2"], 2, StackDisplay::First)));
        if let Some(s) = &mut p.stack {
            s.icon_on_name = true;
        }
        let items = draw(vec![p], &SheetTheme::kicad());
        let bars = icon(&items);
        assert!(!bars.is_empty());
        assert!(
            !bars.intersects(&text_box(&items, "GND")),
            "{offset} {direction}"
        );
    }
}

#[test]
fn a_mapped_altium_pin_shows_its_pads_and_its_number_in_grey() {
    let mut p = pin(mm(5.08), 0.0);
    p.pad_numbers = vec!["5".into(), "7".into()];
    let items = draw(vec![p.clone()], &SheetTheme::altium());
    assert_eq!(texts(&items), ["GND", "5, 7", "(1)"]);
    let color = |wanted: &str| {
        let is = |i: &&Item| matches!(&i.prim, Prim::Text { text, .. } if text == wanted);
        items.iter().find(is).and_then(|i| i.color)
    };
    assert_ne!(color("(1)"), color("5, 7"));

    // One other pad shows the same way. The pin's own number as its pad is no mapping.
    p.pad_numbers = vec!["9".into()];
    assert_eq!(
        texts(&draw(vec![p.clone()], &SheetTheme::altium())),
        ["GND", "9", "(1)"]
    );
    p.pad_numbers = vec!["1".into()];
    assert_eq!(
        texts(&draw(vec![p.clone()], &SheetTheme::altium())),
        ["GND", "1"]
    );
    // In the KiCad style the pads are there too, without the pin's number, and one other pad is not.
    p.pad_numbers = vec!["5".into(), "7".into()];
    assert_eq!(
        texts(&draw(vec![p.clone()], &SheetTheme::kicad())),
        ["GND", "5,7"]
    );
    p.pad_numbers = vec!["9".into()];
    assert_eq!(texts(&draw(vec![p], &SheetTheme::kicad())), ["GND", "1"]);
}

#[test]
fn the_own_number_of_a_mapped_altium_pin_is_past_its_pads_at_the_free_end() {
    for direction in [0.0, 90.0, 180.0, 270.0] {
        let mut p = pin(mm(5.08), direction);
        p.pad_numbers = ["1", "2", "5", "6", "8"].map(String::from).to_vec();
        let items = draw(vec![p], &SheetTheme::altium());
        let (pads, own) = (text_box(&items, "1, 2, 5, 6, 8"), text_box(&items, "(1)"));
        let (sin, cos) = (direction as f32).to_radians().sin_cos();
        let half = |b: &Bounds, axis: usize| (b.max[axis] - b.min[axis]) / 2.0;
        let axis = usize::from(sin.abs() > 0.5);
        let anchor = |wanted: &str| {
            items.iter().find_map(|i| match &i.prim {
                Prim::Text { text, position, .. } if text == wanted => {
                    Some((*position, line_width(&i.prim, "0")?))
                }
                _ => None,
            })
        };
        let (from, figure) = anchor("1, 2, 5, 6, 8").expect("the pads");
        let (to, _) = anchor("(1)").expect("the pin's own number");
        // Both start at the body, which is in the direction of the pin. The pads are five figures,
        // and eight commas and spaces of half a figure.
        let outward = -((to[0] - from[0]) * cos + (to[1] - from[1]) * sin);
        let gap = outward - 9.0 * figure;
        assert!((gap - 1.27 * 0.28).abs() < 0.01, "{direction}: {gap}");
        // Both are on the same side: above the pin, left of a vertical one.
        let side = |b: &Bounds| {
            if axis == 1 {
                -b.center()[0]
            } else {
                b.center()[1]
            }
        };
        assert!(side(&pads) > 0.0 && side(&own) > 0.0, "{direction}");
        assert!(half(&own, 1 - axis) < half(&pads, 1 - axis), "{direction}");
    }
}

/// PV-DRAW-3.14: the visible pin of several in one place writes the numbers of all.
#[test]
fn pins_in_one_place_show_all_their_numbers() {
    let here = |number: &str, hidden| Pin {
        number: number.into(),
        hidden,
        ..pin(mm(7.62), 0.0)
    };
    let hidden = vec![here("8", true), here("1", false), here("10", true)];
    let items = draw(hidden.clone(), &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "1,8,10"]);
    // Altium's own sheets show what the file has.
    let altium = draw(hidden, &SheetTheme::altium());
    assert_eq!(texts(&altium), ["GND", "1"]);

    // Visible ones wrote their numbers over each other. The first writes them all.
    let visible = vec![here("1", false), here("2", false), here("3", false)];
    let items = draw(visible, &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "1-3", "GND", "GND"]);

    // A long list is the lowest number with the icon and the count.
    let many = (0..20).map(|i| here(&(2 * i + 1).to_string(), i > 0));
    let items = draw(many.collect(), &SheetTheme::kicad());
    assert_eq!(texts(&items), ["GND", "1", "20"]);
    assert_ne!(icon(&items), Bounds::EMPTY);
}

#[test]
fn a_line_of_numbers_shrinks_and_then_leaves_the_pin_at_its_free_end() {
    for direction in [0.0, 90.0, 180.0, 270.0] {
        let line = |numbers: &[&str]| {
            let pins = numbers.iter().enumerate().map(|(i, &n)| Pin {
                number: n.into(),
                hidden: i > 0,
                ..pin(mm(2.54), direction)
            });
            let pins: Vec<_> = pins.collect();
            let end = pins[0].body_end();
            let items = draw(pins, &SheetTheme::kicad());
            let text = texts(&items).pop().expect("the numbers");
            (text_box(&items, &text), end)
        };
        let axis = usize::from(direction == 90.0 || direction == 270.0);
        let across = |b: &Bounds| b.max[1 - axis] - b.min[1 - axis];
        let (one, _) = line(&["1"]);
        let (few, _) = line(&["1", "9"]);
        let (many, end) = line(&["1", "10", "22", "33", "42", "49"]);
        assert!(across(&few) < across(&one), "{direction}");
        assert!(across(&many) > 0.55 * across(&one), "{direction}");
        // The body is past `end` in the direction of the pin. The rest of the line is on the wire.
        let (sin, cos) = (direction as f32).to_radians().sin_cos();
        let end = [end.x as f32 / 1e6, end.y as f32 / 1e6];
        for corner in [many.min, many.max] {
            let into = (corner[0] - end[0]) * cos + (corner[1] - end[1]) * sin;
            let along = if axis == 0 { cos } else { sin };
            assert!(into * along.abs() < 0.2, "{direction}: {into} in the body");
        }
        assert!(many.max[axis] - many.min[axis] > 2.54, "{direction}");
    }
}
