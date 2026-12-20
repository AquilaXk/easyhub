//! The purge writer's step bound, counted on the real writer.
#![allow(clippy::disallowed_types, reason = "test-only check of the purge writer")]

use super::*;

/// The session's rows in every table a purge deletes from, its fork edge and catalog row
/// included.
fn rows_of(conn: &Connection, session: &str) -> usize {
    let mut total = 0;
    for entry in PURGE_TABLES {
        let sql = format!("SELECT count(*) FROM {} WHERE session = ?1", entry.table);
        total += conn.query_row(&sql, [session], |r| r.get::<_, i64>(0)).unwrap();
    }
    total += conn.query_row("SELECT count(*) FROM fork_edges WHERE child = ?1", [session], |r| r.get::<_, i64>(0)).unwrap();
    total += conn.query_row("SELECT count(*) FROM sessions WHERE id = ?1", [session], |r| r.get::<_, i64>(0)).unwrap();
    total as usize
}

/// A deleted fork with 499 to 501 index rows (and its edge and catalog row besides): no
/// purge step deletes more than `STEP_ROWS` rows, and the purge ends with none left.
/// The index sizes around `STEP_ROWS`; each is its own test.
const SIZES: [usize; 4] = [STEP_ROWS - 2, STEP_ROWS - 1, STEP_ROWS, STEP_ROWS + 1];

easyhub_rt::replay_chunks!(SIZE_TESTS, #[test] purge_size; [
    a_purge_step_deletes_at_most_step_rows_counting_the_edge_and_catalog_row_00 = 0,
    a_purge_step_deletes_at_most_step_rows_counting_the_edge_and_catalog_row_01 = 1,
    a_purge_step_deletes_at_most_step_rows_counting_the_edge_and_catalog_row_02 = 2,
    a_purge_step_deletes_at_most_step_rows_counting_the_edge_and_catalog_row_03 = 3,
]);

#[test]
fn every_size_has_its_purge_test() {
    easyhub_rt::testing::assert_chunks_registered(SIZE_TESTS, SIZES.len(), 1);
}

/// The purge that starts a rebuild of a fork's rows from its log keeps the fork's edge: its deleted base is at no step a
/// session nothing forks from, so no purge (a running one, or the next start's) takes the base's log while the fork is
/// rebuilt. The purge of a fork that is gone for good takes the edge, and frees the base.
#[test]
fn the_purge_before_a_rebuild_keeps_the_forks_edge_to_its_deleted_base() {
    let dir = tempfile::tempdir().unwrap();
    drop(open_writer(&dir.path().join("store.sqlite"), Some(&runtime_ddl())).unwrap());
    let mut w = Writer::start(&dir.path().join("store.sqlite")).unwrap();
    w.step_rows = 1;
    let row = |id: &str, deleted: u8| {
        format!(
            "INSERT INTO sessions (id, dirty, status, deleted, log_id, newest_file_no, projected_file_no,
                 projected_offset, projected_ordinal, history_rev, row_count, visible_count, activity,
                 closed, archived, id_key, title_fold, id_fold, summary)
             VALUES ('{id}', 0, 'ok', {deleted}, 'l', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, CAST('{id}' AS BLOB), '', '{id}', '{{}}');"
        )
    };
    w.conn.execute_batch(&format!("{}{} INSERT INTO fork_edges (base, child) VALUES ('b', 'c');", row("b", 1), row("c", 0))).unwrap();
    w.conn.execute("INSERT INTO prompt_history (session, ordinal, key, text) VALUES ('c', 1, 'k', 't')", []).unwrap();
    let purgeable = |w: &Writer| w.conn.query_row(PURGEABLE_SQL, [], |r| r.get::<_, String>(0)).optional().unwrap();
    assert_eq!(purgeable(&w), None);
    for step in 0..10 {
        let done = w.purge_rows("c", true).unwrap();
        assert_eq!(purgeable(&w), None, "step {step}: the base of a fork under rebuild was free to purge");
        if done {
            break;
        }
    }
    assert_eq!(rows_of(&w.conn, "c"), 1, "all of the fork's rows are gone but its edge");
    w.conn.execute_batch(&row("c", 1)).unwrap();
    while !w.purge_rows("c", false).unwrap() {}
    assert_eq!((rows_of(&w.conn, "c"), purgeable(&w).as_deref()), (0, Some("b")));
}

