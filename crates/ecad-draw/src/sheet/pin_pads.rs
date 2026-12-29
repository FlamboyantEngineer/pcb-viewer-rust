//! Numbers of pins that stand for several pads.
//!
//! KiCad writes the list of a stacked pin on one line or, when it is longer than the pin, as a
//! column in braces, or shows the lowest number with an icon. The sizes are KiCad's, in parts of the
//! number height. Altium writes the pads of a mapped pin in place of its number.

use std::borrow::Cow;
use std::collections::HashMap;

use ecad_model::geometry::{Coord, HAlign, Point, Text, VAlign};
use ecad_model::schematic::{Pin, PinStack, SchSymbol, StackDisplay};

use super::{ALTIUM_SECONDARY, B, kicad_label_text_size, kicad_text_pen};
use crate::{Owner, Prim, Pt, Rgba, len, line_width, pt};

/// Shortest room for a list on one line, whatever the length of the pin (50 mil), nm.
const MIN_LINE_ROOM: Coord = 1_270_000;
/// Tallest stack icon, nm.
const MAX_ICON: Coord = 1_500_000;
/// Most numbers and ranges that separate pins in one place write out.
const MAX_PLACED: usize = 8;
/// Smallest text of such a line, in heights of the number. KiCad writes the count of a stack in it.
const SMALLEST: f32 = 0.6;
/// Distance between the lines of a list, in text heights.
const LINE_PITCH: f32 = 1.3;
/// Room between the pads of an Altium pin and its own number, in heights of the pads.
const ALTIUM_OWN_GAP: f32 = 0.28;
/// How far Altium lifts a pin's own number for its line to end level with the top of the pads' line,
/// in heights of the pads.
const ALTIUM_OWN_RAISE: f32 = 0.67;

/// What pins write that the file does not have as one pin with several numbers: separate pins in one place, and
/// pins that a map sends to several pads. KiCad itself writes one number there.
pub(super) struct PlacedStacks {
    /// By pin: the stack that it writes, or `None` where an earlier pin writes it.
    by_pin: HashMap<usize, Option<PinStack>>,
}

impl PlacedStacks {
    /// Those of the unit of `symbol` on the sheet instance `path`, when the sheet is drawn as `kicad` does.
    pub(super) fn of(symbol: &SchSymbol, path: &str, kicad: bool) -> Self {
        let mut by_pin = HashMap::new();
        if !kicad {
            return Self { by_pin };
        }
        let pins = symbol.pins_in(path);
        let mut at: HashMap<Point, Vec<usize>> = HashMap::new();
        for (i, p) in pins.iter().enumerate() {
            at.entry(p.position).or_default().push(i);
        }
        for (i, p) in pins.iter().enumerate() {
            let writes = |p: &Pin| !p.hidden && p.show_number;
            if !writes(p) || p.stack.is_some() {
                continue;
            }
            let here = at.get(&p.position).map_or(&[][..], Vec::as_slice);
            if p.pad_numbers.len() > 1 {
                let pads = PinStack {
                    items: p.pad_numbers.clone(),
                    lowest: p.pad_numbers.first().cloned().unwrap_or_default(),
                    count: p.pad_numbers.len(),
                    ..PinStack::default()
                };
                by_pin.insert(i, Some(pads));
            } else if here.len() > 1
                && let Some(stack) = symbol.stack_of(path, i)
            {
                let mut before = here.iter().take_while(|&&j| j < i);
                let written = before.any(|&j| pins.get(j).is_some_and(writes));
                by_pin.insert(i, (!written).then(|| stack.into_owned()));
            }
        }
        Self { by_pin }
    }

    /// The numbers that the pin at index `pin` writes in place of its own.
    pub(super) fn written_by(&self, pin: usize) -> Option<&PinStack> {
        self.by_pin.get(&pin)?.as_ref()
    }

    /// The pin `p` at index `pin`, without its number when an earlier one in its place writes them all.
    pub(super) fn shown<'p>(&self, pin: usize, p: &'p Pin) -> Cow<'p, Pin> {
        match self.by_pin.get(&pin) {
            Some(None) => Cow::Owned(Pin {
                show_number: false,
                ..p.clone()
            }),
            Some(Some(_)) | None => Cow::Borrowed(p),
        }
    }
}

