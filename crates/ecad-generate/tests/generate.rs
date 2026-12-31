//! Parameters and values as a program and an agent use them.

use ecad_generate::{
    About, Figure, Generated, Generator, Parameter, Value, Values, draft, labels, resolve, run,
};
use ecad_model::Diagnostic;
use ecad_model::board::Board;

struct Windings;

impl Generator for Windings {
    fn about(&self) -> About {
        About {
            id: "windings",
            title: "Windings",
            summary: "Counts turns.",
        }
    }

    fn parameters(&self) -> Vec<Parameter> {
        let row = |turns: u32| Values::default().with("turns", turns);
        let columns = vec![
            Parameter::count("turns", "Turns", 1, [1, 20]),
            Parameter::choice("side", "Side", "a", &[("a", "First"), ("b", "Second")]),
        ];
        vec![
            Parameter::number("width", "Width", 0.2, "mm").range(0.1, 5.0),
            Parameter::flag("tap", "Centre tap", false),
            Parameter::number("tap_width", "Tap width", 0.3, "mm").when("tap", true),
            Parameter::list(
                "layers",
                "Layers",
                "layer",
                columns,
                [1, 4],
                vec![row(2), row(3)],
            ),
        ]
    }

    fn generate(&self, values: &Values) -> Result<Generated, Vec<Diagnostic>> {
        let mut total = 0;
        for layer in values.rows("layers") {
            let mut turns = 0;
            layer.read_count("turns", &mut turns);
            total += turns;
        }
        if total > 30 {
            let refused = Diagnostic::error("windings.crowded", "The turns touch.");
            return Err(vec![refused.about("layers")]);
        }
        let mut made = Generated::new(Board::default());
        made.figures = vec![Figure::new("turns", "Turns", f64::from(total), "")];
        Ok(made)
    }

    fn draft(&self, _: &Values) -> Option<Board> {
        Some(Board {
            thickness: 7,
            ..Board::default()
        })
    }
}

fn codes(given: &Values) -> Vec<(String, String)> {
    let refused = run(&Windings, given).unwrap_err();
    let pair = |d: Diagnostic| (d.code, d.items.concat());
    refused.into_iter().map(pair).collect()
}

/// PV-GEN-1.2, PV-GEN-2.1
#[test]
fn values_nobody_gave_have_their_defaults_also_in_rows() {
    let made = run(&Windings, &Values::default()).unwrap();
    assert!((made.figures[0].value - 5.0).abs() < 1e-9);
    let given = Values::default()
        .with(
            "layers",
            vec![Values::default().with("turns", 4_u32), Values::default()],
        )
        .with("tap", true);
    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::from_str::<Values>(r#"{"layers":[{"turns":4},{}],"tap":true}"#).unwrap(),
        given
    );
    let all = resolve(&Windings.parameters(), &given).unwrap();
    assert_eq!(all.get("width"), Some(&Value::Number(0.2)));
    assert_eq!(all.get("tap"), Some(&Value::Flag(true)));
    assert_eq!(all.rows("layers")[1].text("side"), Some("a"));
    let made = run(&Windings, &given).unwrap();
    assert!((made.figures[0].value - 5.0).abs() < 1e-9);
}

/// PV-GEN-2.2, PV-GEN-2.3
#[test]
fn each_value_that_does_not_fit_is_named_with_its_path() {
    let pair = |code: &str, path: &str| (format!("generate.{code}"), path.to_owned());
    let rows = vec![
        Values::default().with("turns", 2.5),
        Values::default().with("side", "c"),
    ];
    let given = Values::default()
        .with("width", 9.0)
        .with("tap", "yes")
        .with("colour", 1.0)
        .with("layers", rows);
    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::from_str::<Values>(
            r#"{"width":9,"tap":"yes","colour":1,"layers":[{"turns":2.5},{"side":"c"}]}"#
        )
        .unwrap(),
        given
    );
    assert_eq!(
        codes(&given),
        [
            pair("unknown-parameter", "colour"),
            pair("out-of-range", "width"),
            pair("wrong-type", "tap"),
            pair("out-of-range", "layers[0].turns"),
            pair("unknown-choice", "layers[1].side"),
        ]
    );
    let empty = Values::default().with("layers", Vec::new());
    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::from_str::<Values>(r#"{"layers":[]}"#).unwrap(),
        empty
    );
    assert_eq!(codes(&empty), [pair("list-length", "layers")]);
    let endless = Values::default().with("tap_width", f64::NAN);
    let refused = run(&Windings, &endless).unwrap_err();
    assert_eq!(
        refused[0].message,
        "Tap width is NaN mm. It has to be a finite number."
    );
}

/// PV-GEN-3.5
#[test]
fn refused_values_have_a_drawing_unless_they_do_not_fit() {
    let turns = |turns: u32| Values::default().with("turns", turns);
    let rows = |all: u32| Values::default().with("layers", vec![turns(all), turns(all)]);
    assert!(run(&Windings, &rows(20)).is_err());
    let drawn = draft(&Windings, &rows(20)).unwrap();
    assert_eq!(drawn.thickness, 7);
    assert!(draft(&Windings, &rows(21)).is_none());
}

/// PV-GEN-1.3
#[test]
fn a_parameter_matters_when_the_other_has_the_value() {
    let all = Windings.parameters();
    let tap = &all[2];
    assert!(!tap.matters(&all, &Values::default()));
    assert!(tap.matters(&all, &Values::default().with("tap", true)));
    assert!(all[0].matters(&all, &Values::default()));
}

/// PV-GEN-1.4
#[cfg(feature = "serde")]
#[test]
fn the_list_of_parameters_is_json_for_the_description_of_a_tool() {
    let text = serde_json::to_value(Windings.parameters()).unwrap();
    assert_eq!(text[0]["kind"]["type"], "number");
    assert_eq!(text[0]["kind"]["unit"], "mm");
    assert_eq!(text[2]["when"]["is"], true);
    assert_eq!(
        text[3]["kind"]["columns"][1]["kind"]["options"][1]["id"],
        "b"
    );
    assert_eq!(text[3]["default"][0]["turns"], 2.0);
}

/// PV-GEN-2.4
#[test]
fn paths_have_the_labels_of_a_form() {
    let all = Windings.parameters();
    let list = all[3].id;
    let paths = [format!("{list}[2].turns"), format!("{list}[0].turns")];
    let paths = paths.iter().map(String::as_str).chain(["tap", "nothing"]);
    assert_eq!(labels(&all, paths), [all[3].label, all[1].label]);
}
