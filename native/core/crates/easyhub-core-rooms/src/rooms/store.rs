//! The room records in `state/core.sqlite` (`rooms(room_id, doc)`), one row per room.
//!
//! `Rooms` saves the whole document under its single writer, so a save is a diff against the
//! stored rows applied in one transaction: changed rooms are upserted, vanished ones deleted.

use std::collections::HashMap;

use async_trait::async_trait;
use easyhub_store::state::CoreState;

use super::RoomError;
use super::records::{RoomDoc, RoomRecord, RoomStore};

pub struct StateRoomStore {
    state: CoreState,
}

impl StateRoomStore {
    pub fn new(state: CoreState) -> Self {
        Self { state }
    }
}

fn port(error: impl std::fmt::Display) -> RoomError {
    RoomError::Port(format!("room records: {error}"))
}

#[async_trait]
impl RoomStore for StateRoomStore {
    async fn load(&self) -> Result<RoomDoc, RoomError> {
        let mut doc = RoomDoc::new();
        for (id, text) in self.state.rooms().await.map_err(port)? {
            // A record that does not read is kept aside (`corrupt:rooms:<id>` in the state's `meta`) and the other rooms load: one
            // bad room does not take the room list down, as it did not take down Node's whole file there.
            match serde_json::from_str::<RoomRecord>(&text) {
                Ok(record) => {
                    doc.insert(id, record);
                }
                Err(e) => {
                    easyhub_rt::node_stderr!("[state] room {id} is damaged ({e}); kept as meta corrupt:rooms:{id}");
                    self.state.set_aside_room(&id, &text).await.map_err(port)?;
                }
            }
        }
        Ok(doc)
    }

    async fn save(&self, doc: &RoomDoc) -> Result<(), RoomError> {
        let desired: HashMap<String, String> =
            doc.iter().map(|(id, record)| Ok((id.clone(), serde_json::to_string(record).map_err(port)?))).collect::<Result<_, RoomError>>()?;
        self.state
            .write(move |tx| {
                let stored: HashMap<String, String> = tx.rooms()?.into_iter().collect();
                for (id, text) in &desired {
                    if stored.get(id) != Some(text) {
                        tx.put_room(id, text)?;
                    }
                }
                for id in stored.keys() {
                    if !desired.contains_key(id) {
                        tx.delete_room(id)?;
                    }
                }
                Ok(())
            })
            .await
            .map_err(port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rooms::config::RoomConfigInput;
    use crate::rooms::records::Rooms;

    #[tokio::test]
    async fn rooms_survive_a_reopen_and_removals_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let t = easyhub_rt::testing::tokens();
        let (state, _) = CoreState::open(t.sqlite_writer_thread, t.interactive_io, &path).unwrap();
        let rooms = Rooms::new(StateRoomStore::new(state.clone()));
        let input = RoomConfigInput { name: "Plan".into(), members: vec!["lead".into(), "bench".into()], ..Default::default() };
        rooms.create(&input, "room01", 5).await.unwrap();
        rooms.create(&input, "room02", 6).await.unwrap();
        rooms.remove("room01").await.unwrap();

        let again = Rooms::new(StateRoomStore::new(state));
        let ids: Vec<String> = again.list().await.unwrap().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["room02"]);
    }

    #[tokio::test]
    async fn a_room_record_that_does_not_read_is_set_aside_and_the_other_rooms_load() {
        let dir = tempfile::tempdir().unwrap();
        let t = easyhub_rt::testing::tokens();
        let (state, _) = CoreState::open(t.sqlite_writer_thread, t.interactive_io, &dir.path().join("core.sqlite")).unwrap();
        let rooms = Rooms::new(StateRoomStore::new(state.clone()));
        let input = RoomConfigInput { name: "Plan".into(), members: vec!["lead".into(), "bench".into()], ..Default::default() };
        rooms.create(&input, "room02", 6).await.unwrap();
        state.write(|tx| tx.put_room("room01", "{broken")).await.unwrap();

        let again = Rooms::new(StateRoomStore::new(state.clone()));
        let ids: Vec<String> = again.list().await.unwrap().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["room02"], "the unreadable record does not take the list down");
        assert_eq!(state.meta("corrupt:rooms:room01").await.unwrap().as_deref(), Some("{broken"), "it is kept, as it was");
        assert_eq!(state.room("room01").await.unwrap(), None, "and no longer in the table, so a save does not delete the kept copy");
    }

    #[tokio::test]
    async fn save_diffs_many_rooms_atomically_via_hashmap_for_inserts_updates_deletes_and_noops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let t = easyhub_rt::testing::tokens();
        let (state, _) = CoreState::open(t.sqlite_writer_thread, t.interactive_io, &path).unwrap();
        let store = StateRoomStore::new(state.clone());

        let make_record = |id: &str, name: &str| -> RoomRecord {
            let config = crate::rooms::config::normalize_room_config(&RoomConfigInput {
                name: name.into(),
                members: vec!["lead".into(), "bench".into()],
                ..Default::default()
            })
            .unwrap();
            RoomRecord {
                id: id.into(),
                config,
                created_at: 1,
                cursors: HashMap::new(),
                seen: HashMap::new(),
                last_speaker: None,
                last_at: None,
                last_preview: None,
                running: None,
                interrupted_at: None,
                interrupted_rounds: Vec::new(),
                owed: None,
                submissions: Vec::new(),
            }
        };

        let mut doc = RoomDoc::new();
        for i in 0..80_usize {
            let id = format!("room_{i:03}");
            doc.insert(id.clone(), make_record(&id, &format!("Initial {i}")));
        }
        store.save(&doc).await.unwrap();
        assert_eq!(state.rooms().await.unwrap().len(), 80);

        // No-op save keeps everything intact and appends zero WAL frames.
        let wal = dir.path().join("core.sqlite-wal");
        #[allow(clippy::disallowed_methods, reason = "test inspects WAL size on no-op vs delta room save")]
        let wal_len = || std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        let wal_before_noop = wal_len();
        store.save(&doc).await.unwrap();
        assert_eq!(wal_len(), wal_before_noop, "no-op room save must not write any WAL frames");
        assert_eq!(state.rooms().await.unwrap().len(), 80);

        // Delta save: update 2, add 3, delete 4.
        doc.insert("room_005".into(), make_record("room_005", "Renamed 5"));
        doc.insert("room_042".into(), make_record("room_042", "Renamed 42"));
        for i in 80..83_usize {
            let id = format!("room_{i:03}");
            doc.insert(id.clone(), make_record(&id, &format!("Added {i}")));
        }
        for gone in ["room_000", "room_010", "room_020", "room_079"] {
            doc.remove(gone);
        }
        store.save(&doc).await.unwrap();
        assert!(wal_len() > wal_before_noop, "delta room save must write WAL frames");

        let reloaded = store.load().await.unwrap();
        assert_eq!(reloaded.len(), 79);
        assert_eq!(reloaded["room_005"].config.name, "Renamed 5");
        assert_eq!(reloaded["room_042"].config.name, "Renamed 42");
        assert_eq!(reloaded["room_082"].config.name, "Added 82");
        for gone in ["room_000", "room_010", "room_020", "room_079"] {
            assert!(!reloaded.contains_key(gone), "{gone} must be deleted");
        }

        // Empty doc deletes all remaining rooms.
        store.save(&RoomDoc::new()).await.unwrap();
        assert!(state.rooms().await.unwrap().is_empty());
        state.close();
    }
}
