use super::*;
impl Writer {
    /// One transaction of the repairs' work: the best-ranked piece (a requested session's and what it needs first, then a
    /// worker candidate's, then the rest of a rebuild; oldest first among equals), one step of it. A piece that is not
    /// done goes back where it was. A failure is answered to that piece's sender alone: the others stay queued.
    pub(in crate::sqlite) fn repair_step(&mut self) {
        let at = match self.ranks.get() {
            Some(ranks) => (0..self.repairs.len()).min_by_key(|&at| ranks.of(self.repairs[at].0.session())).unwrap_or(0),
            None => 0,
        };
        let Some((work, ack)) = self.repairs.remove(at) else { return };
        match work {
            RepairWork::Purge { session, started } => self.replay_purge(session, started, ack, at),
            RepairWork::Replay(replay) if replay.whole() => self.replay_whole(replay, ack, at),
            RepairWork::Replay(replay) => self.replay_part(replay, ack, at),
            RepairWork::Finish(finish) => self.replay_finish(finish, ack, at),
            RepairWork::Forget { session } => {
                let _ = ack.send(clear_debt(&self.conn, &session).map_err(|e| DbError::Write(e.to_string())));
            }
        }
    }

    /// A piece of work not done yet, back where it was taken from.
    pub(in crate::sqlite) fn requeue(&mut self, at: usize, work: RepairWork, ack: mpsc::Sender<Result<(), DbError>>) {
        self.repairs.insert(at.min(self.repairs.len()), (work, ack));
    }

    /// One transaction of a commit trace a test reads ([`reconcile_seam::commits`]).
    #[cfg(test)]
    pub(in crate::sqlite) fn trace(&self, kind: &'static str, session: &str, rows: usize) {
        if let Some(data) = &self.seam {
            reconcile_seam::committed(data, kind, session, rows);
        }
    }

