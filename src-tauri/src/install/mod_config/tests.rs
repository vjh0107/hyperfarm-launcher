use serde_json::{Value, json};

use super::*;

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn writes_only_the_font_atlas_switch_when_there_is_no_config() {
    let text = edit_immediatelyfast(None).unwrap();

    assert_eq!(parsed(&text), json!({"font_atlas_resizing": false}));
}

#[test]
fn turns_off_font_atlas_resizing_and_keeps_the_other_settings() {
    let existing = r#"{
  "experimental_disable_error_checking": false,
  "font_atlas_resizing": true,
  "font_atlas_size": 1024,
  "map_atlas_generation": true
}"#;

    let text = edit_immediatelyfast(Some(existing)).unwrap();

    assert_eq!(
        parsed(&text),
        json!({
            "experimental_disable_error_checking": false,
            "font_atlas_resizing": false,
            "font_atlas_size": 1024,
            "map_atlas_generation": true
        })
    );
}

#[test]
fn adds_the_switch_to_a_config_that_lacks_it() {
    let text = edit_immediatelyfast(Some(r#"{"map_atlas_generation": false}"#)).unwrap();

    assert_eq!(
        parsed(&text),
        json!({"font_atlas_resizing": false, "map_atlas_generation": false})
    );
}

#[test]
fn leaves_a_config_that_already_has_it_off() {
    assert_eq!(
        edit_immediatelyfast(Some(
            r#"{"font_atlas_resizing": false, "font_atlas_size": 1024}"#
        )),
        None
    );
}

#[test]
fn leaves_a_config_it_cannot_read() {
    assert_eq!(edit_immediatelyfast(Some("{not json")), None);
    assert_eq!(edit_immediatelyfast(Some("[]")), None);
}

#[tokio::test]
async fn writes_the_config_into_a_missing_config_folder() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("config").join("immediatelyfast.json");

    prepare_immediatelyfast(&file).await;

    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(parsed(&text), json!({"font_atlas_resizing": false}));
}
