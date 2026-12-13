use super::*;
use easyhub_store::schema::record::Form;

fn row(ordinal: u64, turn: &str, model: bool, archived: bool) -> HistoryRow {
    HistoryRow {
        session: "sess_a".into(),
        ordinal,
        iid: format!("i{ordinal}"),
        turn: Some(turn.into()),
        form: if model { Form::Message } else { Form::Display },
        model,
        pos: easyhub_store::schema::checkpoint::FramePos { ordinal, file_no: 0, offset: 0 },
        frame_len: 0,
        amend: None,
        amends: Vec::new(),
        archived,
        dropped_text: archived,
        dropped_calls: Vec::new(),
        kept: Vec::new(),
        model_switches: Vec::new(),
        end: None,
    }
}

/// A restored window marks the rows a compaction took out: its model rows, and the end row of a turn none of whose messages
/// is left; a turn that kept a message stays live whole.
#[test]
fn a_window_marks_the_rows_a_compaction_took_out_and_the_end_of_a_turn_left_with_nothing() {
    let rows = [
        row(1, "t1", true, true),
        row(2, "t1", false, false),
        row(3, "t2", true, true),
        row(4, "t2", true, false),
        row(5, "t2", false, false),
        row(6, "t3", true, false),
        row(7, "t3", false, false),
    ];
    assert_eq!(archived_ordinals(&rows), vec![1, 2, 3]);
}