    /// One slice of [`RepairWork::Purge`]. The first records the hole before any row goes, in the same transaction, and
    /// keeps the row a listing may have answered.
    pub(in crate::sqlite) fn replay_purge(&mut self, session: String, started: bool, ack: mpsc::Sender<Result<(), DbError>>, at: usize) {
        let step_rows = self.step_rows;
        let step = (|| -> rusqlite::Result<(bool, Option<Option<StoredRow>>)> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            #[cfg(test)]
            if let Some(data) = &self.seam {
                reconcile_seam::wait_in_slice(data, &session);
            }
            let mut replaced = None;
            if !started {
                tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, '1') ON CONFLICT(key) DO NOTHING")?.execute([hole_key(&session)])?;
                replaced = Some(stored_row(&tx, &session)?);
            }
            let done = purge_slice(&tx, &session, true, step_rows)?;
            tx.commit()?;
            Ok((done, replaced))
        })();
        match step {
            Ok((done, replaced)) => {
                #[cfg(test)]
                self.trace("purge", &session, step_rows);
                if let Some(replaced) = replaced {
                    self.replaced.insert(session.clone(), replaced);
                }
                if done {
                    let _ = ack.send(Ok(()));
                } else {
                    self.requeue(at, RepairWork::Purge { session, started: true }, ack);
                }
            }
            Err(e) => {
                let _ = ack.send(Err(DbError::Write(e.to_string())));
            }
        }
    }

    /// One transaction of sessions read whole: `first`, then each whole session queued behind it while it fits what is
    /// left of the budget. Each is a savepoint; one that fails is undone and answered with its own failure. A session that
    /// does not fit an empty transaction is not committed at all here: it goes on part by part ([`Self::replay_part`]).
    pub(in crate::sqlite) fn replay_whole(&mut self, first: Box<Replay>, ack: mpsc::Sender<Result<(), DbError>>, at: usize) {
        let watch = self.sink.get().is_some();
        let archive = bound_archive(&self.archive);
        let mut applied: Vec<(String, RepairAck)> = Vec::new();
        let mut refused: Vec<(RepairAck, String)> = Vec::new();
        // What goes back to the queue, in its order: a session that waits for the next transaction, or goes on in parts.
        let mut back: Vec<(Box<Replay>, RepairAck)> = Vec::new();
        let mut edges: Vec<RowEdge> = Vec::new();
        let mut told = 0usize;
        let mut budget = Budget::new(self.append_rows);
        let (conn, queue, labels, sink) = (&mut self.conn, &mut self.repairs, &self.labels, &self.sink);
        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut next = Some((first, ack));
            while let Some((mut replay, ack)) = next.take() {
                let finish = replay.finish.take().expect("a whole session carries its row");
                tx.execute_batch("SAVEPOINT whole")?;
                let mut changed = Vec::new();
                let mut left = budget;
                let env = WholeEnv { labels, watch, archive: archive.as_deref() };
                let fits = whole_on(&tx, &replay, &finish, env, &mut changed, &mut left);
                replay.finish = Some(finish);
                match fits {
                    Ok(true) => {
                        tx.execute_batch("RELEASE whole")?;
                        budget = left;
                        edges.extend(changed);
                        applied.push((replay.session.clone(), ack));
                    }
                    Ok(false) => {
                        tx.execute_batch("ROLLBACK TO whole; RELEASE whole")?;
                        // Larger than a whole transaction: from here it is applied in parts.
                        replay.split = budget.fresh();
                        back.push((replay, ack));
                        break;
                    }
                    Err(e) => {
                        tx.execute_batch("ROLLBACK TO whole; RELEASE whole")?;
                        refused.push((ack, format!("{}: {e}", replay.session)));
                    }
                }
                // The next whole session queued, while room is left for the smallest.
                if budget.rows > ROW_ROOM
                    && let Some(at) = queue.iter().position(|(work, _)| matches!(work, RepairWork::Replay(replay) if replay.whole()))
                    && let Some((RepairWork::Replay(replay), ack)) = queue.remove(at)
                {
                    next = Some((replay, ack));
                }
            }
            if let Some(sink) = sink.get().filter(|_| !edges.is_empty()) {
                sink.writing(edges.len());
                told = edges.len();
            }
            tx.commit()
        })();
        for (replay, ack) in back.into_iter().rev() {
            self.requeue(at, RepairWork::Replay(replay), ack);
        }
        for (ack, why) in refused {
            let _ = ack.send(Err(DbError::Write(why)));
        }
        match result {
            Ok(()) => {
                #[cfg(test)]
                self.trace("whole", applied.first().map_or("", |(session, _)| session.as_str()), budget.used());
                if let Some(sink) = self.sink.get() {
                    for edge in edges {
                        sink.written(edge);
                    }
                }
                // A fork of one of these may now have a view to finish.
                self.views |= !applied.is_empty();
                for (_, ack) in applied {
                    let _ = ack.send(Ok(()));
                }
            }
            Err(e) => {
                if told > 0
                    && let Some(sink) = self.sink.get()
                {
                    sink.dropped(told);
                }
                // The transaction's own failure is that of the sessions it held, and of no other: what is queued stays so.
                for (_, ack) in applied {
                    let _ = ack.send(Err(DbError::Write(e.to_string())));
                }
            }
        }
    }

    /// One transaction of a session applied in parts: with the first, its hole (a session a rebuild owes is rebuilt from
    /// its log by any start that finds it between here and its complete row) and its row, dirty; then frames while the
    /// budget has room. With the last frame in, its folded row is the next piece of work.
    pub(in crate::sqlite) fn replay_part(&mut self, mut replay: Box<Replay>, ack: mpsc::Sender<Result<(), DbError>>, at: usize) {
        let archive = bound_archive(&self.archive);
        let mut budget = Budget::new(self.append_rows);
        let (mut next, mut part) = (replay.next, replay.part);
        let (conn, labels) = (&mut self.conn, &self.labels);
        #[cfg(test)]
        let seam = &self.seam;
        let step = (|| -> rusqlite::Result<(bool, Option<Option<StoredRow>>)> {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            #[cfg(test)]
            if let Some(data) = seam {
                reconcile_seam::wait_in_slice(data, &replay.session);
            }
            if !replay.partial {
                budget.reserve(1);
                tx.prepare_cached("INSERT OR IGNORE INTO meta (key, value) SELECT ?1, '' WHERE EXISTS (SELECT 1 FROM meta WHERE key = ?2)")?
                    .execute([hole_key(&replay.session), rebuild_key(&replay.session)])?;
            }
            let mut before = None;
            if let Some(start) = &replay.start {
                budget.reserve(1);
                before = Some(stored_row(&tx, &replay.session)?);
                upsert(&tx, start, DirtyMark::Set, labels, archive.as_deref())?;
            }
            let done = apply_frames(&tx, &replay.frames_session, &replay.frames, &mut next, &mut part, &mut budget)?;
            tx.commit()?;
            Ok((done, before))
        })();
        match step {
            Ok((done, before)) => {
                #[cfg(test)]
                self.trace("part", &replay.session, budget.used());
                if let Some(before) = before {
                    self.replaced.entry(replay.session.clone()).or_insert(before);
                }
                (replay.partial, replay.start, replay.next, replay.part) = (true, None, next, part);
                match (done, replay.finish.take()) {
                    (false, finish) => {
                        replay.finish = finish;
                        self.requeue(at, RepairWork::Replay(replay), ack);
                    }
                    (true, Some(finish)) => self.requeue(at, RepairWork::Finish(Box::new(finish)), ack),
                    (true, None) => {
                        let _ = ack.send(Ok(()));
                    }
                }
            }
            Err(e) => {
                let _ = ack.send(Err(DbError::Write(format!("{}: {e}", replay.session))));
            }
        }
    }

    /// One transaction of a session's folded row. The row, its damage and the end of its debt (hole, rebuild, and with a
    /// clean row its mark) are one transaction: the session stops being one a start repairs exactly when its complete
    /// projection is readable. A fork whose row waits for its view has that view computed first, a step a dispatch, its
    /// debt kept meanwhile; a view no step can compute fails the repair, with the debt left for the next start.
    pub(in crate::sqlite) fn replay_finish(&mut self, mut finish: Box<Finish>, ack: mpsc::Sender<Result<(), DbError>>, at: usize) {
        if finish.viewing {
            self.view_step();
            if !self.waiting.contains_key(&finish.session) {
                finish.viewing = false;
            } else if !self.views {
                self.waiting.remove(&finish.session);
                self.finish_unviewed(&finish, ack);
                return;
            }
            self.requeue(at, RepairWork::Finish(finish), ack);
            return;
        }
        let archive = bound_archive(&self.archive);
        let session = finish.session.as_str();
        let before = self.replaced.get(session).cloned();
        let (conn, labels, sink) = (&mut self.conn, &self.labels, &self.sink);
        // `Ok(None)`: the row waits for its view.
        let step = (|| -> rusqlite::Result<Option<bool>> {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            // A listing may have answered the row from before the repair: the sink is told of the change, as of any other
            // row write. A session of the withheld set is told by its release, from the blank row.
            let watch = finish.recovery && sink.get().is_some() && !withheld::is_withheld_in(&tx, session)?;
            let (written, edge) = upsert_edge(&tx, &finish.head, finish.dirty, labels, watch, archive.as_deref())?;
            if written == 0 && finish.recovery {
                return Ok(None);
            }
            // The row left after a purge is told whatever it equals: a list read after the purge saw no row of the session.
            let edge = match before {
                Some(before) if watch && written > 0 => stored_row(&tx, session)?.map(|after| RowEdge { id: session.to_owned(), before, after }),
                _ => edge,
            };
            if let Some(damage) = &finish.damage {
                set_status_on(&tx, session, SessionStatus::Damaged, Some(damage))?;
            }
            clear_debt(&tx, session)?;
            if finish.dirty == DirtyMark::Clear {
                tx.prepare_cached("DELETE FROM meta WHERE key = ?1")?.execute([mark_key(session)])?;
            }
            commit_told(sink, tx, edge)?;
            Ok(Some(written > 0))
        })();
        match step {
            Ok(Some(_)) => {
                #[cfg(test)]
                self.trace("finish", session, ROW_ROOM);
                self.replaced.remove(session);
                // A fork whose base gained rows may now have a view to finish.
                self.views = true;
                let truncated = if finish.replaced { truncate_wal(&self.conn).map_err(DbError::Write) } else { Ok(()) };
                let _ = ack.send(truncated);
            }
            Ok(None) => {
                let runnable = (|| -> rusqlite::Result<bool> {
                    let tx = self.conn.transaction()?;
                    crate::message_index::view_runnable(&tx, session)
                })();
                match runnable {
                    Ok(true) => {
                        self.seq += 1;
                        self.waiting.insert(session.to_owned(), (Arc::new(finish.head.clone()), self.seq));
                        self.views = true;
                        finish.viewing = true;
                        self.requeue(at, RepairWork::Finish(finish), ack);
                    }
                    Ok(false) => self.finish_unviewed(&finish, ack),
                    Err(e) => {
                        self.replaced.remove(session);
                        let _ = ack.send(Err(DbError::Write(format!("{session}: {e}"))));
                    }
                }
            }
            Err(e) => {
                self.replaced.remove(session);
                let _ = ack.send(Err(DbError::Write(format!("{session}: {e}"))));
            }
        }
    }

    /// The end of a fork's repair whose view no step can compute. A fork is repaired after its base, so the base is
    /// settled here and its rows stop short of the fork point for good, as those of a base damaged below it do: that is
    /// the base's state, recorded on the base, and no failure of the fork's own projection. The fork keeps the row its
    /// own frames gave it, as a reconcile always left such a fork, with its damage; its hole and its rebuild debt go,
    /// every frame of its own log being in. Its row stays marked, so the next start tries the view again.
    pub(in crate::sqlite) fn finish_unviewed(&mut self, finish: &Finish, ack: mpsc::Sender<Result<(), DbError>>) {
        let session = finish.session.as_str();
        self.replaced.remove(session);
        let step = (|| -> rusqlite::Result<()> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some(damage) = &finish.damage {
                set_status_on(&tx, session, SessionStatus::Damaged, Some(damage))?;
            }
            clear_debt(&tx, session)?;
            tx.commit()
        })();
        #[cfg(test)]
        if step.is_ok() {
            self.trace("finish", session, ROW_ROOM);
        }
        let _ = ack.send(step.map_err(|e| DbError::Write(format!("{session}: {e}"))));
    }

    /// The rows of `rewrite`'s session rebuilt from its log before the store serves: the boot's own step, on the
    /// connection no writer thread runs yet, so it has no queue to give way to and applies its transactions in a row.
    /// The serving store rebuilds a session's rows as [`RepairWork`], a transaction a dispatch.
    pub(in crate::sqlite) fn reproject_before_serving(&mut self, rewrite: &Rewritten) -> Result<(), String> {
        let Rewritten { data, session, dirty } = rewrite;
        let (data, session, dirty) = (data.as_path(), session.as_str(), *dirty);
        let labels = self.labels.clone();
        let rows = (|| -> Result<(), String> {
            self.conn.execute("INSERT INTO meta (key, value) VALUES (?1, '1') ON CONFLICT(key) DO NOTHING", [hole_key(session)]).map_err(|e| e.to_string())?;
            // The fork edge stays: a fork under rebuild still reads its base, which no purge may take meanwhile.
            while !self.purge_rows(session, true).map_err(|e| e.to_string())? {}
            let dir = data.join("sessions").join(session);
            let mut fold = None;
            let damage = project_session(&mut self.conn, &dir, &crate::blobs::BlobStore::new(data), &mut fold, None)?
                .err()
                .map(|(error, at)| damage_text(&dir, at, &error));
            let head = fold.as_ref().map_or_else(|| unreadable_head(session), CatalogHead::of);
            let archive = bound_archive(&self.archive);
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            upsert(&tx, &head, dirty, &labels, archive.as_deref()).map_err(|e| e.to_string())?;
            if let Some(damage) = damage {
                set_status_on(&tx, session, SessionStatus::Damaged, Some(&damage)).map_err(|e| e.to_string())?;
            }
            // The rows are the log's again, whatever projection of it was missed before: only here, with the complete row,
            // does the session stop being one a start has to repair ([`owed_repairs`]).
            clear_debt(&tx, session).map_err(|e| e.to_string())?;
            if dirty == DirtyMark::Clear {
                tx.execute("DELETE FROM meta WHERE key = ?1", [mark_key(session)]).map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })();
        // A fork view over these rows settles in the maintenance steps.
        self.views = true;
        rows.and_then(|()| truncate_wal(&self.conn))
    }

    /// One bounded step of purging `session`'s index rows ([`purge_slice`]), in a transaction of its own.
    pub(in crate::sqlite) fn purge_rows(&mut self, session: &str, keep_edge: bool) -> rusqlite::Result<bool> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let done = purge_slice(&tx, session, keep_edge, self.step_rows)?;
        tx.commit()?;
        Ok(done)
    }

    pub(in crate::sqlite) fn boot_purge(&mut self, lane: &InLane<MaintenanceIo>, data: &Path, incomplete: &[String]) -> Result<(), DbError> {
        let mut purged = false;
        for session in incomplete {
            while !self.purge_rows(session, false)? {}
            purged = true;
        }
        // A fork's edge is in the index only once its first frame is: while a session's projection is owed (a repair, a rebuild
        // cut off), a missing edge is no proof that no fork reads a deleted session's log, so nothing is purged.
        if owed_repairs(&self.conn)?.is_empty() {
            loop {
                let next = self.conn.prepare_cached(PURGEABLE_SQL)?.query_row([], |r| r.get::<_, String>(0)).optional()?;
                let Some(session) = next else { break };
                remove_session_dir(lane, &data.join("sessions").join(&session))?;
                while !self.purge_rows(&session, false)? {}
                purged = true;
            }
        }
        if purged {
            let _ = incremental_vacuum(&self.conn, INCREMENTAL_VACUUM_PAGES);
        }
        Ok(())
    }

    /// One bounded step of the oldest purge (`purge_rows`).
    pub(in crate::sqlite) fn purge_step(&mut self) {
        let Some((session, _)) = self.purges.front() else { return };
        let session = session.clone();
        let step = self.purge_rows(&session, false);
        match step {
            Ok(false) => {}
            Ok(true) => {
                let (_session, ack) = self.purges.pop_front().expect("front");
                let _ = incremental_vacuum(&self.conn, INCREMENTAL_VACUUM_PAGES);
                let _ = ack.send(Ok(()));
            }
            Err(e) => {
                let (_, ack) = self.purges.pop_front().expect("front");
                let _ = ack.send(Err(DbError::Write(e.to_string())));
            }
        }
    }

    /// One bounded step of the pending fork views; a finished view rebuilds its row.
    pub(in crate::sqlite) fn view_step(&mut self) {
        let step = (|| -> rusqlite::Result<crate::message_index::Step> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let step = crate::message_index::view_step(&tx, self.step_rows)?;
            if let crate::message_index::Step::Done(session) = &step
                && !self.waiting.contains_key(session)
            {
                // The head was lost with a restart: the reconcile re-derives the row.
                tx.prepare_cached("UPDATE sessions SET dirty = 1 WHERE id = ?1")?.execute([session])?;
            }
            tx.commit()?;
            Ok(step)
        })();
        match step {
            Ok(crate::message_index::Step::Progress) => {}
            Ok(crate::message_index::Step::Done(session)) => {
                if let Some((head, seq)) = self.waiting.remove(&session) {
                    // A newer head queued meanwhile wins. The head keeps its arrival order, so a projection of the session
                    // queued after it (whose head is newer) still replaces it, and does not hold its row back.
                    self.upserts.entry(session).or_insert_with(|| (head, DirtyMark::Keep, Vec::new(), seq));
                }
            }
            // Idle, or failed: new work re-arms it.
            Ok(crate::message_index::Step::Idle) => {
                self.views = false;
                // No view can be advanced: a retirement whose row waits for one is not completed in this process. It is
                // refused now, its mark left.
                self.refuse_waiting_retirements("cannot be computed before the next start");
            }
            // View work stops until new work re-arms it, and no retirement is left waiting on it: each is refused, its
            // mark left, so its unload ends and the session can be opened again.
            Err(e) => {
                self.views = false;
                self.refuse_waiting_retirements(&format!("failed to be computed ({e})"));
            }
        }
    }

    /// Refuses every retirement whose row waits for a fork view, with what became of that view.
    pub(in crate::sqlite) fn refuse_waiting_retirements(&mut self, fate: &str) {
        let stuck: Vec<String> = self.retires.keys().filter(|id| !self.upserts.contains_key(*id) && self.waiting.contains_key(*id)).cloned().collect();
        for session in stuck {
            let retiring = self.retires.remove(&session).expect("listed");
            let why = format!("{session}: its row waits for a fork view that {fate}");
            let _ = retiring.ack.send(Err(DbError::Write(why)));
        }
    }
}
