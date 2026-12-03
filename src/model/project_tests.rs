use super::*;
#[test]
fn example_projects_round_trip_and_validate() {
    for source in [
        include_str!("../../examples/real.json"),
        include_str!("../../examples/complex.json"),
        include_str!("../../examples/definitions.json"),
        include_str!("../../examples/aaa-real.json"),
        include_str!("../../examples/aaa-complex.json"),
        include_str!("../../examples/numeric-functions.json"),
        include_str!("../../examples/complex-zeros-real-mode.json"),
    ] {
        let project: Project = serde_json::from_str(source).expect("example JSON");
        let compiled = project.compile().expect("valid nodes");
        crate::sampling::plan(&project.settings, &compiled).expect("valid settings");
        let encoded = serde_json::to_string(&project).expect("serialize");
        let loaded: Project = serde_json::from_str(&encoded).expect("round trip");
        assert_eq!(loaded.entries[0].real_y, project.entries[0].real_y);
        assert_eq!(
            loaded.entries[0].expressions,
            project.entries[0].expressions
        );
    }
}

#[test]
fn old_real_graph_setting_loads_as_the_matching_output_view() {
    for (source, expected) in [
        (
            r#"{"real_part_graph":true,"additional_paths":[{}]}"#,
            OutputProjection::Real,
        ),
        (
            r#"{"output_projection":"Magnitude","additional_paths":[{}]}"#,
            OutputProjection::Magnitude,
        ),
    ] {
        let mut settings: Settings = serde_json::from_str(source).unwrap();
        settings.resolve_paths();
        assert!(settings.legacy_output_projection.is_none());
        assert_eq!(settings.path_projection(0), expected);
        assert_eq!(settings.path_projection(1), expected);
        settings.additional_paths[0].output_projection = Some(OutputProjection::Imaginary);
        let mut loaded: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        loaded.resolve_paths();
        assert_eq!(loaded.path_projection(0), expected);
        assert_eq!(loaded.path_projection(1), OutputProjection::Imaginary);
    }
}
