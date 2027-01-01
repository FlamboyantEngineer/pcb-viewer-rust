# 3D measurement

Distances, clearances, angles, radii and areas in a 3D scene, by a call or with the pointer in the
[3D view](VIEW-3D.md). Measuring changes nothing in the scene, and keeping dimensions is up to the host.

Sources: `crates/pcb-scene3d/src/nearest.rs`, `measure.rs` and `measure/` in `crates/ecad-scene/src/`, and
`crates/ecad-egui/src/scene3d/measure.rs`. Tests: in the first file, `crates/ecad-scene/tests/scene.rs`,
`crates/ecad-egui/tests/measure.rs` and
`measure-viewer --check`.

## PV-MEAS-1 The least distance

- **1.1** `Soup::new(triangles)` keeps triangles in their own frame, in `f64` millimetres, with a tree of
  boxes. Triangles are numbered in the order given. One with a coordinate that is not finite is
  left out; one without an area counts as its edges.
- **1.2** `nearest(a, at_a, b, at_b)` is the least distance between two soups, each moved by a matrix,
  with the point on each and the numbers of the triangles. It is exact for the triangles to within
  `SLACK`, 1 nm / 1000. How far the triangles are from a curved surface is not known here.
- **1.3** Triangles that touch or cross are 0 apart. Surfaces are compared, not volumes: a body within
  another one has the distance to the skin around it.
- **1.4** `nearest_within` gives nothing past a limit and can be stopped; `pairs_within` gives every pair of
  triangles within a distance; `Soup::nearest_to` the place nearest to a point; `Soup::search` the triangles
  in boxes that the caller accepts.
- **1.5** A `Search` does what `nearest` does in pieces of about as many steps as it is given, and ends with
  the same pair.

## PV-MEAS-2 Queries and values

- **2.1** A `Query` has a `Quantity` and its subjects: points fixed to an instance, places of a feature,
  faces and edges, axes, or bodies. `Measurer::measure` answers it without a window. The answer has the
  value in millimetres, degrees or square millimetres, how it was found and how far it may be off.
  Its `Detail` has the points it was measured at and what holds for one kind of quantity only.
- **2.2** Each subject carries the revision of its instance. After the geometry was replaced the answer is
  `Stale`, never the value of something else. An instance, component or feature that is not there and
  numbers that are not usable have errors of their own. So has the same subject twice, which a body and
  its part, or an edge and its own end, are too.
- **2.3** Moving an instance keeps the names of its subjects. Values within it stay as they are, and
  those to other instances follow. After `supply_features` dimensions have the values of the new shapes.
- **2.4** Values stay in millimetres and degrees. `Measurement::text` writes them in mm, inch or mil, with
  no more digits than the tolerance of what is written leaves meaning to and with `≈` unless `is_exact`.
  `tolerance_text` rounds up, and `components_text` writes X, Y and Z with the digits of the distance.
- **2.5** `Method` keeps apart what comes from shapes and points that the host gave (`Analytic`), from
  the triangles themselves, and from a shape fitted to them. Only the first counts as exact.
- **2.6** What a `Measurer` worked out is kept for the next question, also of a face that the host supplied.
  The number is limited, and what was not asked for the longest goes first. In the 3D view what picks
  and dimensions need stays.

## PV-MEAS-3 Lengths

- **3.1** `Clearance` is the least distance of PV-MEAS-1 between the triangles or lines of two subjects.
  `Distance` is between two points, with its parts along X, Y and Z. `Along` is between two subjects in a
  direction of the scene or of a feature, and needs subjects that are level in that direction.
- **3.2** Bodies that touch or cross have the clearance 0, and `is_touching` says so. It does not tell the two
  apart. A gap that single precision can tell is no touch, also when curves near it may reach farther. A body inside another has the distance to its skin.
- **3.3** The tolerance is made of the rounding of single precision and of how far curved surfaces may
  reach past their triangles. The latter is measured for a fitted shape, and an estimate from the angle
  between neighbouring triangles for a free one. The radius, middle and axis that a short arc was fitted
  to may be off by more than its corners, the more the shorter it is, and their tolerance says so.
- **3.4** An axis that is a subject itself counts as endless. Between the axes of two holes `Clearance` is their distance.
  The tolerance has how far their tilt may take them in between. Axes that the host gave are taken for
  parallel only when they are.
