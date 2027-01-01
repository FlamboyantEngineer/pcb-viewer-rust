# Limits

What bounds work and memory on large or hostile input, and what happens at the bound. A limit never
panics. Constants named here are in the code of the crate given.

| Area | Limit | At the limit |
| --- | --- | --- |
| Sheet hierarchy (`ecad-model`) | 65 536 instances, 64 MiB of paths, 8 million checks | each sheet once, `model.schematic.instance-limit` |
| Bus names (`ecad-project`) | 4096 members, 4096 aliases and groups opened, 1 MiB of members, depth 8; 2 097 152 members of all buses | the rest is not expanded, `BUS_MEMBER_LIMIT` |
| Bus ranges (`ecad-project`) | 1024 steps, bounds of 32 digits, 1 MiB of members | a plain net name |
| Sheet paths in net names (`ecad-project`) | 4096 bytes each, 64 MiB together | number of the sheet, `SHEET_PATH_LIMIT` |
| Text of an electrical property or its evidence (`ecad-model`) | 65 536 bytes | not read, fault `invalid`; the text stays |
| Spectrum of one object (`ecad-model`) | 256 bands | not read, fault `invalid`; the text stays |
| Spectrum of a net (`ecad-model`) | 256 bands | the nearest are joined, `bands_joined` |
| Track lengths (`ecad-model`) | 64 pads per net, 32 for stubs | net skipped, or stubs left out |
| Zones on a negative plane for missing connections (`ecad-model`) | 10 million steps per layer and 64 for each edge of a zone, of which round splits take about 20; each crossing of two edges takes some, more with many zones over each other | each zone is one piece, splits do not part it |
| Arcs and Bézier curves (`ecad-model`, used by all) | 720 chords each | coarser curve |
| Track lengths (`ecad-model`) | 32 tracks and 32 vias of one size joined at one point, 64 stretches of a track tried in a pad | the nearest are used, `joints_limited` |
| Dashes (`ecad-draw`) | 20 000 marks per line | drawn solid |
| Sheet frame (`ecad-draw`) | 512 zones per side | the rest is not drawn |
| Label text gap (`ecad-draw`) | 0 to 10 text heights | the nearest of them, 0.15 when not finite |
| Clear items (`ecad-svg`) | 256 held for one mask | the next ones get a new mask |
| Nested groups (`ecad-svg`) | `log2(n) + 2` for `n` runs of clear items in a layer | masks repeat items instead |
| Fill check (`ecad-draw`) | 32 strip entries and 256 comparisons per point | the polygon is resolved by a boolean operation |
| Captures (`ecad-raster`) | 16 384 pixels per side, default 1568; images as many as the host allows (`Limits`) | error `image_too_large`, `too_many_images` |
| Size of captures (`ecad-raster`) | 16 megapixels each, 64 megapixels for the pictures and copper maps of one request, unless the host sets other `Limits`; fixed scale 4096 px/mm | error `image_too_large` |
| Courtyard outlines (`ecad-raster`) | 8192 pixels per side and 16 megapixels at the frame's scale | filled on a coarser picture of 4096 pixels |
| Report lists (`ecad-raster`) | 50 entries by default | cut, the total is given |
| Embedded pictures (`ecad-draw`) | 8192 pixels per side, 64 MiB decoded | no pixels; `ecad-raster` draws a crossed frame |
| Pictures on sheets (`ecad-egui`) | 8192 pixels per side, 64 MiB decoded | placeholder frame |
| Coordinates in 3D (`pcb-scene3d`) | 1 km from the scene's origin | moved to that distance |
| Circles in solids for analysis (`pcb-scene3d`) | 720 sides | coarser circle |
| Compressed models and archives (`pcb-scene3d`) | 256 MiB unpacked, all files together | model not loaded |
| STEP assemblies of several files (`pcb-scene3d`) | 1 million pairs of a shape and a document in one file, with the further versions of each document, paths of 65 535 bytes, as many root files as the archive has files | model not loaded |
| VRML (`pcb-scene3d`) | depth 256, 100 steps per byte, 20 million steps, 64 million numbers, of which a node or field counts as 8 | model not loaded |
| VRML shading (`pcb-scene3d`) | the same steps again for `creaseAngle` and for cutting faces | shape drawn flat, face drawn as a fan |
| STEP text (`pcb-scene3d`) | nesting 64, integers of 64 bits, 48 million parameters, of which a record counts as 2 | model not loaded |
| STEP curves and surfaces (`pcb-scene3d`) | spline degree and knot multiplicity 64 | model not loaded |
| STEP meshes (`pcb-scene3d`) | 256 chords per spline edge or extruded or turned spline, 4096 per circle, spheres and tori to 1/100 000 of their size, 64 added rows for a cylinder, cone, turned line or extruded curve, 200 million pairs of a grid place and a chord of the outline for one face | coarser mesh |
| Faces, outlines, curves and surfaces that a STEP file uses again (`pcb-scene3d`) | 10 million edges and points from the fifth use on, of which a face counts as 8 and the first 16 values of a curve or surface not at all; a chord counts as 4, from the ninth face of its edge on and where an edge has more than 257 | model not loaded |
| STEP coordinates (`pcb-scene3d`) | 1 km from the origin | face left out |
| Places of an edge that is off its STEP surface (`pcb-scene3d`) | 4 turns around an axis, or 4 lengths of a curve that has an end, from the middle of the surface. A straight line, a parabola and a hyperbola have none | face left out |
| Radius of a round STEP surface whose ends close an open outline (`pcb-scene3d`) | 1 km | face left out when its outline is open |
| STEP bodies of triangles (`pcb-scene3d`) | 2 million sets and faces and 50 million numbers in triangles, strips and fans, of which a face counts as 40 more, each as often as it is used, nesting 16 | model not loaded; for the nesting, set left out |
| STEP assemblies (`pcb-scene3d`) | 200 000 placement steps, nesting 32, 10 million triangles | model not loaded |
| Names of parts and bodies of a STEP file (`pcb-scene3d`) | 64 MiB, a shared name as often as it is given | parts not listed, file not opened for editing |
| Styles of a STEP file (`pcb-scene3d`) | 64 entities and 4096 parameters for one colour | no colour |
| Checks of edited models (`pcb-scene3d`) | 256 places in a body, tried for being inside another one | the middles of its largest triangles are tried |
| IGES (`pcb-scene3d`) | nesting 32, 500 000 faces, 500 000 shells and instances, 40 million parameters counted for each use, of which a byte of a name counts as 4, 32 million values read, 256 MiB of STEP, spline degree 25 | model not loaded; for the degree, face left out |
| IGES coordinates (`pcb-scene3d`) | 1 km from the origin | face left out |
| Flat faces in a STEP export (`pcb-scene3d`) | 50 000 triangles per model | model left out |
| STEP in a process of its own (`pcb-scene3d`) | 128 MiB in, 256 MiB out, 45 s, or as chosen | `TooLarge` or `TimedOut` |
| Decoded models (`pcb-scene3d`) | the bytes the caller allows | error, model not read |
| Pictures of models (`pcb-scene3d`) | 8 views, 4096 pixels per side, 10 million triangles | error `Size` or `Triangles` |
| Overlap tests on sheets (`ecad-egui`) | 1024 boxes compared one by one | their common box decides: more meshes, same picture |
| Highlighted nets on the GPU (`ecad-egui`) | net ids below 2^24 | a net with a larger id is not lit |
| Models kept decoded (`ecad-egui`) | the bytes the caller allows | the longest unused are decoded again |
| Highlighted nets in 3D (`ecad-egui`) | 20 000 triangles per call, 8 nets cached | built over several frames |
| Field grids and volumes (`ecad-field`) | 268 435 456 samples (2^28) | refused, `FieldError::Size` |
| Slices of volumes (`ecad-field`) | 16 777 216 places (2^24) | refused, `FieldError::Size` |
| Field grids drawn in 3D (`ecad-egui`) | the largest texture side of the driver | not drawn, a warning in the log |
| Numerical cells and elements (`ecad-field`) | 250 000 in a mesh | refused, `FieldError::Size` |
| Surfaces and sections of cells and elements (`ecad-field`) | 1 048 576 triangles each, 16 777 216 clipping steps | refused, `FieldError::Size` |
| Isolines (`ecad-field`) | 1000 lines on one scale | refused, `FieldError::Range` |
| Bounds of a colour scale (`ecad-field`) | ±4e37 | refused, `FieldError::Range` |

- **PV-LIMIT-1.1** Numbers that are not finite never reach a picture: angles and sizes count as 0,
  scales as 1, and a 3D model with such coordinates is not drawn. Coordinates stop at the ends of the
  64-bit range instead of wrapping.
- **PV-LIMIT-1.2** There is no limit on the number of items on a board. Time and memory grow with it.
