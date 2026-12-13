use super::*;

/// Released words leave the table and the text; the words still held keep their ids through a compaction.
#[test]
fn the_word_table_keeps_held_words_through_compaction() {
    let mut words = Words::default();
    let ids: Vec<u32> = (0..20_000).map(|n| words.acquire(&format!("token_{n:06}"))).collect();
    assert_eq!(words.acquire("token_000007"), ids[7], "a held word is found, not added");
    for (n, id) in ids.iter().enumerate().filter(|(n, _)| n % 4 != 0) {
        words.release(*id);
        if n == 7 {
            words.release(*id);
        }
    }
    assert!(words.text.len() <= 20_000 * 12 / 2, "compacted: {} bytes", words.text.len());
    for (n, id) in ids.iter().enumerate() {
        let held = n % 4 == 0;
        assert_eq!(words.id_of(&format!("token_{n:06}")), held.then_some(*id));
        assert_eq!(words.word(*id), if held { format!("token_{n:06}") } else { String::new() });
    }
    let again = words.acquire("fresh");
    assert!(ids.contains(&again), "a freed id is reused");
    assert_eq!((words.word(again), words.id_of("fresh")), ("fresh", Some(again)));
}
