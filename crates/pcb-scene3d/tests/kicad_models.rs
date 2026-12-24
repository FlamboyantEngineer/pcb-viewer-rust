//! Finding the model files that a KiCad board names (PV-MOD-8).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use pcb_scene3d::kicad::{
    ModelIndex, ModelLibrary, ModelPlace, ModelResolver, Places, System, board_version,
    model_paths, read_file, text_variables,
};

/// A folder of its own that goes away with the test.
struct Scratch(PathBuf, Option<fs::File>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let (dir, lease) = if let Some(run) = std::env::var_os("PCB_TEST_TMPDIR") {
            let root = PathBuf::from(run);
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap();
            let name = root.file_name().unwrap();
            assert_eq!(root.parent(), Some(workspace));
            let token = name.to_str().unwrap().strip_prefix(".pcb-test-").unwrap();
            assert!(token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(
                root.canonicalize().unwrap(),
                workspace.canonicalize().unwrap().join(name)
            );
            for file in [".owner", ".lease"] {
                assert!(root.join(file).symlink_metadata().unwrap().is_file());
            }
            // A surviving test must block recovery even if the Python runner exits.
            let lease = fs::File::open(root.join(".lease")).unwrap();
            lease.try_lock_shared().unwrap();
            let owner = fs::read_to_string(root.join(".owner")).unwrap();
            assert_eq!(owner.lines().next(), Some("pcb-test-v1"));
            assert_eq!(owner.lines().nth(3), root.to_str());
            (root.join(format!("job-{pid}-{n}")), Some(lease))
        } else {
            let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let name = format!("pcb-scene3d-kicad-{pid}-{n}-{nonce}");
            (std::env::temp_dir().join(name), None)
        };
        fs::create_dir(&dir).unwrap();
        Self(dir, lease)
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }

    fn settings(&self, version: &str, vars: &[(&str, &Path)]) {
        let vars: HashMap<_, _> = vars.iter().copied().collect();
        let json = serde_json::json!({"environment": {"vars": vars}});
        self.write(
            &format!("settings/{version}/kicad_common.json"),
            &json.to_string(),
        );
    }

    /// The programs, settings and environment of a computer with this folder as its disk.
    fn places(&self, variables: &[(&str, &Path)]) -> Places {
        Places {
            installs: vec![self.0.join("programs")],
            models: vec![self.0.join("shared")],
            settings: vec![self.0.join("settings")],
            variables: variables
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.to_str().unwrap().to_owned()))
                .collect(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Managed jobs are inspected together after every child releases the lease.
        if self.1.is_none()
            && let Err(error) = fs::remove_dir_all(&self.0)
        {
            eprintln!("Keeping {}: {error}", self.0.display());
        }
    }
}

fn found(library: &ModelLibrary, path: &str) -> Vec<String> {
    let index = ModelIndex::default();
    let files = ModelResolver::new(&index).library(library).resolve(path);
    let text = |place: &ModelPlace| match place {
        ModelPlace::Library(file) => String::from_utf8(read_file(file, 100).unwrap()).unwrap(),
        ModelPlace::Project(file) => panic!("{file} is not of the project"),
    };
    files.iter().map(|f| text(&f.place)).collect()
}

/// PV-MOD-8.3
#[test]
fn a_board_of_an_older_kicad_finds_the_library_of_the_newest_one() {
    let disk = Scratch::new();
    let model = "share/kicad/3dmodels/R.3dshapes/R.step";
    disk.write(&format!("programs/10.0/{model}"), "10");
    disk.write("programs/not-a-version/readme.txt", "");
    let library = ModelLibrary::find(&disk.places(&[]));
    for name in [
        "KICAD6_3DMODEL_DIR",
        "KICAD8_3DMODEL_DIR",
        "KICAD10_3DMODEL_DIR",
        "KICAD_3DMODEL_DIR",
        "KISYS3DMOD",
    ] {
        for path in [
            format!("${{{name}}}/R.3dshapes/R.step"),
            format!("$({name})/R.3dshapes/R.wrl"),
        ] {
            assert_eq!(found(&library, &path), ["10"], "{path}");
        }
    }
    assert_eq!(found(&library, "${HOME}/R.3dshapes/R.step"), [""; 0]);
    assert_eq!(found(&library, "R.3dshapes/R.step"), [""; 0]);

    // The library of the board's own version comes first, its release before a test build.
    for version in ["9.0", "8.99", "8.0"] {
        disk.write(&format!("programs/{version}/{model}"), version);
    }
    let library = ModelLibrary::find(&disk.places(&[]));
    let order = |name: &str| found(&library, &format!("${{{name}}}/R.3dshapes/R.step"));
    assert_eq!(order("KICAD8_3DMODEL_DIR")[0], "8.0");
    assert_eq!(order("KICAD9_3DMODEL_DIR")[0], "9.0");
    assert_eq!(order("KICAD7_3DMODEL_DIR")[0], "10");
    assert_eq!(order("KISYS3DMOD")[0], "10");
}