fn purge_size(chunk: usize) {
    for indexed in SIZES[easyhub_rt::testing::chunk_range(SIZES.len(), chunk, 1)].iter().copied() {
        let dir = tempfile::tempdir().unwrap();
        // The writer opens only a built index (an empty file is rebuilt from the logs): build the empty one first.
        drop(open_writer(&dir.path().join("store.sqlite"), Some(&runtime_ddl())).unwrap());
        let mut w = Writer::start(&dir.path().join("store.sqlite")).unwrap();
        w.conn
            .execute_batch(
                "INSERT INTO sessions (id, dirty, status, deleted, log_id, newest_file_no, projected_file_no,
                     projected_offset, projected_ordinal, history_rev, row_count, visible_count, activity,
                     closed, archived, id_key, title_fold, id_fold, summary)
                 VALUES ('c', 0, 'ok', 1, '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, x'63', '', 'c', '{}');
                 INSERT INTO fork_edges (base, child) VALUES ('b', 'c');",
            )
            .unwrap();
        // Split over two tables, so steps cross a table boundary.
        for n in 0..indexed {
            let table = if n % 2 == 0 { "prompt_occurrences" } else { "prompt_history" };
            let sql = format!("INSERT INTO {table} (session, ordinal, key, text) VALUES ('c', ?1, ?2, 't')");
            w.conn.execute(&sql, params![n as i64, format!("k{n}")]).unwrap();
        }
        assert_eq!(rows_of(&w.conn, "c"), indexed + 2);
        let (ack, mut done) = oneshot::channel();
        w.purges.push_back(("c".into(), ack));
        let mut steps = 0;
        loop {
            let before = rows_of(&w.conn, "c");
            w.purge_step();
            let deleted = before - rows_of(&w.conn, "c");
            assert!(deleted <= STEP_ROWS, "{indexed} rows: a step deleted {deleted}");
            steps += 1;
            if let Ok(result) = done.try_recv() {
                result.unwrap();
                break;
            }
            assert!(steps < 10, "{indexed} rows: the purge does not end");
        }
        assert_eq!(rows_of(&w.conn, "c"), 0, "{indexed} rows");
        assert!(w.purges.is_empty());
    }
}

#[test]
fn every_purge_statement_is_index_backed_with_no_table_scan() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(INDEX_DDL).unwrap();
    let explain = |sql: &str| -> Vec<String> {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    let check = |label: &str, sql: &str, must_contain: &[&str]| {
        let plan = explain(sql);
        assert!(plan.iter().all(|step| !step.starts_with("SCAN") && !step.contains("TEMP B-TREE")), "{label} must not full-scan or temp-sort: {plan:?}");
        assert!(
            plan.iter().any(|step| step.contains("SEARCH") && must_contain.iter().all(|needle| step.contains(needle))),
            "{label} must seek by {must_contain:?}: {plan:?}"
        );
    };
    for entry in PURGE_TABLES {
        match entry.delete {
            PurgeDelete::SessionOnly(sql) | PurgeDelete::SessionAndOne(sql) => check(entry.table, sql, &["session=?"]),
            PurgeDelete::CompositeTwo { select, delete } => {
                check(&format!("{} select", entry.table), select, &["session=?"]);
                check(&format!("{} delete", entry.table), delete, &["USING PRIMARY KEY", "session=?", "alias=?", "ordinal=?"]);
            }
            PurgeDelete::CompositeThree { select, delete } => {
                check(&format!("{} select", entry.table), select, &["session=?"]);
                let key_needles: &[&str] = match entry.table {
                    "compaction_dropped" => &["USING PRIMARY KEY", "session=?", "kind=?", "id=?", "ordinal=?"],
                    "message_rows" => &["USING PRIMARY KEY", "session=?", "ordinal=?", "idx=?", "ver=?"],
                    other => panic!("unexpected CompositeThree table: {other}"),
                };
                check(&format!("{} delete", entry.table), delete, key_needles);
            }
        }
    }
}

