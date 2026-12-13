use super::SaveRisk;

#[test]
fn clearing_the_outbox_does_not_cover_retained_records() {
    let mut risk = SaveRisk::default();
    risk.retained.insert(5);
    // The outbox can be discarded on handoff failure. Neither that nor an unrelated ack covers record 5.
    risk.acked(&[]);
    risk.acked(&[(6, 10)]);
    assert!(risk.outstanding());
    risk.acked(&[(5, 11)]);
    assert!(!risk.outstanding());
}