/// PV-MOD-8.3
#[test]
fn a_missing_model_of_the_own_version_is_taken_from_another() {
    let disk = Scratch::new();
    disk.write("programs/8.0/share/kicad/3dmodels/old.step", "old");
    disk.write("programs/9.0/share/kicad/3dmodels/new.step", "new");
    let shared = disk.write("shared/any.step", "any");
    let own = disk.write("own/mine.step", "mine");
    let dir = own.parent().unwrap();
    let places = disk.places(&[
        ("KICAD7_3DMODEL_DIR", dir),
        ("KICAD6_3DMODEL_DIR", Path::new("relative/folder")),
        ("PARTS", shared.parent().unwrap()),
    ]);
    let library = ModelLibrary::find(&places);
    for file in ["old", "new", "any", "mine"] {
        let path = format!("${{KICAD8_3DMODEL_DIR}}/{file}.step");
        assert_eq!(found(&library, &path), [file]);
    }
    assert_eq!(library.folders("KICAD7_3DMODEL_DIR")[0], dir);
    assert!(
        library.folders("PARTS").is_empty(),
        "a board does not read other variables of the environment"
    );
}

/// PV-MOD-8.4
#[test]
fn a_path_set_in_kicad_is_taken_from_the_version_of_the_board_or_the_newest() {
    let disk = Scratch::new();
    for version in ["8.0", "8.99", "10.0"] {
        let dir = disk.write(&format!("parts/{version}/item.step"), version);
        let dir = dir.parent().unwrap();
        disk.settings(
            version,
            &[
                ("PARTS", dir),
                ("RELATIVE", Path::new("../outside")),
                ("SHARE", Path::new("//example/parts")),
            ],
        );
    }
    disk.write("settings/11.0/kicad_common.json", "damaged");
    let mut library = ModelLibrary::find(&disk.places(&[]));
    let at = |version: &str| vec![disk.0.join("parts").join(version)];
    for (version, dir) in [
        (Some(8), at("8.0")),
        (Some(9), at("10.0")),
        (Some(10), at("10.0")),
        (None, at("10.0")),
    ] {
        library.version = version;
        assert_eq!(library.folders("PARTS"), dir, "{version:?}");
    }
    assert_eq!(library.folders("RELATIVE"), [""; 0].map(PathBuf::from));
    assert_eq!(library.folders("SHARE"), [""; 0].map(PathBuf::from));
    assert_eq!(found(&library, "${PARTS}/item.wrl"), ["10.0"]);

    // The same for a library variable that a person moved.
    disk.settings("10.0", &[("KICAD10_3DMODEL_DIR", &at("8.99")[0])]);
    let library = ModelLibrary::find(&disk.places(&[]));
    let path = "${KICAD8_3DMODEL_DIR}/item.step";
    assert_eq!(found(&library, path), ["8.99"]);
}

/// PV-MOD-8.5
#[test]
fn a_library_gives_only_model_files_that_lie_in_it() {
    let disk = Scratch::new();
    disk.write("shared/item.step", "first");
    let outside = disk.write("outside.step", "outside");
    disk.write("shared/notes.txt", "notes");
    let library = ModelLibrary::find(&disk.places(&[]));
    assert!(library.find_file("KISYS3DMOD", "item.step").is_some());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, disk.0.join("shared/link.step")).unwrap();
    let absolute = outside.to_str().unwrap();
    for path in [
        "../outside.step",
        r"..\outside.step",
        r"C:\item.step",
        absolute,
        "notes.txt",
        "missing.stp",
        "link.step",
    ] {
        assert_eq!(library.find_file("KISYS3DMOD", path), None, "{path}");
    }
    // The fixture manager refuses redirects, including test-created links.
    #[cfg(unix)]
    fs::remove_file(disk.0.join("shared/link.step")).unwrap();
    assert!(read_file(&outside, 6).is_err(), "over the limit");
    assert_eq!(read_file(&outside, 7).unwrap(), b"outside");
}