#[test]
fn purge_slice_handles_zero_and_unit_budgets_across_all_delete_shapes() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(INDEX_DDL).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions (id, dirty, status, deleted, log_id, newest_file_no, projected_file_no,
             projected_offset, projected_ordinal, history_rev, row_count, visible_count, activity,
             closed, archived, id_key, title_fold, id_fold, summary)
         VALUES ('t', 0, 'ok', 1, '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, x'74', '', 't', '{}');
         INSERT INTO offload_refs (source, session) VALUES ('s1', 't');
         INSERT INTO offload_known (session, ordinal, rules) VALUES ('t', 1, 1);
         INSERT INTO offload_marks (session, source, boot) VALUES ('t', 's1', 'b1');
         INSERT INTO history_alias (session, alias, ordinal) VALUES ('t', 'a1', 1);
         INSERT INTO compaction_dropped (session, kind, id, ordinal) VALUES ('t', 0, 'd1', 1);
         INSERT INTO message_rows (session, ordinal, idx, ver, file_no, frame_offset, frame_len, iid, counted, real, incoming, place, preview, line, routine, live, superseded_rev)
         VALUES ('t', 1, 0, 1, 0, 0, 10, 'i1', 1, 1, 0, 1, '', '', 'null', 1, NULL);
         INSERT INTO fork_edges (base, child) VALUES ('base', 't');",
    )
    .unwrap();
    assert_eq!(rows_of(&conn, "t"), 8);

    // Budget 0 deletes nothing and reports not done.
    let tx = conn.transaction().unwrap();
    assert!(!purge_slice(&tx, "t", false, 0).unwrap());
    tx.commit().unwrap();
    assert_eq!(rows_of(&conn, "t"), 8);

    // Budget 1 removes exactly one row per slice across all 4 PurgeDelete shapes, fork_edges, and sessions.
    for remaining in (1..=8).rev() {
        let tx = conn.transaction().unwrap();
        let done = purge_slice(&tx, "t", false, 1).unwrap();
        tx.commit().unwrap();
        assert_eq!(rows_of(&conn, "t"), remaining - 1);
        assert_eq!(done, remaining == 1);
    }
}

#[test]
fn purge_slice_respects_budget_across_composite_pk_tables_and_scales_independently_of_other_sessions() {
    let measure = |other_sessions: usize| -> u64 {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(INDEX_DDL).unwrap();
        let tx = conn.transaction().unwrap();
        for s in 0..=other_sessions {
            let sid = if s == 0 { "target".to_owned() } else { format!("other_{s}") };
            tx.execute(
                "INSERT INTO sessions (id, dirty, status, deleted, log_id, newest_file_no, projected_file_no,
                     projected_offset, projected_ordinal, history_rev, row_count, visible_count, activity,
                     closed, archived, id_key, title_fold, id_fold, summary)
                 VALUES (?1, 0, 'ok', 1, '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, CAST(?1 AS BLOB), '', ?1, '{}')",
                [&sid],
            )
            .unwrap();
            for o in 0..40_i64 {
                tx.execute(
                    "INSERT INTO history (session, ordinal, iid, turn, form, model, visible, file_no, frame_offset, frame_len, amend_ordinal, superseded_rev)
                     VALUES (?1, ?2, ?3, NULL, 0, 1, 1, 0, 0, 10, NULL, NULL)",
                    params![&sid, o, format!("i{o}")],
                )
                .unwrap();
                tx.execute("INSERT INTO history_alias (session, alias, ordinal) VALUES (?1, ?2, ?3)", params![&sid, format!("a{o}"), o]).unwrap();
                tx.execute("INSERT INTO compaction_dropped (session, kind, id, ordinal) VALUES (?1, 0, ?2, ?3)", params![&sid, format!("d{o}"), o]).unwrap();
                tx.execute(
                    "INSERT INTO message_rows (session, ordinal, idx, ver, file_no, frame_offset, frame_len, iid, counted, real, incoming, place, preview, line, routine, live, superseded_rev)
                     VALUES (?1, ?2, 0, ?2, 0, 0, 10, ?3, 1, 1, 0, 1, '', '', 'null', 1, NULL)",
                    params![&sid, o, format!("i{o}")],
                )
                .unwrap();
                tx.execute("INSERT INTO offload_refs (source, session) VALUES (?1, ?2)", params![format!("src_{o}"), &sid]).unwrap();
            }
        }
        tx.commit().unwrap();

        // Purge `target` in small slices of 25 rows while counting SQLite VM steps via `counted`.
        let lineage = [LineageLevel { session: "target".into(), end: None }];
        crate::read_count::take_steps("target");
        let mut slices = 0;
        loop {
            let before = rows_of(&conn, "target");
            let done = counted(&conn, &lineage, |c| {
                let tx = c.unchecked_transaction().unwrap();
                let done = purge_slice(&tx, "target", false, 25).unwrap();
                tx.commit().unwrap();
                done
            });
            let deleted = before - rows_of(&conn, "target");
            assert!(deleted <= 25, "slice deleted {deleted} > budget 25");
            slices += 1;
            if done {
                break;
            }
            assert!(slices < 30, "purge did not converge");
        }
        assert_eq!(rows_of(&conn, "target"), 0);
        // Verify other sessions' rows were untouched.
        if other_sessions > 0 {
            assert_eq!(rows_of(&conn, "other_1"), 40 * 5 + 1);
        }
        crate::read_count::take_steps("target")
    };

    let small_steps = measure(5);
    let large_steps = measure(150);
    let ratio = large_steps as f64 / small_steps.max(1) as f64;
    assert!(
        ratio < 1.5,
        "purge_slice scaled with unrelated sessions' rows: 5 others={} steps, 150 others={} steps (ratio={ratio:.2}x)",
        small_steps,
        large_steps
    );
}

