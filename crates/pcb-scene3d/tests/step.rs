//! Writes a box as STEP and reads it back through the scene's STEP loader.
#![cfg(feature = "step")]

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/solid.rs"]
mod solid;
#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/text.rs"]
mod text;

/// The text of a box, with blanks around `=` and after commas as many programs write them.
fn box_step(w: f64, d: f64, h: f64) -> String {
    let mut writer = solid::Solid::new();
    solid::block(&mut writer, [0.0; 3], [w, d, h]);
    writer.face([0.0, 0.0, 1.0], &[solid::square([0.0; 2], [w, d], h)]);
    writer.solid("box", None);
    let text = writer.file(&[]).replace(',', ", ");
    let lines = text.lines().map(|l| l.replacen('=', " = ", 1));
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn reads_a_box() {
    let text = box_step(2.0, 3.0, 4.0);
    let model = text::parse(&text).expect("box parses");
    let tris: usize = model
        .meshes
        .iter()
        .map(pcb_scene3d::mesh::Mesh::triangle_count)
        .sum();
    assert!(tris >= 12, "{tris} triangles");
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for m in &model.meshes {
        let (a, b) = m.bounds().unwrap();
        for k in 0..3 {
            lo[k] = lo[k].min(a[k]);
            hi[k] = hi[k].max(b[k]);
        }
    }
    for (k, want) in [2.0f32, 3.0, 4.0].into_iter().enumerate() {
        assert!(
            lo[k].abs() < 1e-4 && (hi[k] - want).abs() < 1e-4,
            "{lo:?} {hi:?}"
        );
    }
    // Normals point out of the box: triangles on the top face have +Z normals.
    let mut top = 0;
    for m in &model.meshes {
        for t in m.indices.as_chunks::<3>().0 {
            if t.iter()
                .all(|&i| (m.positions[i as usize][2] - 4.0).abs() < 1e-4)
            {
                top += 1;
                for &i in t {
                    assert!(m.normals[i as usize][2] > 0.99);
                }
            }
        }
    }
    assert!(top >= 2, "{top} top triangles");
}

#[test]
fn rejects_garbage() {
    assert!(text::parse("not a step file").is_none());
}

/// Two side walls of the embossed lettering of an inductor model (`WE-LQFS-4818_rev1.stp`,
/// faces #352 and #362, numbers rounded): extrusions 0.01 mm tall whose direction `VECTOR`
/// has magnitude 1000. The mesher loses the trim of the first one and returns the surface
/// up to its nominal parameter end, a needle 1 m tall (S3-2).
const LOST_TRIM: &str = r"ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_NAME('a','',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));
ENDSEC;
DATA;
#352=ADVANCED_FACE('',(#805,#806),#807,.T.);
#362=ADVANCED_FACE('',(#822),#823,.T.);
#805=FACE_OUTER_BOUND('',#1457,.T.);
#806=FACE_OUTER_BOUND('',#1458,.T.);
#807=SURFACE_OF_LINEAR_EXTRUSION('',#1459,#1460);
#822=FACE_OUTER_BOUND('',#1475,.T.);
#823=SURFACE_OF_LINEAR_EXTRUSION('',#1476,#1477);
#1457=EDGE_LOOP('',(#2653));
#1458=EDGE_LOOP('',(#2654));
#1459=B_SPLINE_CURVE_WITH_KNOTS('',3,(#2655,#2656,#2657,#2658,#2659,#2660,#2661,#2662,#2663,#2664,#2665,#2666,#2667,#2668,#2669,#2670,#2671,#2672,#2673,#2674,#2675,#2676),.UNSPECIFIED.,.T.,.F.,(4,2,2,3,2,3,3,3,4),(0.000000,0.119629,0.239259,0.360296,0.506488,0.646414,0.754586,0.860643,1.000000),.UNSPECIFIED.);
#1460=VECTOR('',#2677,1000.000000);
#1475=EDGE_LOOP('',(#2709,#2710,#2711,#2712));
#1476=B_SPLINE_CURVE_WITH_KNOTS('',3,(#2713,#2714,#2715,#2716,#2717,#2718,#2719,#2720,#2721,#2722,#2723,#2724,#2725,#2726,#2727,#2728),.UNSPECIFIED.,.F.,.F.,(4,3,3,3,3,4),(0.499265,0.607595,0.730441,0.841672,0.958533,1.000000),.UNSPECIFIED.);
#1477=VECTOR('',#2729,1000.000000);
#2653=ORIENTED_EDGE('',*,*,#4557,.T.);
#2654=ORIENTED_EDGE('',*,*,#4558,.F.);
#2655=CARTESIAN_POINT('',(-0.010771,2.555466,1.789000));
#2656=CARTESIAN_POINT('',(0.035530,2.555466,1.789000));
#2657=CARTESIAN_POINT('',(0.068971,2.564469,1.789000));
#2658=CARTESIAN_POINT('',(0.111414,2.601125,1.789000));
#2659=CARTESIAN_POINT('',(0.122025,2.624276,1.789000));
#2660=CARTESIAN_POINT('',(0.122025,2.679260,1.789000));
#2661=CARTESIAN_POINT('',(0.111414,2.702090,1.789000));
#2662=CARTESIAN_POINT('',(0.090514,2.720418,1.789000));
#2663=CARTESIAN_POINT('',(0.069272,2.739045,1.789000));
#2664=CARTESIAN_POINT('',(0.036173,2.748392,1.789000));
#2665=CARTESIAN_POINT('',(-0.051929,2.748392,1.789000));
#2666=CARTESIAN_POINT('',(-0.084083,2.738745,1.789000));
#2667=CARTESIAN_POINT('',(-0.106270,2.719774,1.789000));
#2668=CARTESIAN_POINT('',(-0.128270,2.700962,1.789000));
#2669=CARTESIAN_POINT('',(-0.138745,2.677652,1.789000));
#2670=CARTESIAN_POINT('',(-0.139067,2.650643,1.789000));
#2671=CARTESIAN_POINT('',(-0.139381,2.624284,1.789000));
#2672=CARTESIAN_POINT('',(-0.128135,2.601768,1.789000));
#2673=CARTESIAN_POINT('',(-0.106591,2.583118,1.789000));
#2674=CARTESIAN_POINT('',(-0.085207,2.564607,1.789000));
#2675=CARTESIAN_POINT('',(-0.053215,2.555466,1.789000));
#2676=CARTESIAN_POINT('',(-0.010771,2.555466,1.789000));
#2677=DIRECTION('',(-1.141265E-016,0.000000,1.000000));
#2709=ORIENTED_EDGE('',*,*,#4578,.F.);
#2710=ORIENTED_EDGE('',*,*,#4579,.F.);
#2711=ORIENTED_EDGE('',*,*,#4580,.T.);
#2712=ORIENTED_EDGE('',*,*,#4581,.T.);
#2713=CARTESIAN_POINT('',(0.116237,1.115273,1.789000));
#2714=CARTESIAN_POINT('',(0.126824,1.127513,1.789000));
#2715=CARTESIAN_POINT('',(0.132315,1.144855,1.789000));
#2716=CARTESIAN_POINT('',(0.131993,1.168006,1.789000));
#2717=CARTESIAN_POINT('',(0.131672,1.191148,1.789000));
#2718=CARTESIAN_POINT('',(0.127170,1.211414,1.789000));
#2719=CARTESIAN_POINT('',(0.117202,1.229421,1.789000));
#2720=CARTESIAN_POINT('',(0.107370,1.247181,1.789000));
#2721=CARTESIAN_POINT('',(0.093408,1.260289,1.789000));
#2722=CARTESIAN_POINT('',(0.076045,1.268649,1.789000));
#2723=CARTESIAN_POINT('',(0.062829,1.275012,1.789000));
#2724=CARTESIAN_POINT('',(0.042926,1.278295,1.789000));
#2725=CARTESIAN_POINT('',(0.016559,1.278295,1.789000));
#2726=CARTESIAN_POINT('',(0.009378,1.278295,1.789000));
#2727=CARTESIAN_POINT('',(0.002197,1.278510,1.789000));
#2728=CARTESIAN_POINT('',(-0.004983,1.278617,1.789000));
#2729=DIRECTION('',(-1.141265E-016,0.000000,1.000000));
#4557=EDGE_CURVE('',#5231,#5231,#5232,.T.);
#4558=EDGE_CURVE('',#5233,#5233,#5234,.T.);
#4578=EDGE_CURVE('',#5268,#5269,#5270,.T.);
#4579=EDGE_CURVE('',#5271,#5268,#5272,.T.);
#4580=EDGE_CURVE('',#5271,#5273,#5274,.T.);
#4581=EDGE_CURVE('',#5273,#5269,#5275,.T.);
#5231=VERTEX_POINT('',#6226);
#5232=B_SPLINE_CURVE_WITH_KNOTS('',3,(#6227,#6228,#6229,#6230,#6231,#6232,#6233,#6234,#6235,#6236,#6237,#6238,#6239,#6240,#6241,#6242,#6243,#6244,#6245,#6246,#6247,#6248),.UNSPECIFIED.,.T.,.F.,(4,2,2,3,2,3,3,3,4),(0.000000,0.119629,0.239259,0.360296,0.506488,0.646414,0.754586,0.860643,1.000000),.UNSPECIFIED.);
#5233=VERTEX_POINT('',#6249);
#5234=B_SPLINE_CURVE_WITH_KNOTS('',3,(#6250,#6251,#6252,#6253,#6254,#6255,#6256,#6257,#6258,#6259,#6260,#6261,#6262,#6263,#6264,#6265,#6266,#6267,#6268,#6269,#6270,#6271),.UNSPECIFIED.,.T.,.F.,(4,2,2,3,2,3,3,3,4),(0.000000,0.119629,0.239259,0.360296,0.506488,0.646414,0.754586,0.860643,1.000000),.UNSPECIFIED.);
#5268=VERTEX_POINT('',#6321);
#5269=VERTEX_POINT('',#6322);
#5270=B_SPLINE_CURVE_WITH_KNOTS('',3,(#6323,#6324,#6325,#6326,#6327,#6328,#6329,#6330,#6331,#6332,#6333,#6334,#6335,#6336,#6337,#6338),.UNSPECIFIED.,.F.,.F.,(4,3,3,3,3,4),(0.499265,0.607595,0.730441,0.841672,0.958533,1.000000),.UNSPECIFIED.);
#5271=VERTEX_POINT('',#6339);
#5272=LINE('',#6340,#6341);
#5273=VERTEX_POINT('',#6342);
#5274=B_SPLINE_CURVE_WITH_KNOTS('',3,(#6343,#6344,#6345,#6346,#6347,#6348,#6349,#6350,#6351,#6352,#6353,#6354,#6355,#6356,#6357,#6358),.UNSPECIFIED.,.F.,.F.,(4,3,3,3,3,4),(0.499265,0.607595,0.730441,0.841672,0.958533,1.000000),.UNSPECIFIED.);
#5275=LINE('',#6359,#6360);
#6226=CARTESIAN_POINT('',(-0.010771,2.555466,1.789000));
#6227=CARTESIAN_POINT('',(-0.010771,2.555466,1.789000));
#6228=CARTESIAN_POINT('',(0.035530,2.555466,1.789000));
#6229=CARTESIAN_POINT('',(0.068971,2.564469,1.789000));
#6230=CARTESIAN_POINT('',(0.111414,2.601125,1.789000));
#6231=CARTESIAN_POINT('',(0.122025,2.624276,1.789000));
#6232=CARTESIAN_POINT('',(0.122025,2.679260,1.789000));
#6233=CARTESIAN_POINT('',(0.111414,2.702090,1.789000));
#6234=CARTESIAN_POINT('',(0.090514,2.720418,1.789000));
#6235=CARTESIAN_POINT('',(0.069272,2.739045,1.789000));
#6236=CARTESIAN_POINT('',(0.036173,2.748392,1.789000));
#6237=CARTESIAN_POINT('',(-0.051929,2.748392,1.789000));
#6238=CARTESIAN_POINT('',(-0.084083,2.738745,1.789000));
#6239=CARTESIAN_POINT('',(-0.106270,2.719774,1.789000));
#6240=CARTESIAN_POINT('',(-0.128270,2.700962,1.789000));
#6241=CARTESIAN_POINT('',(-0.138745,2.677652,1.789000));
#6242=CARTESIAN_POINT('',(-0.139067,2.650643,1.789000));
#6243=CARTESIAN_POINT('',(-0.139381,2.624284,1.789000));
#6244=CARTESIAN_POINT('',(-0.128135,2.601768,1.789000));
#6245=CARTESIAN_POINT('',(-0.106591,2.583118,1.789000));
#6246=CARTESIAN_POINT('',(-0.085207,2.564607,1.789000));
#6247=CARTESIAN_POINT('',(-0.053215,2.555466,1.789000));
#6248=CARTESIAN_POINT('',(-0.010771,2.555466,1.789000));
#6249=CARTESIAN_POINT('',(-0.010771,2.555466,1.799000));
#6250=CARTESIAN_POINT('',(-0.010771,2.555466,1.799000));
#6251=CARTESIAN_POINT('',(0.035530,2.555466,1.799000));
#6252=CARTESIAN_POINT('',(0.068971,2.564469,1.799000));
#6253=CARTESIAN_POINT('',(0.111414,2.601125,1.799000));
#6254=CARTESIAN_POINT('',(0.122025,2.624276,1.799000));
#6255=CARTESIAN_POINT('',(0.122025,2.679260,1.799000));
#6256=CARTESIAN_POINT('',(0.111414,2.702090,1.799000));
#6257=CARTESIAN_POINT('',(0.090514,2.720418,1.799000));
#6258=CARTESIAN_POINT('',(0.069272,2.739045,1.799000));
#6259=CARTESIAN_POINT('',(0.036173,2.748392,1.799000));
#6260=CARTESIAN_POINT('',(-0.051929,2.748392,1.799000));
#6261=CARTESIAN_POINT('',(-0.084083,2.738745,1.799000));
#6262=CARTESIAN_POINT('',(-0.106270,2.719774,1.799000));
#6263=CARTESIAN_POINT('',(-0.128270,2.700962,1.799000));
#6264=CARTESIAN_POINT('',(-0.138745,2.677652,1.799000));
#6265=CARTESIAN_POINT('',(-0.139067,2.650643,1.799000));
#6266=CARTESIAN_POINT('',(-0.139381,2.624284,1.799000));
#6267=CARTESIAN_POINT('',(-0.128135,2.601768,1.799000));
#6268=CARTESIAN_POINT('',(-0.106591,2.583118,1.799000));
#6269=CARTESIAN_POINT('',(-0.085207,2.564607,1.799000));
#6270=CARTESIAN_POINT('',(-0.053215,2.555466,1.799000));
#6271=CARTESIAN_POINT('',(-0.010771,2.555466,1.799000));
#6321=CARTESIAN_POINT('',(0.116237,1.115273,1.799000));
#6322=CARTESIAN_POINT('',(-0.004983,1.278617,1.799000));
#6323=CARTESIAN_POINT('',(0.116237,1.115273,1.799000));
#6324=CARTESIAN_POINT('',(0.126824,1.127513,1.799000));
#6325=CARTESIAN_POINT('',(0.132315,1.144855,1.799000));
#6326=CARTESIAN_POINT('',(0.131993,1.168006,1.799000));
#6327=CARTESIAN_POINT('',(0.131672,1.191148,1.799000));
#6328=CARTESIAN_POINT('',(0.127170,1.211414,1.799000));
#6329=CARTESIAN_POINT('',(0.117202,1.229421,1.799000));
#6330=CARTESIAN_POINT('',(0.107370,1.247181,1.799000));
#6331=CARTESIAN_POINT('',(0.093408,1.260289,1.799000));
#6332=CARTESIAN_POINT('',(0.076045,1.268649,1.799000));
#6333=CARTESIAN_POINT('',(0.062829,1.275012,1.799000));
#6334=CARTESIAN_POINT('',(0.042926,1.278295,1.799000));
#6335=CARTESIAN_POINT('',(0.016559,1.278295,1.799000));
#6336=CARTESIAN_POINT('',(0.009378,1.278295,1.799000));
#6337=CARTESIAN_POINT('',(0.002197,1.278510,1.799000));
#6338=CARTESIAN_POINT('',(-0.004983,1.278617,1.799000));
#6339=CARTESIAN_POINT('',(0.116237,1.115273,1.789000));
#6340=CARTESIAN_POINT('',(0.116237,1.115273,1.789000));
#6341=VECTOR('',#8397,1000.000000);
#6342=CARTESIAN_POINT('',(-0.004983,1.278617,1.789000));
#6343=CARTESIAN_POINT('',(0.116237,1.115273,1.789000));
#6344=CARTESIAN_POINT('',(0.126824,1.127513,1.789000));
#6345=CARTESIAN_POINT('',(0.132315,1.144855,1.789000));
#6346=CARTESIAN_POINT('',(0.131993,1.168006,1.789000));
#6347=CARTESIAN_POINT('',(0.131672,1.191148,1.789000));
#6348=CARTESIAN_POINT('',(0.127170,1.211414,1.789000));
#6349=CARTESIAN_POINT('',(0.117202,1.229421,1.789000));
#6350=CARTESIAN_POINT('',(0.107370,1.247181,1.789000));
#6351=CARTESIAN_POINT('',(0.093408,1.260289,1.789000));
#6352=CARTESIAN_POINT('',(0.076045,1.268649,1.789000));
#6353=CARTESIAN_POINT('',(0.062829,1.275012,1.789000));
#6354=CARTESIAN_POINT('',(0.042926,1.278295,1.789000));
#6355=CARTESIAN_POINT('',(0.016559,1.278295,1.789000));
#6356=CARTESIAN_POINT('',(0.009378,1.278295,1.789000));
#6357=CARTESIAN_POINT('',(0.002197,1.278510,1.789000));
#6358=CARTESIAN_POINT('',(-0.004983,1.278617,1.789000));
#6359=CARTESIAN_POINT('',(-0.004983,1.278617,1.789000));
#6360=VECTOR('',#8398,1000.000000);
#8397=DIRECTION('',(-1.141265E-016,0.000000,1.000000));
#8398=DIRECTION('',(-1.141265E-016,0.000000,1.000000));
#999990=OPEN_SHELL('',(#352,#362));
#999991 =(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
ENDSEC;
END-ISO-10303-21;
";

#[test]
fn a_face_that_loses_its_trim_is_dropped_not_meshed_untrimmed() {
    let model = text::parse(LOST_TRIM).expect("the intact wall stays");
    let mut hi = [f32::MIN; 3];
    let mut lo = [f32::MAX; 3];
    for m in &model.meshes {
        let (a, b) = m.bounds().unwrap();
        for k in 0..3 {
            lo[k] = lo[k].min(a[k]);
            hi[k] = hi[k].max(b[k]);
        }
    }
    assert!(lo[2] > 1.78 && hi[2] < 1.81, "{lo:?} {hi:?}");
    assert!(hi[0] < 2.5 && hi[1] < 2.9, "{lo:?} {hi:?}");
}

/// A named way to replace a reference direction, given the axis direction's coordinates.
type Variant = (&'static str, fn(&str) -> String);

/// `text` with the reference direction of its last `AXIS2_PLACEMENT_3D` (a face's plane in
/// the box) replaced by `direction`, given the axis direction's coordinates.
fn with_last_reference_direction(text: &str, direction: impl Fn(&str) -> String) -> String {
    let plane = text.lines().rfind(|l| l.contains(" = PLANE("));
    let (_, placed) = plane.and_then(|l| l.rsplit_once('#')).expect("a plane");
    let placed = format!("#{} = AXIS2_PLACEMENT_3D(", placed.trim_end_matches(");"));
    let placement = text.lines().find(|l| l.starts_with(&placed));
    let placement = placement.expect("a placement");
    let ids: Vec<String> = placement
        .split('#')
        .skip(2)
        .map(|r| {
            format!(
                "#{}",
                r.split(|c: char| !c.is_ascii_digit()).next().unwrap()
            )
        })
        .collect();
    let [_, axis, reference] = &ids[..] else {
        panic!("{placement}");
    };
    let head = |l: &str| l.split('=').next().unwrap_or("").trim().to_owned();
    let axis_line = text.lines().find(|l| head(l) == *axis).expect("axis");
    let coordinates = &axis_line[axis_line.rfind('(').expect("axis tuple")..];
    let coordinates = &coordinates[..=coordinates.find(')').unwrap()];
    let mut found = false;
    let out = text
        .lines()
        .map(|l| {
            if head(l) == *reference && l.contains("DIRECTION") {
                found = true;
                format!("{reference} = DIRECTION('', {});", direction(coordinates))
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(found, "{reference} not found");
    out
}

/// S4-2: a placement whose reference direction is zero, tiny or parallel to its axis gives
/// the plane no frame; the box still loads (with the default reference direction)
/// instead of tessellating without end.
#[test]
fn a_degenerate_reference_direction_does_not_hang_the_tessellation() {
    let text = box_step(2.0, 3.0, 4.0);
    // The unchanged reference direction loads.
    let same = with_last_reference_direction(&text, |_| String::from("(1.0, 0.0, 0.0)"));
    assert!(text::parse(&same).is_some());
    let variants: [Variant; 4] = [
        ("zero", |_| String::from("(0.0, 0.0, 0.0)")),
        ("tiny", |_| String::from("(1.0E-300, 0.0, 0.0)")),
        ("the axis", str::to_owned),
        ("twice the axis, reversed", |axis| {
            let v: Vec<String> = axis
                .trim_matches(|c| c == '(' || c == ')')
                .split(',')
                .map(|x| format!("{:?}", -2.0 * x.trim().parse::<f64>().unwrap()))
                .collect();
            format!("({})", v.join(", "))
        }),
    ];
    for (what, direction) in variants {
        let mutated = with_last_reference_direction(&text, direction);
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let tris = text::parse(&mutated).map(|m| {
                m.meshes
                    .iter()
                    .map(pcb_scene3d::mesh::Mesh::triangle_count)
                    .sum::<usize>()
            });
            let _ = send.send(tris);
        });
        let tris = receive
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{what}: still tessellating"));
        assert!(tris.is_some_and(|t| t >= 12), "{what}: {tris:?}");
    }
}

/// The box with the `LINE` of its first edge replaced by a degree-1 B-spline through the
/// edge's end points, with these multiplicities and knots.
fn box_with_spline_edge(multiplicities: &str, knots: &str) -> String {
    let text = box_step(2.0, 3.0, 4.0);
    let record = |prefix: &str, id: &str| {
        let rest = text
            .lines()
            .find_map(|l| {
                let (head, body) = l.split_once(" = ")?;
                (head == id).then_some(body)?.strip_prefix(prefix)
            })
            .unwrap_or_else(|| panic!("no {prefix} {id}"));
        rest.trim_end_matches(");")
            .split(", ")
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let edge = text
        .lines()
        .find_map(|l| l.split_once(" = EDGE_CURVE('', ").map(|(_, rest)| rest))
        .unwrap();
    let a: Vec<&str> = edge.trim_end_matches(");").split(", ").collect();
    let point = |vertex: &str| record("VERTEX_POINT('', ", vertex)[0].clone();
    let (mut from, mut to) = (point(a[0]), point(a[1]));
    if a[3] == ".F." {
        std::mem::swap(&mut from, &mut to);
    }
    let curve = a[2];
    assert!(text.contains(&format!("{curve} = LINE(")), "{curve}");
    text.lines()
        .map(|l| {
            if l.starts_with(&format!("{curve} = LINE(")) {
                format!(
                    "{curve} = B_SPLINE_CURVE_WITH_KNOTS('',1,({from},{to}),.UNSPECIFIED.,\
                     .F.,.F.,({multiplicities}),({knots}),.UNSPECIFIED.);"
                )
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// S6-3: knot data that would be indexed past or allocated without end is refused; a sound spline edge still reads.
#[test]
fn a_spline_with_bad_knots_is_refused_without_a_panic() {
    let triangles = |text: &str| {
        text::parse(text).map(|m| {
            m.meshes
                .iter()
                .map(pcb_scene3d::mesh::Mesh::triangle_count)
                .sum::<usize>()
        })
    };
    let sound = triangles(&box_with_spline_edge("2,2", "0.,1."));
    assert!(sound.is_some_and(|t| t >= 12), "{sound:?}");
    for (multiplicities, knots) in [
        ("2,2", "1.,0."),
        ("2", "0.,1."),
        ("2,-1", "0.,1."),
        ("2,400000000", "0.,1."),
    ] {
        let start = std::time::Instant::now();
        let read = triangles(&box_with_spline_edge(multiplicities, knots));
        assert_eq!(read, None, "({multiplicities}) ({knots})");
        assert!(start.elapsed().as_secs() < 1, "{:?}", start.elapsed());
    }
    // The same checks reach the knot record of a complex (rational) spline.
    let complex = box_step(2.0, 3.0, 4.0).replace(
        "ENDSEC;\nEND-ISO",
        "#9000 = ( BOUNDED_CURVE() B_SPLINE_CURVE(1,(#1,#1),.UNSPECIFIED.,.F.,.F.) \
         B_SPLINE_CURVE_WITH_KNOTS((2,-1),(0.,1.),.UNSPECIFIED.) CURVE() \
         GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_CURVE((1.,1.)) \
         REPRESENTATION_ITEM('') );\nENDSEC;\nEND-ISO",
    );
    assert!(complex.contains("#9000"));
    assert_eq!(triangles(&complex), None);
}