- **3.5** Faces and edges of an instance that is scaled or mirrored give `NotRigid`. Its bodies can be measured.
  A point picked on it has the tolerance of the mesh it is on.
- **3.6** With a round edge or wall among its subjects a clearance has `round` too, the same distance from
  the middle of what is round, with its `RoundKind` and its name:

  | Pair | Measured | Written |
  | --- | --- | --- |
  | Two round edges | From middle to middle, also when they are at different heights | Centre to centre |
  | Two holes or shafts with parallel axes | Square to both axes, at whatever heights the walls are | Between axes |
  | Two whose axes are not parallel | Where the axes are nearest to each other, if that is at both walls | Between axes |
  | A hole or shaft and a round edge | From the middle of the edge square to the axis, if the axes are parallel or that is at the wall | Axis to centre |
  | A hole or shaft and a flat face or straight edge along its axis | From the axis to the face or edge as far as that goes, at any height | To axis |
  | A hole or shaft and a flat face that is not along its axis | Nothing: the axis meets the plane of the face | |
  | A hole or shaft and any other edge, point, face or body | The least distance from the axis, if that is at the wall | To axis |
  | A round edge and what is not round | The least distance from its middle | To centre |

  The axis is at the wall as far as the wall goes and its radius more at both ends, since a hole with a
  chamfer ends below the edges around it. Past that there is no value: an endless axis is 0 from a lid
  over the hole and from an axis that it crosses in empty air, and neither is a dimension of the parts.
  An axis that goes through a face or a body has no distance from it. A subject that is an axis itself
  (3.4) stays endless here too.

## PV-MEAS-4 Radii

- **4.1** `Radius` takes a round edge or wall, and `diameter` is twice the value.
- **4.2** The corners of the triangles are taken to lie on the circle that was meant, so a hole is as wide
  as it was drilled and not as wide as its flat sides.
- **4.3** Triangles that fit both a round and a flat-sided shape give `Ambiguous` until the host supplies
  the shape. A supplied shape without triangles or lines has a radius, but no clearance or area:
  `NoGeometry`.
- **4.4** In Measure mode one pick of something round is enough, whatever the quantity is: a round edge or wall, its
  middle, its axis or a point on it. `MeasureState::radius` has the radius of the last pick, and the picture has the
  diameter and the radius in the color of the picks until the pick is dropped or the dimension is complete. The next pick goes
  on as it does without it, and a radius to keep is a dimension of the quantity `Radius`. Something that is not round, or
  `Ambiguous`, has none, and that is no problem to tell. Where a point was picked, a window of its own says with
  `MeasureSession::click_on` which face or edge it is on. The radius follows the picked
  part when it moves and goes away if the pick stops applying. Hiding a part hides its
  picks and dimensions, including the radius, while keeping their values.
- **4.5** `Measurement::text` writes the diameter and `radius_text` the radius, each with the digits that its own tolerance
  leaves. The picture has both.

## PV-MEAS-5 Angles

- **5.1** `Angle` is between 0 and 90 degrees. A line and a plane have the angle between the line and the
  plane, not that to its normal.
- **5.2** Subjects that are parallel, as far as their tolerance tells, have two witness points and no corner.

## PV-MEAS-6 Areas

- **6.1** `Area` adds the areas of one or more faces, without what holes take away.
- **6.2** The tolerance has the slivers between the chords of a curved outline or wall and its curve.

## PV-MEAS-7 Measure mode

- **7.1** `Scene3dView::set_measuring` turns it on. One tool is on at a time: this ends a drag of a handle and
  align mode, and align mode ends this. The end is told as `Ended`, once, whoever ended it, after the `Cancelled` of
  picks that were there. While it is off, clicks, probes and the camera do what they did.
  `Scene3dView::measure` has the quantity and what the pointer finds, and `Scene3dView::unit`
  the unit.
- **7.2** What is under the pointer is marked and the value shown before the last click. A dimension then
  stays on the picture. It is the answer to the same query by a call, in both projections.
  The triangles of a body or a face are put in order when a value needs them, not when the pointer passes
  over it.
- **7.3** Escape drops the picks and keeps the dimensions. With nothing picked the key is left to the host,
  and in a text field to that field.
- **7.4** For an area each click adds a face or takes it out again (`Dropped`). Enter, or `finish_measuring`, ends it.
- **7.5** A pick that cannot be measured is refused with its reason, and the picks before it stay.
- **7.6** Only what is shown can be picked. An end or the middle of an edge is taken only where it can be seen
  itself: not where the cut took it away or something opaque is before it. The edge is picked then. `measure_now` and dimensions do not depend on layers, the cut
  or the camera. The look of an instance changes no value either; while it hides a subject the dimension is not drawn. A part that the host took out of the scene has no value until it is back.