#[test]
fn purge_slice_folds_forget_keys_into_final_commit_only_when_dropping_edge() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    drop(open_writer(&db, Some(&runtime_ddl())).unwrap());
    let mut w = Writer::start(&db).unwrap();
    let insert_session = |conn: &Connection, id: &str| {
        conn.execute(
            "INSERT INTO sessions (id, dirty, status, deleted, log_id, newest_file_no, projected_file_no,
                 projected_offset, projected_ordinal, history_rev, row_count, visible_count, activity,
                 closed, archived, id_key, title_fold, id_fold, summary)
             VALUES (?1, 0, 'ok', 1, '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, CAST(?1 AS BLOB), '', ?1, '{}')",
            [id],
        )
        .unwrap();
        for key in [hole_key(id), mark_key(id), rebuild_key(id)] {
            conn.execute("INSERT INTO meta (key, value) VALUES (?1, '1')", [key]).unwrap();
        }
    };
    let meta_count = |conn: &Connection, id: &str| -> i64 {
        conn.query_row("SELECT count(*) FROM meta WHERE key IN (?1, ?2, ?3)", [hole_key(id), mark_key(id), rebuild_key(id)], |r| r.get(0)).unwrap()
    };

    // Case 1: `keep_edge = true` (rebuild purge) preserves hole/mark/rebuild keys in `meta`.
    insert_session(&w.conn, "keep_me");
    assert!(w.purge_rows("keep_me", true).unwrap());
    assert_eq!(meta_count(&w.conn, "keep_me"), 3, "keep_edge=true must preserve meta debt/mark keys");

    // Case 2: `keep_edge = false` (`boot_purge` / final purge) folds `forget_keys` into the same single commit.
    insert_session(&w.conn, "drop_me");
    let commits = Arc::new(AtomicUsize::new(0));
    let hook_counter = commits.clone();
    w.conn
        .commit_hook(Some(move || {
            hook_counter.fetch_add(1, Ordering::Relaxed);
            false
        }))
        .unwrap();
    assert!(w.purge_rows("drop_me", false).unwrap());
    w.conn.commit_hook(None::<fn() -> bool>).unwrap();
    assert_eq!(meta_count(&w.conn, "drop_me"), 0, "keep_edge=false must forget meta keys atomically");
    assert_eq!(commits.load(Ordering::Relaxed), 1, "purge_rows + forget_keys must commit in a single transaction");
}
