use super::anchor_iids;
use crate::session::transcript::transcript_rows::Ids;

/// Every id a record's rows show names the record back: `Ids` numbers a live record's later rows from its 128-bit id, and
/// another record's by `<iid>:<n>`.
#[test]
fn a_rows_id_names_its_records_iid() {
    for iid in ["itm_00000000000000000000000000000fff", "itm_ffffffffffffffffffffffffffffffff", "hist_ab12"] {
        let mut ids = Ids::new(iid);
        for part in 1..=40 {
            let shown = ids.next();
            assert!(anchor_iids(&shown).iter().any(|candidate| candidate == iid), "{iid} row {part} shows {shown}");
        }
    }
    assert!(anchor_iids("itm_0000000000000000000000000000000a:model:12").contains(&"itm_0000000000000000000000000000000a".to_owned()));
}
