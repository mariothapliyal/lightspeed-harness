#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

use harness_measurements::{
    read_csv, read_json, read_path, Dimension, Format, LookupError, MetricKind, ReadError,
    ReadOptions, Report, Unit, UnitError, MAX_REPORT_BYTES,
};

const MEASURED: ReadOptions = ReadOptions {
    kind: Some(MetricKind::Measured),
};
const SIMULATED: ReadOptions = ReadOptions {
    kind: Some(MetricKind::Simulated),
};
const ANY: ReadOptions = ReadOptions { kind: None };

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
}

fn csv(text: &str) -> Result<Report, ReadError> {
    read_csv(text.as_bytes(), MEASURED)
}

fn json(text: &str) -> Result<Report, ReadError> {
    read_json(text.as_bytes(), MEASURED)
}

#[test]
fn long_csv_gives_named_values_with_units() {
    let report = read_path(&fixture("cmm_long.csv"), ANY).unwrap();
    assert_eq!(report.kind, MetricKind::Measured);
    assert_eq!(report.format, Format::Csv);
    assert_eq!(
        report.names(),
        [
            "bore_diameter",
            "surface_roughness_ra",
            "flatness",
            "cycle_time"
        ]
    );
    let bore = report.get("bore_diameter").unwrap();
    assert_eq!(bore.value, 12.007);
    assert_eq!(bore.unit, Unit::Millimetre);
    assert_eq!(bore.sample, None);
    assert_eq!(bore.location, "line 4");
    assert_eq!(
        report.get("surface_roughness_ra").unwrap().unit,
        Unit::Micrometre
    );
    assert!(close(
        report.value_in("cycle_time", Unit::Second).unwrap(),
        270.0
    ));
    // The quoted note with a comma and escaped quotes did not shift columns.
    assert_eq!(report.get("flatness").unwrap().value, 0.012);
}

#[test]
fn wide_csv_gives_one_sample_per_row() {
    let report = read_path(&fixture("sim_wide.csv"), SIMULATED).unwrap();
    assert_eq!(report.kind, MetricKind::Simulated);
    let times: Vec<_> = report
        .samples("cycle_time")
        .map(|m| (m.sample.as_deref().unwrap(), m.value, m.unit))
        .collect();
    assert_eq!(
        times,
        [
            ("adaptive_6mm", 312.5, Unit::Second),
            ("adaptive_8mm", 281.0, Unit::Second)
        ]
    );
    // The empty cell is no reading, not zero.
    let deflection: Vec<_> = report.samples("max_deflection").collect();
    assert_eq!(deflection.len(), 1);
    assert_eq!(deflection[0].location, "line 2, column 5");
    assert_eq!(
        report.get("cycle_time"),
        Err(LookupError::Ambiguous {
            name: "cycle_time".into(),
            count: 2
        })
    );
    assert_eq!(report.get("feed"), Err(LookupError::Missing("feed".into())));
}

#[test]
fn wide_csv_numbers_rows_only_when_there_are_several() {
    let one = csv("load [%],time [s]\n40,12\n").unwrap();
    assert_eq!(one.get("load").unwrap().sample, None);
    let two = csv("load [%]\r\n40\r\n45\r\n").unwrap();
    let samples: Vec<_> = two
        .samples("load")
        .map(|m| m.sample.clone().unwrap())
        .collect();
    assert_eq!(samples, ["1", "2"]);
}

#[test]
fn json_list_and_map_shapes_are_read() {
    let list = read_path(&fixture("sim_list.json"), ANY).unwrap();
    assert_eq!(list.kind, MetricKind::Simulated);
    assert_eq!(list.format, Format::Json);
    assert_eq!(list.get("spindle_speed").unwrap().unit, Unit::RevPerMinute);
    assert_eq!(list.get("spindle_speed").unwrap().location, "/metrics/1");
    assert_eq!(list.samples("tool_wear").count(), 2);

    let map = read_path(&fixture("probe_map.json"), MEASURED).unwrap();
    assert_eq!(map.kind, MetricKind::Measured);
    assert!(close(
        map.value_in("spindle_power", Unit::Watt).unwrap(),
        3400.0
    ));
    assert_eq!(
        map.get("wall_thickness").unwrap().location,
        "/metrics/wall_thickness"
    );
}