- **7.7** Dragging and scrolling move the camera, and a click selects no component. The
  handles of the selected instance and of a plane are away meanwhile. Clicks
  in quick succession pick once each, but two or three at one place count as one. One that
  found nothing does not count.
- **7.8** For a clearance the pointer finds the ends of straight edges, edges and faces, and the picture has
  the distance, its parts along X, Y and Z and the one of 3.6 with its name. `MeasureState::prompt`, a `MeasurePrompt`, says what
  comes next, in the words of the filter that is set.
- **7.9** Nothing large holds up a frame. A dimension is measured again only when an instance of its
  subjects moved or has other geometry. A value that takes more than some milliseconds is worked out on a
  thread, and on the web, which has one, in pieces: one for each frame, where a step that cannot be divided
  waits until the same is asked for in more than ten frames. Until then the dimension is `Pending`. Its last value is in
  `Annotation::earlier` and is drawn faint, as what it was. The value of the place where a part comes to
  rest always follows. A click that completes a dimension puts it on the picture at once and `Measured`
  comes with the value; if there is none, the dimension goes and `Refused` says why. `measure_now` and
  `annotate` wait for the value. A pointer on a part whose faces and edges are not known yet (PV-ASM-7.8)
  finds `Pending`.
- **7.10** Lines are cut at the eye and at the border of the picture, for drawing and for picking alike, so
  an edge with an end behind the eye is found, marked and measured. A dimension has its text at the middle
  of the part that is in the picture, and none when nothing of it is.
- **7.11** Texts make room for each other within the picture, first upward and then downward, and
  lie over the lines of all dimensions.
- **7.12** The steps need no view: `MeasureSession` takes the picks and has the state, and `Annotations` keeps the
  values, for a scene, its features and settings (`MeasureStage`). `Annotations::settle` waits for values that are
  pending, and tells the clicks that wait for one. A window of another kind does as the view: in each frame `turn` goes on
  with what is pending without holding it up, and `hover`, `click`, `refresh` and `picture` hand on the pointer and say
  what to draw. The view hands its clicks to the same types.
- **7.13** With the feature `serde` a `Query` and an `Annotation` are saved. In a scene that was built again
  `Query::rebound` gives the same query with the instances and revisions of there, or nothing when an instance is
  gone. For how long the names in it are valid is in PV-ASM-4.8.
- **7.14** `restore_annotation` puts back a saved query without waiting, also when a part of it is not in the scene.
  It is not drawn then, has the reason in its `result`, can be saved again as it is, and gets its value once the
  part is there. A part with another revision makes it `Stale` until the host says with `rebind_annotations` that
  its geometry is the saved one. `Annotations::restore` and `rebind` do the same without a view.
- **7.15** `Quantity::COMMON` and `PickFilter::ALL` list what a tool offers, each with a `label` in English.

`Scene3dEvents::measure` tells the host of picks, refusals, dimensions and cancelling. A host that keeps
dimensions saves `Annotation::query`, and after loading gives it to `restore_annotation` (7.14). Where instances got other
numbers, `Query::rebound` changes them before (7.13).

```rust
use ecad_egui::Scene3dView;
use ecad_egui::measure::{MeasureEvent, PickFilter, Quantity};

fn clearance_tool(view: &mut Scene3dView) {
    view.measure.quantity = Quantity::Clearance;
    view.measure.filter = PickFilter::Bodies;
    view.set_measuring(true);
}

fn after_show(view: &Scene3dView, events: &[MeasureEvent], log: &mut Vec<String>) {
    for event in events {
        if let MeasureEvent::Measured { measurement, .. } = event {
            log.push(measurement.text(view.unit));
        }
    }
}
```

## PV-MEAS-8 Example

- **8.1** [`measure-viewer`](../examples/measure-viewer/README.md) has bodies of known dimensions.
  `--check` compares each value with the dimension its body was made with, and fails when one is
  farther off than its tolerance.

## Known gaps

- Models are triangles here. Their faces and edges count as exact only when the host supplies the shapes.
- No volumes, and no depth of an overlap.
- No angle of more than 90 degrees, since triangles do not tell which side of an edge was meant.