/// Axes of a pin's texts: `along` the reading direction and `up` from the line, millimetres.
struct Frame {
    origin: Pt,
    vertical: bool,
}

impl Frame {
    fn at(&self, along: f32, up: f32) -> Pt {
        let [x, y] = self.origin;
        if self.vertical {
            [x - up, y + along]
        } else {
            [x + along, y + up]
        }
    }
}

/// `t` with another string, centred on or starting at `position`.
fn placed(t: &Text, text: &str, position: Pt, h_align: HAlign) -> Text {
    let mut t = t.clone();
    text.clone_into(&mut t.text);
    t.position = Point::from_mm(position[0].into(), position[1].into());
    t.style.h_align = h_align;
    t.style.v_align = VAlign::Middle;
    t
}

/// The room KiCad counts for a line of pin text, millimetres.
fn width(t: &Text, text: &str) -> f32 {
    let line = Text {
        text: text.to_owned(),
        ..t.clone()
    };
    let pen = len(t.style.height) / 8.0;
    (kicad_label_text_size(&line, pen).0 / 1e6) as f32
}

/// Width of a list of pads as drawn. Commas and spaces are half as wide as a figure in the faces of
/// Altium sheets, which the average advance of a face that is not bundled leaves out.
fn list_width(prim: &Prim, list: &str) -> Option<f32> {
    let (gaps, figures): (String, String) = list.chars().partition(|c| matches!(c, ',' | ' '));
    let gap = line_width(prim, "0")? / 2.0;
    Some(line_width(prim, &figures)? + gaps.len() as f32 * gap)
}

/// Number height, else name height, else KiCad's default.
fn icon_size(p: &Pin) -> f32 {
    let size = [p.number_size, p.name_size].into_iter().find(|s| *s > 0);
    len(size.unwrap_or(MIN_LINE_ROOM).min(MAX_ICON))
}

