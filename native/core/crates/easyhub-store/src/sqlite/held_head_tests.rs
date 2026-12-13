use super::*;

/// A held header decodes to the header that was read: key order, numbers and escapes included.
#[test]
fn a_held_head_decodes_to_the_head_it_holds() {
    let header = serde_json::json!({"z": 1, "a": [0.1, 1e300, -0.0, 18446744073709551615u64, -9007199254740993i64], "\"q\"": "é\u{1F600}\n", "o": {"b": null, "a": true}});
    let head =
        CatalogHead { session: "sess_a".into(), log_id: "l".into(), base_session: Some("sess_b".into()), header: header.as_object().unwrap().clone().into() };
    let back = HeldHead::of(&head).head().unwrap();
    assert_eq!(back, head);
    assert_eq!(back.header.keys().collect::<Vec<_>>(), head.header.keys().collect::<Vec<_>>());
}

/// A stopped run's body read at the deepest nesting one record may hold is folded under `owedStops`, deeper than any
/// record: the held header still decodes to it, so the rebuild writes the row it wrote from the folded header.
#[test]
fn a_header_deeper_than_any_one_record_is_held_and_decoded_whole() {
    let mut nested = serde_json::json!(1);
    for _ in 0..126 {
        nested = serde_json::Value::Array(vec![nested]);
    }
    let body_text = serde_json::to_string(&serde_json::json!({ "deep": nested })).unwrap();
    let body: serde_json::Value = serde_json::from_str(&body_text).expect("a record body within the parser's limit");
    let mut header = serde_json::Map::new();
    header.insert("title".into(), serde_json::json!("t"));
    crate::work_stops::apply(&mut header, "stop_1", crate::schema::record::WorkStopPhase::Stopped, Some(&body));
    let head = CatalogHead { session: "sess_a".into(), log_id: "l".into(), base_session: None, header: header.into() };
    let held = HeldHead::of(&head);
    assert!(serde_json::from_slice::<serde_json::Value>(&held.header).is_err(), "the folded header is past one record's limit");
    assert_eq!(held.head().unwrap(), head);
}
