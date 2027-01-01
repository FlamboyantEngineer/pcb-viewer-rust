//! STL corner cases: layout, letter case and binary files that look like text.

use pcb_scene3d::loaders::{LoadedModel, parse_stl};
use pcb_scene3d::mesh::Mesh;

fn triangles(m: &LoadedModel) -> usize {
    m.meshes.iter().map(Mesh::triangle_count).sum()
}

const TRIANGLE: &str = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\n\
                        vertex 0 1 0\nendloop\nendfacet\nendsolid t\n";

/// SM8-18: ASCII STL in any case and with any white space.
#[test]
fn ascii_stl_reads_in_any_case_and_layout() {
    for (what, text) in [
        ("plain", TRIANGLE.to_owned()),
        ("upper case", TRIANGLE.to_uppercase()),
        ("lone CR", TRIANGLE.replace('\n', "\r")),
        ("one line", TRIANGLE.replace('\n', " ")),
        ("Solid", TRIANGLE.replacen("solid", "Solid", 1)),
        (
            "a name of keywords",
            TRIANGLE.replace("solid t", "solid facet vertex 1 2 3"),
        ),
        ("no name", TRIANGLE.replace("solid t", "solid")),
    ] {
        let model = parse_stl(text.as_bytes(), 1.0).unwrap_or_else(|_| panic!("{what}"));
        assert_eq!(triangles(&model), 1, "{what}");
    }
    let two = format!("{TRIANGLE}{TRIANGLE}");
    for text in [two.clone(), two.replace('\n', " ")] {
        assert_eq!(triangles(&parse_stl(text.as_bytes(), 1.0).unwrap()), 2);
    }
    // A facet with two vertices still spoils the file.
    let broken = TRIANGLE.replacen("vertex 1 0 0\n", "", 1);
    assert!(parse_stl(broken.replace('\n', " ").as_bytes(), 1.0).is_err());
}

/// PV-MOD-5.2: a name ends where the next facet begins, also among many solids on one line. Looking for the
/// end of the line from each of them would take minutes here.
#[test]
fn many_solids_on_one_line_are_read() {
    let count = 20_000;
    let line = TRIANGLE.replace('\n', " ").repeat(count);
    let model = parse_stl(line.as_bytes(), 1.0).unwrap();
    assert_eq!(triangles(&model), count);
    // The words of a facet in a name are a facet on the same line only.
    let split = TRIANGLE.replace("solid t", "solid facet\nnormal");
    assert_eq!(triangles(&parse_stl(split.as_bytes(), 1.0).unwrap()), 1);
}

/// SM8-18: a header that starts with "solid" does not make a binary file ASCII.
#[test]
fn binary_stl_with_a_solid_header_and_bytes_after_the_end_reads() {
    let mut bytes = vec![0u8; 84];
    bytes[80] = 1;
    bytes.extend([0u8; 12]);
    for v in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
        bytes.extend(v.to_le_bytes());
    }
    bytes.extend([0, 0]);
    for word in [b"solid", b"SOLID", b"other"] {
        bytes[..5].copy_from_slice(word);
        for extra in [0, 1] {
            let mut file = bytes.clone();
            file.extend(vec![0u8; extra]);
            let model = parse_stl(&file, 1.0).unwrap_or_else(|_| panic!("{word:?} {extra}"));
            assert_eq!(triangles(&model), 1);
        }
    }
}