impl B<'_> {
    /// Three bars that stand for the pins of a stack, about the origin of `frame`.
    fn stack_icon(&mut self, frame: &Frame, size: f32, color: Rgba, owner: Owner) {
        let (long, thick) = (size * 0.4, size / 16.0);
        for bar in [-0.3, 0.0, 0.3] {
            let y = bar * size;
            let ring = vec![
                frame.at(-long, y - thick),
                frame.at(long, y - thick),
                frame.at(long, y + thick),
                frame.at(-long, y + thick),
            ];
            self.push(Prim::Fill { rings: vec![ring] }, color, Some(owner));
        }
    }

    /// The icon beside the pin name `name`, for a stack whose symbol asks for it there.
    pub(super) fn name_stack_icon(&mut self, p: &Pin, name: &Text, owner: Owner) {
        let shown = p.stack.as_ref().is_some_and(|s| s.icon_on_name);
        if !shown || p.name_size <= 0 {
            return;
        }
        let vertical = name.rotation != 0.0;
        let size = len(p.name_size.min(MAX_ICON));
        let long = width(name, &name.text);
        let (sin, cos) = p.direction.to_radians().sin_cos();
        // Whether the text reads from the connection point to the body.
        let forward = if vertical { sin > 0.0 } else { cos > 0.0 };
        let toward_body = if forward { 1.0 } else { -1.0 };
        let reach = size * 0.75;
        let frame = Frame {
            origin: pt(name.position),
            vertical,
        };
        // Past the end of a name in the body, else before the name on the pin.
        let (along, up) = match name.style.h_align {
            HAlign::Center => (-toward_body * (long / 2.0 + reach), len(p.name_size) / 2.0),
            HAlign::Left | HAlign::Right => (toward_body * (long + reach), 0.0),
        };
        let frame = Frame {
            origin: frame.at(along, up),
            vertical,
        };
        self.stack_icon(&frame, size, self.theme.pin_name, owner);
    }

    /// The numbers of the pins in the place of `p`, on one line where `number` would go. A line longer than the
    /// pin is written smaller, down to [`SMALLEST`], and what is left over runs past the free end, clear of the
    /// body and the pins beside it. More than [`MAX_PLACED`] are the lowest with the stack icon and their count.
    pub(super) fn placed_numbers(
        &mut self,
        p: &Pin,
        stack: &PinStack,
        mut number: Text,
        owner: Owner,
    ) {
        if stack.items.len() > MAX_PLACED {
            let counted = PinStack {
                display: StackDisplay::FirstAndCount,
                ..stack.clone()
            };
            self.stack_summary(p, &counted, &number, owner);
            return;
        }
        number.text = stack.items.join(",");
        let room = len(p.length);
        let long = width(&number, &number.text);
        if long > room {
            let height = f64::from(p.number_size as f32 * (room / long).max(SMALLEST));
            number.style.height = Point::from_f64(height, 0.0).x;
        }
        let excess = ((width(&number, &number.text) - room) / 2.0).max(0.0);
        let (sin, cos) = p.direction.to_radians().sin_cos();
        let frame = Frame {
            origin: pt(number.position),
            vertical: number.rotation != 0.0,
        };
        let forward = if frame.vertical { sin > 0.0 } else { cos > 0.0 };
        let [x, y] = frame.at(if forward { -excess } else { excess }, 0.0);
        number.position = Point::from_mm(x.into(), y.into());
        self.drawn_text(&number, self.theme.pin_number, Some(owner), false);
    }

    /// The numbers of a stacked pin, where `number` would go: beside the middle of the pin, `gap`
    /// from its line.
    pub(super) fn stack_number(
        &mut self,
        p: &Pin,
        stack: &PinStack,
        number: &Text,
        gap: Coord,
        owner: Owner,
    ) {
        let color = self.theme.pin_number;
        let icon = match stack.display {
            StackDisplay::All => false,
            StackDisplay::First => {
                let mut one = number.clone();
                one.text.clone_from(&stack.lowest);
                self.drawn_text(&one, color, Some(owner), false);
                return;
            }
            StackDisplay::FirstAndIcon | StackDisplay::FirstAndCount | StackDisplay::IconOnly => {
                stack.count > 1
            }
        };
        if icon {
            self.stack_summary(p, stack, number, owner);
            return;
        }
        if p.number_size <= 0 {
            return;
        }
        let line = format!("[{}]", stack.items.join(","));
        let fits = width(number, &line) <= len(p.length.max(MIN_LINE_ROOM));
        if fits || stack.items.len() < 2 {
            let mut one = number.clone();
            one.text = line;
            self.drawn_text(&one, color, Some(owner), false);
            return;
        }
        self.stack_column(stack, number, gap, owner);
    }

    /// One number below the other, in braces.
    fn stack_column(&mut self, stack: &PinStack, number: &Text, gap: Coord, owner: Owner) {
        let color = self.theme.pin_number;
        let height = len(number.style.height);
        let pitch = height * LINE_PITCH;
        let lines = stack.items.len() as f32;
        let mut above = number.style.v_align == VAlign::Bottom;
        let mut frame = Frame {
            origin: pt(number.position),
            vertical: number.rotation != 0.0,
        };
        // Only a list above the pin changes sides: with the name outside it is always below.
        if above && stack.flipped {
            frame.origin = frame.at(0.0, -2.0 * len(gap));
            above = false;
        }
        let top = if above {
            (lines - 0.5) * pitch
        } else {
            -0.5 * pitch
        };
        let mut widest = 0.0_f32;
        for (i, item) in stack.items.iter().enumerate() {
            let at = frame.at(0.0, top - i as f32 * pitch);
            let text = placed(number, item, at, HAlign::Center);
            self.drawn_text(&text, color, Some(owner), false);
            widest = widest.max(width(number, item));
        }
        let brace = height / 3.0;
        let from = top + 2.0 * brace;
        let to = top - (lines - 1.0) * pitch;
        let pen = kicad_text_pen(number, self.theme.line);
        for side in [-1.0, 1.0] {
            let x = |out: f32| side * (widest / 2.0 + brace + out);
            let points = vec![
                frame.at(x(0.0), from),
                frame.at(x(brace / 2.0), from),
                frame.at(x(brace), f32::midpoint(from, to)),
                frame.at(x(brace / 2.0), to),
                frame.at(x(0.0), to),
            ];
            self.push(
                Prim::Stroke {
                    points,
                    width: pen,
                    closed: false,
                },
                color,
                Some(owner),
            );
        }
    }

    /// The lowest number, the icon and the count on one line, as far as the display has them.
    fn stack_summary(&mut self, p: &Pin, stack: &PinStack, number: &Text, owner: Owner) {
        let color = self.theme.pin_number;
        let height = len(p.number_size.max(0));
        let icon = icon_size(p);
        let icon_long = icon * 0.8;
        let head = (stack.display != StackDisplay::IconOnly && height > 0.0)
            .then_some(stack.lowest.as_str());
        let tail = (stack.display == StackDisplay::FirstAndCount && height > 0.0).then(|| {
            let mut t = number.clone();
            t.style.height = p.number_size * 3 / 5;
            t.text = stack.count.to_string();
            t
        });
        let head_room = head.map_or(0.0, |s| width(number, s) + icon / 4.0);
        let tail_room = tail
            .as_ref()
            .map_or(0.0, |t| width(t, &t.text) + icon / 8.0);
        let long = head_room + icon_long + tail_room;
        // A line longer than the pin moves toward the free end, not into the body.
        let excess = ((long - len(p.length)) / 2.0).max(0.0);
        let (sin, cos) = p.direction.to_radians().sin_cos();
        let vertical = number.rotation != 0.0;
        let forward = if vertical { sin > 0.0 } else { cos > 0.0 };
        let start = -long / 2.0 + if forward { -excess } else { excess };
        // Stroke text counts with one and a half pens of air above and below.
        let tall = if head.is_some() {
            height * 1.375
        } else {
            height.max(icon * 0.725)
        };
        let up = if number.style.v_align == VAlign::Bottom {
            tall / 2.0
        } else {
            -tall / 2.0
        };
        let frame = Frame {
            origin: pt(number.position),
            vertical,
        };
        if let Some(head) = head {
            let text = placed(number, head, frame.at(start, up), HAlign::Left);
            self.drawn_text(&text, color, Some(owner), false);
        }
        let middle = Frame {
            origin: frame.at(start + head_room + icon_long / 2.0, up),
            vertical,
        };
        self.stack_icon(&middle, icon, color, owner);
        if let Some(tail) = tail {
            let along = start + head_room + icon_long + icon / 8.0;
            let at = frame.at(along, up - height / 5.0);
            let text = placed(&tail, &tail.text, at, HAlign::Left);
            self.drawn_text(&text, color, Some(owner), false);
        }
    }

    /// The number of an Altium pin. A pin that a map sends to other pads shows the pads there and,
    /// past them toward its free end, its own number in small grey figures in parentheses.
    pub(super) fn altium_pin_number(&mut self, p: &Pin, number: Text, owner: Owner) {
        let color = self.theme.pin_number;
        if p.pad_numbers() == std::slice::from_ref(&p.number) {
            self.drawn_text(&number, color, Some(owner), false);
            return;
        }
        let mut pads = number;
        pads.text = p.pad_numbers.join(", ");
        self.drawn_text(&pads, color, Some(owner), false);
        let prim = self.sheet_text(&pads, false, true);
        let Some(long) = prim.and_then(|prim| list_width(&prim, &pads.text)) else {
            return;
        };
        if p.number.is_empty() {
            return;
        }
        let height = len(p.number_size);
        let past = long + height * ALTIUM_OWN_GAP;
        // The pads are aligned at the body, so the free end is the other way.
        let along = if pads.style.h_align == HAlign::Right {
            -past
        } else {
            past
        };
        let frame = Frame {
            origin: pt(pads.position),
            vertical: pads.rotation != 0.0,
        };
        let [x, y] = frame.at(along, height * ALTIUM_OWN_RAISE);
        let mut own = pads;
        own.text = format!("({})", p.number);
        own.position = Point::from_mm(x.into(), y.into());
        own.style.height = p.number_size * 3 / 5;
        self.drawn_text(&own, ALTIUM_SECONDARY, Some(owner), false);
    }
}
