# IGES models

How `pcb-scene3d` reads a component model in an IGES file (`.igs`, `.iges`) and writes it as STEP. An IGES file holds exact
curves and surfaces as a STEP file does, but most have a loose face for each side of a part. KiCad draws such
a model without knowing what is inside, and Altium Designer takes STEP alone.

Sources: `crates/pcb-scene3d/src/iges.rs` and `iges/` (feature `step`). Tests: `crates/pcb-scene3d/tests/iges.rs` and the test
modules in the sources. A runnable example is `crates/pcb-scene3d/examples/iges2step.rs`. The format is that of the Initial
Graphics Exchange Specification 5.3. Entities are named here by their numbers in it.

## PV-IGES-1 Reading

- **1.1** `iges::to_step` gives the STEP file as text, how many solids and open surfaces it has, and what was left out. The
  loaders read an IGES file through it, so a model looks the same before and after it is converted.
- **1.2** The fixed form of 80 columns is read, with the delimiters that the file names, exponents written with `D`, values
  left out and text that runs over the end of a line. A compressed file (gzip) is unpacked first.
- **1.3** The compressed form of IGES is `Unsupported`. The binary form and everything else is `Damaged`.
- **1.4** Lengths become millimetres by the unit and the model scale in the file. A unit with a name that is not known is
  `Unsupported`.
- **1.5** An entity that its file marks as hidden is not taken over. An entity that is shown and could not be read is counted
  in `left_out` by its type and form. Points, notes, dimensions, views and curves on their own are no part of a model
  and are not counted. A file without a face is `Empty`.

## PV-IGES-2 Structure

- **2.1** Faces are those of solids (186) and shells (514), faces of their own (510), trimmed surfaces (144), bounded surfaces
  (143), bounded planes (108 form 1), and surfaces that have a border and that no other entity uses.
- **2.2** A surface or a curve that another entity uses is not shown for itself. Only the parameters that are pointers by
  the standard count as uses, not a coordinate or a flag that happens to be the number of an entity.
- **2.3** Transformations (124) apply, one after the other, and may mirror. Subfigures (308) are placed by their instances (408)
  with a scale, solids by instances (430) and by assemblies (184), nested ones too. Each instance is a body of its own.
- **2.4** A face has its own colour, else that of what holds it, else that of its surface. Colours are the eight of the
  standard or defined ones (314).
- **2.5** A solid has the name that a property (406 form 15) gives it, else the name of the subfigure that it is in. A body
  without either has no name.

## PV-IGES-3 Geometry

- **3.1** Curves are lines (110), arcs (100), conics (104), polylines (106), splines (112, 126) and those joined to one (102).
- **3.2** Surfaces are planes (108, 190), cylinders, cones, spheres and tori (192 to 198), splines (114, 128), ruled
  surfaces (118), surfaces of revolution (120), tabulated cylinders (122), and planes at a distance (140).
- **3.3** A spline that is straight becomes a line, and one that is a circle an arc.
- **3.4** A spline surface that is a plane, a cylinder or a cone becomes one. A line or an arc that turns about an axis gives a
  cylinder, a cone, a plane, a sphere or a torus where it is one.
- **3.5** The outline of a trimmed surface is its curve in space. The curve in the parameters of the surface is not used.

## PV-IGES-4 Joining faces

- **4.1** Ends of curves within 0.0001 mm are one point. Where edges stay open, 0.001, 0.005 and 0.02 mm are tried as well, and
  the narrowest that leaves the fewest of them open is taken. Two curves between the same points that run alike are one edge.
- **4.2** A curve is cut where the end of another lies on it, once in each place. A face that is narrower than the distance
  at which points are joined is left out, and its neighbours meet.
- **4.3** The direction of a loop does not have to be right in the file: a loop that goes around a face is told by the area
  that it encloses. Neighbours are then turned until they agree which side is out.
- **4.4** A closed shell whose volume is less than nothing is turned over.
- **4.5** Faces join within a shell, within an instance of a subfigure, and among all faces that stand on their own. A shell
  of a solid stays a hollow of it. A hollow among loose faces is a solid of its own.
- **4.6** A shell in which every edge has two faces is written as a solid, any other one as an open surface.

## PV-IGES-5 Limits

[LIMITS.md](LIMITS.md) has the numbers.

- **5.1** The lines of a file are read a limited number of times, also when many entities claim the same ones. The values on
  them have a limit too.
- **5.2** Entities that name each other in a circle or multiply each other end with an error, not with endless work. So do
  instances without a face, and a name counts for each body that gets it. The work for a surface and for joining faces
  grows with what the file has, not with the sizes that it states.
- **5.3** A face with a point far from the origin is left out.
- **5.4** A damaged file gives an error or what can be read of it. Nothing panics.

## PV-IGES-6 The STEP file

- **6.1** The file is AP214 (`AUTOMOTIVE_DESIGN`) in millimetres, one product with a body for each solid and open surface. The
  same IGES file always gives the same bytes: it has no date.
- **6.2** `edit::Model`, `refine::survey` and `refine::refine` take an IGES file and work on the STEP file made from it. The ids
  in it belong to that file.
- **6.3** With a reader of `step::set_reader`, the faces are cut into triangles by it, also to find which side of a shell is
  out. `step::worker` takes IGES files as well.
- **6.4** Where a surface ends at a pole with no defined normal, the model and its parts use the triangle's normal at that
  vertex. The other vertices retain their smooth normals.
- **6.5** A name is in ASCII. Other letters are written as `\X2\` directives of ISO 10303-21, here and in the files of
  [EXPORT.md](EXPORT.md).

## Not read

Solids given by their measures or by boolean operations (150 to 182), surfaces at a distance from a curved one (140), and trimmed
surfaces with a curve in parameters alone. They are in `left_out`. Views, levels and line styles have no
meaning for a component model.