#[test]
fn report_carries_the_sha256_of_the_file_bytes() {
    let report = read_csv(b"name,value,unit\na,1,mm\n", MEASURED).unwrap();
    // sha256sum of exactly those bytes.
    assert_eq!(
        report.source_sha256,
        "de167daf74a523f6a94aa15451150ba8a3493e4f1bfdb9ba90927b28dc790d7c"
    );
    let other = read_csv(b"name,value,unit\na,1,mm\n\n", MEASURED).unwrap();
    assert_ne!(report.source_sha256, other.source_sha256);
    assert_eq!(report.metrics, other.metrics);
}

#[test]
fn kind_must_be_declared_and_must_agree() {
    let text = "name,value,unit\na,1,mm\n";
    assert!(matches!(
        read_csv(text.as_bytes(), ANY),
        Err(ReadError::KindUndeclared)
    ));
    assert!(matches!(
        read_path(&fixture("probe_map.json"), ANY),
        Err(ReadError::KindUndeclared)
    ));
    assert!(matches!(
        read_path(&fixture("cmm_long.csv"), SIMULATED),
        Err(ReadError::KindMismatch {
            expected: MetricKind::Simulated,
            found: MetricKind::Measured
        })
    ));
    assert!(matches!(
        read_path(&fixture("sim_list.json"), MEASURED),
        Err(ReadError::KindMismatch { .. })
    ));
    // A kind column is read, and one file cannot hold both kinds.
    let column = "name,value,unit,kind\na,1,mm,Simulated\n";
    assert_eq!(
        read_csv(column.as_bytes(), ANY).unwrap().kind,
        MetricKind::Simulated
    );
    let mixed = "name,value,unit,kind\na,1,mm,simulated\nb,1,mm,measured\n";
    assert!(matches!(
        read_csv(mixed.as_bytes(), ANY),
        Err(ReadError::KindMismatch { .. })
    ));
    assert!(matches!(
        read_csv(b"# kind: estimated\nname,value,unit\na,1,mm\n", ANY),
        Err(ReadError::BadKind { .. })
    ));
    assert!(matches!(
        read_json(br#"{"kind":"inferred","metrics":[]}"#, ANY),
        Err(ReadError::BadKind { .. })
    ));
}

#[test]
fn missing_and_unknown_units_are_refused() {
    assert!(matches!(
        csv("name,value,unit\nbore,12.0,\n"),
        Err(ReadError::Unit {
            source: UnitError::Missing,
            ..
        })
    ));
    match csv("name,value,unit\nbore,12.0,furlong\n") {
        Err(ReadError::Unit {
            name,
            location,
            source,
        }) => {
            assert_eq!(name, "bore");
            assert_eq!(location, "line 2");
            assert_eq!(source, UnitError::Unknown("furlong".into()));
        }
        other => panic!("{other:?}"),
    }
    // Case matters: MM is not mm.
    assert!(csv("name,value,unit\nbore,12.0,MM\n").is_err());
    assert!(matches!(
        csv("bore [mm],time\n12,3\n"),
        Err(ReadError::Csv { line: 1, .. })
    ));
    assert!(matches!(
        csv("bore [cubits]\n12\n"),
        Err(ReadError::Unit { .. })
    ));
    assert!(matches!(
        json(r#"{"metrics":[{"name":"bore","value":12.0}]}"#),
        Err(ReadError::Unit {
            source: UnitError::Missing,
            ..
        })
    ));
    assert!(matches!(
        json(r#"{"metrics":{"bore":{"value":12.0,"unit":7}}}"#),
        Err(ReadError::Json(_))
    ));
}

#[test]
fn values_that_are_not_finite_numbers_are_refused() {
    for text in [
        "",
        "abc",
        "12,5",
        "nan",
        "inf",
        "-infinity",
        "1e999",
        "12 mm",
    ] {
        let file = format!("name,value,unit\nbore,\"{text}\",mm\n");
        assert!(
            matches!(csv(&file), Err(ReadError::BadValue { .. })),
            "{text:?} was accepted"
        );
    }
    assert!(matches!(
        csv("bore [mm]\ntwelve\n"),
        Err(ReadError::BadValue { .. })
    ));
    // A number in a string is not a number.
    assert!(matches!(
        json(r#"{"metrics":[{"name":"bore","value":"12.0","unit":"mm"}]}"#),
        Err(ReadError::BadValue { .. })
    ));
    assert!(matches!(
        json(r#"{"metrics":[{"name":"bore","value":null,"unit":"mm"}]}"#),
        Err(ReadError::BadValue { .. })
    ));
    assert_eq!(
        csv("name,value,unit\na,-1.5e-3,mm\n")
            .unwrap()
            .get("a")
            .unwrap()
            .value,
        -0.0015
    );
}

#[test]
fn repeated_metrics_are_refused() {
    assert!(matches!(
        csv("name,value,unit\nbore,12.0,mm\nbore,12.1,mm\n"),
        Err(ReadError::Duplicate { sample: None, .. })
    ));
    assert!(matches!(
        csv("name,value,unit,sample\nbore,12.0,mm,p1\nbore,12.1,mm,p1\n"),
        Err(ReadError::Duplicate {
            sample: Some(_),
            ..
        })
    ));
    assert!(csv("name,value,unit,sample\nbore,12.0,mm,p1\nbore,12.1,mm,p2\n").is_ok());
    assert!(matches!(
        csv("bore [mm],bore [mm]\n12,12.1\n"),
        Err(ReadError::Duplicate { .. })
    ));
    assert!(matches!(
        csv("sample,bore [mm]\np1,12\np1,12.1\n"),
        Err(ReadError::Duplicate { .. })
    ));
    assert!(matches!(
        json(
            r#"{"metrics":[{"name":"bore","value":1,"unit":"mm"},{"name":"bore","value":2,"unit":"mm"}]}"#
        ),
        Err(ReadError::Duplicate { .. })
    ));
}

#[test]
fn malformed_csv_is_refused_with_its_line() {
    assert!(matches!(
        csv("name,value,unit\nbore,12.0\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\n\nbore,12.0,mm,extra\n"),
        Err(ReadError::Csv { line: 3, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\nbore,\"12.0,mm\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\n\"bore\"x,12.0,mm\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\nbo\"re,12.0,mm\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\n,12.0,mm\n"),
        Err(ReadError::EmptyName { .. })
    ));
    assert!(matches!(
        csv("sample,bore [mm]\n,12\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("bore,time\n12,3\n"),
        Err(ReadError::UnrecognisedLayout)
    ));
}

#[test]
fn quoted_fields_keep_commas_quotes_and_newlines() {
    let report =
        csv("name,value,unit\n\"bore, top\",12.0,mm\n\"a \"\"b\"\"\nc\",1,mm\nd,2,mm\n").unwrap();
    assert_eq!(report.names(), ["bore, top", "a \"b\"\nc", "d"]);
    // The line count continues past the newline inside the quoted name.
    assert_eq!(report.get("d").unwrap().location, "line 5");
}

#[test]
fn empty_and_oversized_and_malformed_reports_are_refused() {
    assert!(matches!(csv(""), Err(ReadError::Empty)));
    assert!(matches!(csv("# only a comment\n"), Err(ReadError::Empty)));
    assert!(matches!(csv("name,value,unit\n"), Err(ReadError::Empty)));
    assert!(matches!(json(r#"{"metrics":[]}"#), Err(ReadError::Empty)));
    assert!(matches!(json(r#"{"metrics":{}}"#), Err(ReadError::Empty)));
    assert!(matches!(json("[1,2]"), Err(ReadError::Json(_))));
    assert!(matches!(json("{"), Err(ReadError::Json(_))));
    assert!(matches!(json(r#"{"values":[]}"#), Err(ReadError::Json(_))));
    assert!(matches!(
        json(r#"{"metrics":[{"value":1,"unit":"mm"}]}"#),
        Err(ReadError::Json(_))
    ));
    assert!(matches!(
        read_csv(&[0xff, 0xfe, b'a'], MEASURED),
        Err(ReadError::NotUtf8)
    ));
    let big = vec![b' '; MAX_REPORT_BYTES as usize + 1];
    assert!(matches!(
        read_csv(&big, MEASURED),
        Err(ReadError::TooLarge { .. })
    ));
}

#[test]
fn byte_order_mark_and_header_case_are_tolerated() {
    let report = csv("\u{feff}Metric, Value ,UNIT\nbore, 12.0 , mm \n").unwrap();
    assert_eq!(report.get("bore").unwrap().value, 12.0);
}

#[test]
fn read_path_refuses_unknown_extensions_and_missing_files() {
    assert!(matches!(
        read_path(&fixture("report.txt"), MEASURED),
        Err(ReadError::UnknownFormat { .. })
    ));
    assert!(matches!(
        read_path(&fixture("absent.csv"), MEASURED),
        Err(ReadError::Io { .. })
    ));
}

#[test]
fn units_convert_within_a_dimension_only() {
    assert!(close(
        Unit::Inch.convert(1.0, Unit::Millimetre).unwrap(),
        25.4
    ));
    assert!(close(
        Unit::Micrometre.convert(800.0, Unit::Millimetre).unwrap(),
        0.8
    ));
    assert!(close(
        Unit::MetrePerMinute
            .convert(1.2, Unit::MillimetrePerSecond)
            .unwrap(),
        20.0
    ));
    assert!(close(Unit::Percent.convert(64.0, Unit::One).unwrap(), 0.64));
    assert!(close(
        Unit::CubicCentimetrePerMinute
            .convert(2.0, Unit::CubicMillimetrePerMinute)
            .unwrap(),
        2000.0
    ));
    assert_eq!(
        Unit::Millimetre.convert(1.0, Unit::Second),
        Err(UnitError::Incompatible {
            from: Unit::Millimetre,
            to: Unit::Second
        })
    );
    // Feed per revolution and feed per tooth are different quantities.
    assert!(Unit::MillimetrePerRev
        .convert(0.1, Unit::MillimetrePerTooth)
        .is_err());
    assert!(Unit::Count.convert(3.0, Unit::One).is_err());
}

#[test]
fn every_unit_symbol_reads_back_and_round_trips_through_the_base_unit() {
    let mut count = 0;
    for unit in Unit::all() {
        count += 1;
        assert_eq!(Unit::parse(unit.symbol()), Ok(unit));
        let dimension: Dimension = unit.dimension().unwrap();
        for other in Unit::all().filter(|other| other.dimension() == Some(dimension)) {
            let there = unit.convert(3.5, other).unwrap();
            assert!(close(other.convert(there, unit).unwrap(), 3.5));
        }
    }
    assert_eq!(count, 54);
    assert_eq!(Unit::parse(" µm "), Ok(Unit::Micrometre));
    assert_eq!(Unit::parse("ipm"), Ok(Unit::InchPerMinute));
    assert_eq!(Unit::parse(""), Err(UnitError::Missing));
}

#[test]
fn report_round_trips_through_json() {
    let report = read_path(&fixture("sim_wide.csv"), SIMULATED).unwrap();
    let text = serde_json::to_string(&report).unwrap();
    assert!(text.contains(r#""unit":"cm3/min""#));
    assert!(text.contains(r#""kind":"simulated""#));
    let back: Report = serde_json::from_str(&text).unwrap();
    assert_eq!(back, report);
}

#[test]
fn repeated_json_keys_are_refused() {
    for text in [
        r#"{"metrics":{"bore":{"value":1,"unit":"mm"},"bore":{"value":2,"unit":"mm"}}}"#,
        r#"{"kind":"simulated","kind":"measured","metrics":{"bore":{"value":1,"unit":"mm"}}}"#,
        r#"{"metrics":[{"name":"bore","value":1,"value":2,"unit":"mm"}]}"#,
        r#"{"metrics":[{"name":"bore","value":1,"unit":"mm","unit":"in"}]}"#,
        r#"{"metrics":[],"metrics":[{"name":"bore","value":1,"unit":"mm"}]}"#,
    ] {
        match json(text) {
            Err(ReadError::Json(reason)) => assert!(reason.contains("more than once"), "{reason}"),
            other => panic!("{text} gave {other:?}"),
        }
    }
}

#[test]
fn repeated_long_form_columns_are_refused() {
    for header in [
        "name,value,value,unit",
        "name,value,unit,Unit",
        "name,metric,value,unit",
        "name,value,unit,kind,kind",
        "name,value,unit,sample,sample",
    ] {
        let width = header.split(',').count();
        let row = ["a", "1", "mm", "mm", "mm"][..width].join(",");
        assert!(
            matches!(
                csv(&format!("{header}\n{row}\n")),
                Err(ReadError::Csv { line: 1, .. })
            ),
            "{header} was accepted"
        );
    }
    // Columns the reader ignores may repeat.
    assert!(csv("name,value,unit,note,note\na,1,mm,x,y\n").is_ok());
}

#[test]
fn json_locations_are_pointers_that_resolve() {
    let text = r#"{"metrics":{"feed/rev~max":{"value":0.2,"unit":"mm/rev"},"plain":{"value":1,"unit":"mm"}}}"#;
    let report = json(text).unwrap();
    let metric = report.get("feed/rev~max").unwrap();
    assert_eq!(metric.location, "/metrics/feed~1rev~0max");
    let document: serde_json::Value = serde_json::from_str(text).unwrap();
    for metric in &report.metrics {
        let found = document.pointer(&metric.location).unwrap();
        assert_eq!(found["value"].as_f64().unwrap(), metric.value);
    }
}

#[test]
fn bare_carriage_returns_are_refused() {
    // Text after a closing quote must not slip into the field behind a lone CR.
    assert!(matches!(
        csv("name,value,unit\n\"bore\"\rx,12.0,mm\n"),
        Err(ReadError::Csv { line: 2, .. })
    ));
    assert!(matches!(
        csv("name,value,unit\rbore,12.0,mm\r"),
        Err(ReadError::Csv { line: 1, .. })
    ));
    assert!(csv("name,value,unit\r\n\"bore\",12.0,mm\r\n").is_ok());
}

#[test]
fn json_map_metrics_keep_file_order() {
    let report = json(
        r#"{"kind":"measured","metrics":{"z":{"value":1,"unit":"mm"},"a":{"value":2,"unit":"mm"},"m":{"value":3,"unit":"mm"}}}"#,
    )
    .unwrap();
    assert_eq!(report.names(), ["z", "a", "m"]);
}

#[test]
fn csv_line_starting_with_hash_after_the_header_is_refused() {
    let dropped = csv("# kind: measured\nname,value,unit\na,1,mm\n#b,2,mm\n");
    assert!(
        matches!(dropped, Err(ReadError::Csv { line: 4, .. })),
        "{dropped:?}"
    );
    let only = csv("# kind: measured\nname,value,unit\n#a,1,mm\n");
    assert!(
        matches!(only, Err(ReadError::Csv { line: 3, .. })),
        "{only:?}"
    );

    let quoted = csv("# a note\n# kind: measured\nname,value,unit\n\"#b\",2,mm\n").unwrap();
    assert_eq!(quoted.names(), ["#b"]);
    assert_eq!(quoted.notes, ["a note"]);
}

#[test]
fn json_numeric_samples_that_are_equal_are_the_same_sample() {
    let repeated = json(
        r#"{"kind":"measured","metrics":[
            {"name":"bore","value":1,"unit":"mm","sample":1},
            {"name":"bore","value":2,"unit":"mm","sample":1.0}]}"#,
    );
    assert!(
        matches!(repeated, Err(ReadError::Duplicate { .. })),
        "{repeated:?}"
    );

    for (a, b) in [("0", "-0.0"), ("1000000000000000", "1e15"), ("-3", "-3.0")] {
        let text = format!(
            r#"{{"kind":"measured","metrics":[
                {{"name":"bore","value":1,"unit":"mm","sample":{a}}},
                {{"name":"bore","value":2,"unit":"mm","sample":{b}}}]}}"#
        );
        let repeated = json(&text);
        assert!(
            matches!(repeated, Err(ReadError::Duplicate { .. })),
            "{a} {b}: {repeated:?}"
        );
    }

    let report = json(
        r#"{"kind":"measured","metrics":[
            {"name":"bore","value":1,"unit":"mm","sample":2.0},
            {"name":"bore","value":2,"unit":"mm","sample":2.5}]}"#,
    )
    .unwrap();
    let labels: Vec<_> = report
        .samples("bore")
        .map(|m| m.sample.as_deref())
        .collect();
    assert_eq!(labels, [Some("2"), Some("2.5")]);
}

#[test]
fn added_machining_units_affine_temperature_and_conversion_guards() {
    // Affine temperature conversions: 0 degC == 32 degF == 273.15 K, 100 degC == 212 degF.
    assert!(close(
        Unit::DegreeCelsius
            .convert(0.0, Unit::DegreeFahrenheit)
            .unwrap(),
        32.0
    ));
    assert!(close(
        Unit::DegreeCelsius
            .convert(100.0, Unit::DegreeFahrenheit)
            .unwrap(),
        212.0
    ));
    assert!(close(
        Unit::DegreeFahrenheit.convert(32.0, Unit::Kelvin).unwrap(),
        273.15
    ));
    assert!(close(
        Unit::Kelvin.convert(273.15, Unit::DegreeCelsius).unwrap(),
        0.0
    ));

    // Stress, frequency, angle, area, stiffness, speed, roughness, force, power, electrical.
    assert!(close(
        Unit::Gigapascal.convert(0.25, Unit::Megapascal).unwrap(),
        250.0
    ));
    assert!(close(
        Unit::NewtonPerSquareMillimetre
            .convert(310.0, Unit::Megapascal)
            .unwrap(),
        310.0
    ));
    assert!(close(
        Unit::Kilohertz.convert(1.5, Unit::Hertz).unwrap(),
        1500.0
    ));
    assert!(close(
        Unit::Radian
            .convert(std::f64::consts::PI, Unit::Degree)
            .unwrap(),
        180.0
    ));
    assert!(close(
        Unit::Milliradian.convert(1000.0, Unit::Radian).unwrap(),
        1.0
    ));
    assert!(close(
        Unit::SquareMetre
            .convert(1.0, Unit::SquareCentimetre)
            .unwrap(),
        10_000.0
    ));
    assert!(close(
        Unit::SurfaceFeetPerMinute
            .convert(100.0, Unit::MetrePerMinute)
            .unwrap(),
        30.48
    ));
    assert!(close(
        Unit::Microinch.convert(63.0, Unit::Micrometre).unwrap(),
        1.6002
    ));
    assert!(close(
        Unit::PoundForce.convert(100.0, Unit::Newton).unwrap(),
        444.822_161_526_05
    ));
    assert!(close(
        Unit::Horsepower.convert(2.0, Unit::Kilowatt).unwrap(),
        1.491_399_743_164_540_4
    ));
    assert_eq!(Unit::parse("N/mm"), Ok(Unit::NewtonPerMillimetre));
    assert_eq!(Unit::parse("A"), Ok(Unit::Ampere));
    assert_eq!(Unit::parse("V"), Ok(Unit::Volt));

    // Non-finite and overflow guards.
    assert_eq!(
        Unit::Millimetre.convert(f64::NAN, Unit::Millimetre),
        Err(UnitError::NonFinite)
    );
    assert_eq!(
        Unit::Millimetre.convert(f64::INFINITY, Unit::Inch),
        Err(UnitError::NonFinite)
    );
    assert_eq!(
        Unit::Metre.convert(f64::MAX, Unit::Microinch),
        Err(UnitError::Overflow {
            from: Unit::Metre,
            to: Unit::Microinch
        })
    );
}

#[test]
fn csv_bare_cr_in_comment_quoted_whitespace_and_huge_json_sample_label() {
    // Bare CR in a comment must be refused rather than silently swallowing the header row.
    assert!(matches!(
        csv("# comment\rname,value,unit\na,1,mm\n"),
        Err(ReadError::Csv { line: 1, .. })
    ));
    // CRLF comments are accepted and preserved as notes.
    let crlf = csv("# first note\r\n# kind: measured\r\nname,value,unit\r\na,1,mm\r\n").unwrap();
    assert_eq!(crlf.notes, ["first note"]);

    // Leading and trailing spaces/tabs around quoted CSV fields are accepted.
    let spaced = csv("name, value, unit\n \"bore, top\" , 12.0 , \"mm\" \n").unwrap();
    assert_eq!(spaced.get("bore, top").unwrap().value, 12.0);
    assert_eq!(spaced.get("bore, top").unwrap().unit, Unit::Millimetre);

    // Huge float sample labels stay compact instead of expanding 301 digits.
    let huge = json(
        r#"{"kind":"measured","metrics":[{"name":"x","value":1,"unit":"mm","sample":1e300}]}"#,
    )
    .unwrap();
    let label = huge.get("x").unwrap().sample.as_deref().unwrap();
    assert!(label.len() <= 16, "unexpectedly long sample label: {label}");
}

#[test]
fn metrology_fields_notes_and_get_sample_round_trip() {
    let csv_report = csv("# CMM Zeiss Contura\n\
         name,value,unit,sample,uncertainty,nominal,upper_tol,lower_tol,feature,datum\n\
         bore_dia,12.007,mm,p1,0.002,12.0,0.018,0.0,hole-01,A|B|C\n\
         bore_dia,12.011,mm,p2,0.002,12.0,0.018,0.0,hole-01,A|B|C\n")
    .unwrap();
    assert_eq!(csv_report.notes, ["CMM Zeiss Contura"]);
    let p2 = csv_report.get_sample("bore_dia", "p2").unwrap();
    assert_eq!(p2.value, 12.011);
    assert_eq!(p2.uncertainty, Some(0.002));
    assert_eq!(p2.nominal, Some(12.0));
    assert_eq!(p2.upper_tol, Some(0.018));
    assert_eq!(p2.lower_tol, Some(0.0));
    assert_eq!(p2.feature.as_deref(), Some("hole-01"));
    assert_eq!(p2.datum.as_deref(), Some("A|B|C"));
    assert_eq!(
        csv_report.get_sample("bore_dia", "p9"),
        Err(LookupError::MissingSample {
            name: "bore_dia".into(),
            sample: "p9".into()
        })
    );
    assert_eq!(
        csv_report.get_sample("missing", "p1"),
        Err(LookupError::Missing("missing".into()))
    );

    // JSON round-trip with notes and metrology metadata.
    let json_text = serde_json::to_string(&csv_report).unwrap();
    let back: Report = serde_json::from_str(&json_text).unwrap();
    assert_eq!(back, csv_report);

    let from_json = json(
        r#"{"kind":"measured","notes":["Fixture A","20 C"],"metrics":[
            {"name":"flatness","value":0.008,"unit":"mm","uncertainty":0.001,
             "nominal":0.0,"upper_tol":0.02,"lower_tol":0.0,"feature":"top-face","datum":"A"}
        ]}"#,
    )
    .unwrap();
    assert_eq!(from_json.notes, ["Fixture A", "20 C"]);
    let flat = from_json.get("flatness").unwrap();
    assert_eq!(flat.uncertainty, Some(0.001));
    assert_eq!(flat.datum.as_deref(), Some("A"));

    // Negative uncertainty or inverted tolerances are refused.
    assert!(matches!(
        csv("name,value,unit,uncertainty\na,1,mm,-0.1\n"),
        Err(ReadError::BadValue { .. })
    ));
    assert!(matches!(
        csv("name,value,unit,lower_tol,upper_tol\na,1,mm,0.05,0.01\n"),
        Err(ReadError::BadValue { .. })
    ));
    assert!(matches!(
        json(
            r#"{"kind":"measured","metrics":[{"name":"a","value":1,"unit":"mm","uncertainty":-0.1}]}"#
        ),
        Err(ReadError::BadValue { .. })
    ));
}