/// PV-MOD-8.1, PV-MOD-8.2
#[test]
fn a_project_gives_qualified_files_and_unambiguous_alternatives() {
    let index = ModelIndex::new(
        [
            "p/demo.kicad_pcb",
            "p/a/case.step",
            "p/b/case.step",
            "p/custom/case.step",
            "shared/PKG/other.STP",
            "local/part.step",
            "p/missing.step",
            "a/case.step",
            "p/direct.stpz",
            "p/alternate.wrz",
        ]
        .map(String::from),
        "p",
        Some(Path::new("/work")),
    );
    let project = br#"{"text_variables": {"PARTS": "${KIPRJMOD}/custom", "N": 3,
        "LOOP": "${LOOP}", "OUT": "/etc"}}"#;
    let resolver = ModelResolver::new(&index).variables(text_variables(project));
    for (path, name, file) in [
        (
            "${KIPRJMOD}/a/case.step",
            "${KIPRJMOD}/a/case.step",
            "p/a/case.step",
        ),
        (
            "$(KIPRJMOD)/b/case.step",
            "$(KIPRJMOD)/b/case.step",
            "p/b/case.step",
        ),
        (
            "${PARTS}/case.step",
            "${PARTS}/case.step",
            "p/custom/case.step",
        ),
        (
            r"${KICAD10_3DMODEL_DIR}\pkg\other.step",
            "${KICAD10_3DMODEL_DIR}/pkg/other.stp",
            "shared/PKG/other.STP",
        ),
        (
            "${KIPRJMOD}/../local/part.wrl",
            "${KIPRJMOD}/../local/part.step",
            "local/part.step",
        ),
        (
            "${KIPRJMOD}/direct.stpz",
            "${KIPRJMOD}/direct.stpz",
            "p/direct.stpz",
        ),
        (
            "${KIPRJMOD}/alternate.wrl",
            "${KIPRJMOD}/alternate.wrz",
            "p/alternate.wrz",
        ),
        (
            "/work/p/b/case.step",
            "/work/p/b/case.step",
            "p/b/case.step",
        ),
    ] {
        let files = resolver.resolve(path);
        assert_eq!(files.len(), 1, "{path}: {files:?}");
        assert_eq!(files[0].name, name);
        assert_eq!(files[0].place, ModelPlace::Project(file.into()));
    }
    for path in [
        "case.step",
        "kicad-embed://missing.step",
        "${KIPRJMOD}/../../local/part.wrl",
        "${LOOP}/direct2.step",
        "/other/p/b/case.step",
        "${OUT}/passwd.step",
        "p/demo.kicad_pcb",
        "",
    ] {
        assert_eq!(resolver.resolve(path), [], "{path}");
    }
}

/// PV-MOD-8.2
#[test]
fn a_variable_of_the_project_never_names_a_folder_of_the_disk() {
    let disk = Scratch::new();
    let model = disk.write("shared/item.step", "library");
    let index = ModelIndex::default();
    let library = ModelLibrary::find(&disk.places(&[]));
    let dir = model.parent().unwrap().to_str().unwrap().to_owned();
    let resolver = |value: &str| {
        let own = HashMap::from([("KICAD9_3DMODEL_DIR".to_owned(), value.to_owned())]);
        ModelResolver::new(&index).variables(own).library(&library)
    };
    let path = "${KICAD9_3DMODEL_DIR}/item.step";
    assert_eq!(resolver(&dir).resolve(path), []);
    // It can still stand for a library.
    assert_eq!(resolver("${KISYS3DMOD}").resolve(path).len(), 1);
}

/// PV-MOD-8.6
#[test]
fn the_usual_places_follow_the_system_and_its_environment() {
    let vars = |pairs: &[(&str, &str)]| {
        let pairs = pairs.iter();
        pairs
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<Vec<_>>()
    };
    let windows = Places::of(
        System::Windows,
        vars(&[
            ("PROGRAMFILES", "P"),
            ("ProgramW6432", "P"),
            ("LocalAppData", "L"),
            ("APPDATA", "A"),
        ]),
    );
    let join = |parts: &[&str]| parts.iter().collect::<PathBuf>();
    assert_eq!(
        windows.installs,
        [join(&["P", "KiCad"]), join(&["L", "Programs", "KiCad"])]
    );
    assert_eq!(windows.settings, [join(&["A", "kicad"])]);
    let home = [("HOME", "/home/a"), ("XDG_CONFIG_HOME", "")];
    let unix = Places::of(System::Unix, vars(&home));
    assert_eq!(unix.settings, [Path::new("/home/a/.config/kicad")]);
    assert_eq!(unix.models[0], Path::new("/usr/share/kicad/3dmodels"));
    let moved = [("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/cfg")];
    let unix = Places::of(System::Unix, vars(&moved));
    assert_eq!(unix.settings, [Path::new("/cfg/kicad")]);
    let mac = Places::of(System::Mac, vars(&home));
    assert_eq!(
        mac.settings,
        [Path::new("/home/a/Library/Preferences/kicad")]
    );
    assert_eq!(mac.models.len(), 1);
}

/// PV-MOD-8.4
#[test]
fn the_version_of_a_board_is_the_newest_its_models_name() {
    let hidden = Model3d {
        visible: false,
        ..Model3d::from_path("${KICAD11_3DMODEL_DIR}/x.step")
    };
    let models = [
        "${KICAD6_3DMODEL_DIR}/a.wrl",
        r"${KICAD8_3DMODEL_DIR}\b.step",
        "${KISYS3DMOD}/c.wrl",
        "kicad-embed://d.step",
    ];
    let mut models: Vec<_> = models.into_iter().map(Model3d::from_path).collect();
    models.push(hidden);
    let board = Board {
        components: vec![Component {
            models,
            ..Component::default()
        }],
        ..Board::default()
    };
    assert_eq!(board_version(&board), Some(8));
    let paths: Vec<_> = model_paths(&board).into_iter().collect();
    assert_eq!(
        paths,
        [
            "${KICAD6_3DMODEL_DIR}/a.wrl",
            "${KICAD8_3DMODEL_DIR}/b.step",
            "${KISYS3DMOD}/c.wrl"
        ]
    );
    assert_eq!(board_version(&Board::default()), None);
}
