//! Parallel text search readers, delivery window and per-file turns.

use super::*;

/// Opens a file for its search on any thread a search reads on ([`Parallel`]).
pub(super) type SharedOpener = Arc<dyn Fn(&Path) -> io::Result<Box<dyn Read + Send>> + Send + Sync>;

/// The files a content search reads on its stream's thread alone before it reads on several ([`Parallel`]): one file,
/// or a small tree, is searched as before, with no thread started for it.
pub(super) const PARALLEL_AFTER: usize = 32;

/// The entries a parallel search's walk runs ahead of its delivery ([`Window`]).
pub(super) const WINDOW: usize = 128;

/// How often a parallel search whose next file has no reader looks for a place to read it in ([`deliver`]).
pub(super) const REGROW: Duration = Duration::from_millis(25);

pub(super) struct Parallel {
    pub(super) open: SharedOpener,
    pub(super) ticket: Arc<Ticket>,
    /// The count-jobs probe of an item queued ([`probe::found`]).
    pub(super) found: Found,
}

pub(super) type Found = Arc<dyn Fn() + Send + Sync>;

impl Parallel {
    /// Takes the places for readers (none, when none is free), hands the walk to the stream's thread with `first` as the
    /// window's first file, and then starts the readers; `None`: the search stays on its own thread, no reader started
    /// (a mount point below the root, the volume's refusal, or the stream stopped).
    pub(super) fn start<M: Matcher + Clone + Send + 'static>(
        self,
        first: AbsPath,
        matcher: &M,
        searcher: &Searcher,
        link: &IoLink,
        out: &Out<SearchMatch>,
        how: How,
    ) -> Option<Readers<M>> {
        let Parallel { open, ticket, found } = self;
        let producers = locked(&ticket.owner).clone()?;
        // With no place free the stream's thread reads the files itself ([`walk_into`]), which spares each read the
        // handoff to the thread making the calls, and its scan delivers them; readers start as places free up.
        let ids = producers.read_places(&ticket, usize::MAX);
        let window = Arc::new(Window::default());
        window.lock().slots.push_back(Slot::new(Entry::File(first)));
        let crew: Arc<dyn Crew> = window.clone();
        // A place not started is given back as its end drops.
        let ends: Vec<ReaderEnd> = ids.into_iter().map(|id| ReaderEnd::new(&ticket, &crew, id)).collect();
        let reader = Reader {
            matcher: matcher.clone(),
            searcher: searcher.clone(),
            open,
            window: window.clone(),
            ctl: out.ctl.clone(),
            how,
            found,
            #[cfg(test)]
            root: ticket.root.clone(),
        };
        let readers = Readers { reader, ticket, crowded: producers.crowded.clone() };
        out.ctl.parallel.store(true, Ordering::SeqCst);
        // A stream that took its end just before the flag was set let go of nothing ([`Streamed::next`]): it set the
        // stop first, so no walk is handed over to it.
        if out.ctl.stopped() {
            return None;
        }
        let handed = match link.ask(&out.ctl, Ask::Parallel(window.clone(), Box::new(readers.reader.clone()))) {
            Some((Answer::Parallel(handed), _)) => Some(handed),
            _ => None,
        };
        if handed != Some(true) {
            // A stop can end the wait after the stream's thread took the ask: the walk it may start finds the window
            // over.
            window.end();
            #[cfg(test)]
            pause::at(&readers.ticket.root, pause::Point::StartAskFailed, &readers.ticket.root);
            if handed == Some(false) {
                out.ctl.parallel.store(false, Ordering::SeqCst);
            }
            return None;
        }
        #[cfg(test)]
        pause::at(&readers.ticket.root, pause::Point::StartHanded, &readers.ticket.root);
        let _ = out.ctl.window.set(window.clone());
        // A stop set before the window was the stream's to end ([`Control::halt`]) found none.
        if out.ctl.stopped() {
            window.stop();
        }
        producers.watch(crew);
        for end in ends {
            readers.spawn(end);
        }
        Some(readers)
    }
}

/// What starts a parallel search's readers: one to clone for each, with the ticket their places are noted in.
pub(super) struct Readers<M> {
    pub(super) reader: Reader<M>,
    pub(super) ticket: Arc<Ticket>,
    /// Whether a search waits for a slot ([`Producers::crowded`]).
    pub(super) crowded: Arc<AtomicBool>,
}

impl<M: Matcher + Clone + Send + 'static> Readers<M> {
    /// Starts readers in the places free while no search waits ([`Producers::read_places`]): those its readers gave
    /// back while one waited, or freed by others since.
    pub(super) fn grow(&self) {
        let Some(producers) = locked(&self.ticket.owner).clone() else { return };
        let crew: Arc<dyn Crew> = self.reader.window.clone();
        for id in producers.read_places(&self.ticket, usize::MAX) {
            self.spawn(ReaderEnd::new(&self.ticket, &crew, id));
        }
    }

    /// Starts the reader of `end`'s place.
    pub(super) fn spawn(&self, end: ReaderEnd) {
        let (reader, crowded) = (self.reader.clone(), self.crowded.clone());
        if spawn_reader(&self.ticket, end, "easyhub-fs-read", move || reader.run(&crowded)) {
            #[cfg(test)]
            if let Some(producers) = locked(&self.ticket.owner).clone() {
                producers.readers_started.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

/// Starts a thread `ticket`'s stream reads on besides its own, in `end`'s place, running `run`: its interrupt entered
/// and its handle noted, so it is cancelled with the stream's own thread ([`cancel_io`]). One that cannot start gives
/// its place back (its end drops with the closure); `false` then.
pub(super) fn spawn_reader(ticket: &Arc<Ticket>, end: ReaderEnd, name: &str, run: impl FnOnce() + Send + 'static) -> bool {
    let id = end.id;
    let interrupt = cancel_io::Interrupt::new().ok().map(Arc::new);
    let entered = interrupt.clone();
    let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
        cancel_io::enter(entered);
        let _end = end;
        run();
    });
    let Ok(thread) = spawned else { return false };
    // A reader that already ended took its note with it.
    if let Some(note) = locked(&ticket.readers).iter_mut().find(|note| note.id == id) {
        note.thread = Some(thread);
        note.interrupt = interrupt;
    }
    true
}

/// What the threads a stream reads on besides its own work through: a text search's files ([`Window`]), or the folders
/// a walk lists ahead of it ([`tree::Tree`]). Told as each begins and ends ([`ReaderEnd`]), and woken when a search
/// starts waiting for a slot ([`Producers::dispatch`]).
pub(super) trait Crew: Send + Sync {
    fn began(&self);
    fn ended(&self);
    fn wake(&self);
}

impl Crew for Window {
    fn began(&self) {
        self.lock().alive += 1;
    }

    fn ended(&self) {
        let mut win = self.lock();
        win.alive -= 1;
        self.changed.notify_all();
    }

    fn wake(&self) {
        Window::wake(self);
    }
}

/// A reader's end, however it comes (its thread's end, or never started): its place is given back
/// ([`Producers::reader_ended`]; once its producer was given up, its note goes, its mark with it), then its crew is
/// told (a window, [`walk_into`]).
pub(super) struct ReaderEnd {
    pub(super) ticket: Arc<Ticket>,
    pub(super) crew: Arc<dyn Crew>,
    pub(super) id: usize,
    /// The producer's slot a walk's helper keeps ([`Volumes::hold`]), let go of only after the place is given back: the
    /// producer's end, which may come with it, finds no reader of its own still noted.
    pub(super) hold: Option<Hold>,
}

impl ReaderEnd {
    pub(super) fn new(ticket: &Arc<Ticket>, crew: &Arc<dyn Crew>, id: usize) -> Self {
        crew.began();
        Self { ticket: ticket.clone(), crew: crew.clone(), id, hold: None }
    }

    /// The end of a reader that keeps the producer's slot `hold` until its place is given back.
    pub(super) fn holding(mut self, hold: Hold) -> Self {
        self.hold = Some(hold);
        self
    }
}

impl Drop for ReaderEnd {
    fn drop(&mut self) {
        let owner = locked(&self.ticket.owner).clone();
        match owner {
            Some(producers) => producers.reader_ended(&self.ticket, self.id),
            None => {
                #[cfg(test)]
                pause::at(&self.ticket.root, pause::Point::ReaderEndUnowned, &self.ticket.root);
                let ended = {
                    let mut readers = locked(&self.ticket.readers);
                    readers.iter().position(|note| note.id == self.id).map(|at| readers.swap_remove(at))
                };
                // Its mark goes with its note: the count of given-up threads falls, which no count the scheduler
                // keeps tells, so it is told where a given-up producer's end is ([`Started`]).
                drop(ended);
                #[cfg(feature = "count-jobs")]
                probe::ended();
            }
        }
        self.crew.ended();
    }
}

/// A walked entry of a parallel search.
pub(super) enum Entry {
    File(AbsPath),
    /// A walk error, delivered in its place.
    Failed(FsError),
    /// The walk's end.
    End,
}

/// A file's search in a parallel search.
pub(super) enum Work {
    Pending,
    Running,
    /// Searched: whether it opened, its outcome ([`search_file`]) and, if its turn came, the budget it left and the
    /// items it queued.
    Finished {
        opened: bool,
        searched: io::Result<bool>,
        turn: Option<(Option<usize>, usize)>,
    },
}

/// An entry's place in the [`Window`].
pub(super) struct Slot {
    pub(super) entry: Entry,
    pub(super) work: Work,
}

impl Slot {
    pub(super) fn new(entry: Entry) -> Self {
        Self { entry, work: Work::Pending }
    }

    pub(super) fn pending(&self) -> bool {
        matches!((&self.entry, &self.work), (Entry::File(_), Work::Pending))
    }
}

/// A file's turn to be delivered ([`Window::turn`]): the request's budget and the stream's queue, lent to its reader.
pub(super) struct Grant {
    pub(super) left: Option<usize>,
    pub(super) out: Out<SearchMatch>,
    /// The deadline had passed when the turn came: on one thread the file's first read would have found it so.
    pub(super) late: bool,
}

#[derive(Default)]
pub(super) struct Window {
    pub(super) state: Mutex<Win>,
    pub(super) changed: Condvar,
    /// The search ended or was stopped: its walk and its readers stop at their next turn.
    pub(super) over: AtomicBool,
}

#[derive(Default)]
pub(super) struct Win {
    pub(super) slots: VecDeque<Slot>,
    /// The number of the first slot: an entry's number is its place in the walk since it went parallel.
    pub(super) head: u64,
    /// The next file's turn, until its reader takes it.
    pub(super) turn: Option<(u64, Grant)>,
    /// The readers not yet ended ([`ReaderEnd`]).
    pub(super) alive: usize,
}

impl Win {
    pub(super) fn pop(&mut self) -> Slot {
        self.head += 1;
        self.slots.pop_front().expect("a slot to deliver")
    }

    /// The first file waiting for a reader, now its reader's, and its number.
    pub(super) fn take(&mut self) -> Option<(u64, AbsPath)> {
        let head = self.head;
        let (at, slot) = self.slots.iter_mut().enumerate().find(|(_, slot)| slot.pending())?;
        slot.work = Work::Running;
        let Entry::File(path) = &slot.entry else { unreachable!("a pending slot is a file") };
        Some((head + at as u64, path.clone()))
    }
}

impl Window {
    pub(super) fn lock(&self) -> MutexGuard<'_, Win> {
        locked(&self.state)
    }

    pub(super) fn wait<'a>(&self, win: MutexGuard<'a, Win>) -> MutexGuard<'a, Win> {
        self.changed.wait(win).unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    /// The stream stopped ([`Control::halt`]).
    pub(super) fn stop(&self) {
        let _win = self.lock();
        self.over.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// The scan ended: the entries left and a turn not taken are dropped.
    pub(super) fn end(&self) {
        let mut win = self.lock();
        self.over.store(true, Ordering::SeqCst);
        win.slots.clear();
        win.turn = None;
        self.changed.notify_all();
    }

    /// Wakes the readers waiting for a file: a search waits for a slot ([`Producers::crowded`]).
    pub(super) fn wake(&self) {
        let _win = self.lock();
        self.changed.notify_all();
    }

    /// A reader's next file, the first waiting for one, and its number; `None` once the search ended, or while a search
    /// waits for a slot (`crowded`): the reader then ends, between files, and gives its place back.
    pub(super) fn take(&self, crowded: &AtomicBool) -> Option<(u64, AbsPath)> {
        let mut win = self.lock();
        loop {
            if self.over() || crowded.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(file) = win.take() {
                return Some(file);
            }
            win = self.wait(win);
        }
    }

    /// Waits for file `seq`'s turn and takes its grant; the stop or the search's end ends the wait.
    pub(super) fn turn(&self, ctl: &Control, seq: u64) -> io::Result<Grant> {
        let mut win = self.lock();
        loop {
            if self.over() || ctl.stopped() {
                return Err(io::Error::other(Halt::Stopped));
            }
            if win.turn.as_ref().is_some_and(|(at, _)| *at == seq)
                && let Some((_, grant)) = win.turn.take()
            {
                return Ok(grant);
            }
            win = self.wait(win);
        }
    }

    /// File `seq` was searched ([`Work::Finished`]).
    pub(super) fn finished(&self, seq: u64, opened: bool, searched: io::Result<bool>, turn: Option<(Option<usize>, usize)>) {
        let mut win = self.lock();
        if self.over() {
            return;
        }
        let at = usize::try_from(seq - win.head).expect("a running file stays in the window");
        win.slots[at].work = Work::Finished { opened, searched, turn };
        self.changed.notify_all();
    }
}

pub(super) fn walk_into(window: &Window, listing: &mut Listing, mut own: Box<dyn ReadFiles>) {
    let mut walked = false;
    loop {
        let file = {
            let mut win = window.lock();
            loop {
                if window.over() {
                    break None;
                }
                if win.alive == 0
                    && let Some(file) = win.take()
                {
                    break Some(Some(file));
                }
                if !walked && win.slots.len() < WINDOW {
                    break Some(None);
                }
                win = window.wait(win);
            }
        };
        match file {
            None => break,
            Some(Some((seq, path))) => own.file(seq, path),
            Some(None) => walked = !walk_one(window, listing),
        }
    }
    drop(own);
    let mut win = window.lock();
    while win.alive > 0 {
        win = window.wait(win);
    }
}

/// [`walk_into`]'s next entry into `window`; `false` once the walk has no more (its end, its volume's refusal, or the
/// search's end). Checks the stop between entries.
pub(super) fn walk_one(window: &Window, listing: &mut Listing) -> bool {
    loop {
        if window.over() {
            return false;
        }
        let entry = match listing.next() {
            None => Entry::End,
            Some(Ok(None)) => continue,
            Some(Ok(Some(file))) => match AbsPath::new(&file) {
                Some(path) => Entry::File(path),
                None => continue,
            },
            Some(Err(error)) => Entry::Failed(error),
        };
        // Its volume's refusal ends the search ([`Volumes`]).
        let last = match &entry {
            Entry::End => true,
            Entry::Failed(error) => matches!(error.kind, FsErrorKind::CancelStalled { .. }),
            Entry::File(_) => false,
        };
        let mut win = window.lock();
        if window.over() {
            return false;
        }
        win.slots.push_back(Slot::new(entry));
        window.changed.notify_all();
        return !last;
    }
}

/// Searches a parallel search's files: a reader thread's ([`Reader::run`]) and the stream's thread's own
/// ([`walk_into`]).
pub(super) trait ReadFiles: Send {
    /// Searches file `seq` of the window, `path`, and reports it ([`Window::finished`]).
    fn file(&mut self, seq: u64, path: AbsPath);
}

/// A parallel search's reader: searches the files of its [`Window`] as the scan would ([`search_file`]), each read
/// through [`Direct`], its items through its [`Lane`].
#[derive(Clone)]
pub(super) struct Reader<M> {
    pub(super) matcher: M,
    pub(super) searcher: Searcher,
    pub(super) open: SharedOpener,
    pub(super) window: Arc<Window>,
    pub(super) ctl: Arc<Control>,
    pub(super) how: How,
    pub(super) found: Found,
    /// The search's root, the scope of its pause points ([`pause`]).
    #[cfg(test)]
    pub(super) root: PathBuf,
}

impl<M: Matcher + Send> Reader<M> {
    /// A reader thread: the window's files until the search ends or a search waits for a slot (`crowded`).
    pub(super) fn run(mut self, crowded: &AtomicBool) {
        while let Some((seq, path)) = {
            #[cfg(test)]
            pause::at(&self.root, pause::Point::ReaderTake, &self.root);
            self.window.take(crowded)
        } {
            self.file(seq, path);
        }
    }
}

impl<M: Matcher + Send> ReadFiles for Reader<M> {
    fn file(&mut self, seq: u64, path: AbsPath) {
        let Reader { matcher, searcher, open, window, ctl, how, found, .. } = self;
        let (window, ctl) = (&**window, &**ctl);
        let mut lane = Lane { window, ctl, seq, grant: None, found: &**found };
        let mut sent = 0;
        let file = open(path.as_path());
        let opened = file.is_ok();
        let searched = file
            .and_then(|file| search_file(searcher, matcher, Direct { file, ctl, window }, FileSearch { ctl, path: &path, how: *how }, &mut lane, &mut sent));
        // Its grant goes back with the file, the queue's sender with it.
        let turn = lane.grant.map(|grant| (grant.left, sent));
        window.finished(seq, opened, searched, turn);
    }
}

/// A reader's file ([`Window`]): nothing of it is queued, or built, before its turn.
pub(super) struct Lane<'a> {
    pub(super) window: &'a Window,
    pub(super) ctl: &'a Control,
    pub(super) seq: u64,
    pub(super) grant: Option<Grant>,
    pub(super) found: &'a dyn Fn(),
}

impl Turn for Lane<'_> {
    fn wait(&mut self) -> io::Result<()> {
        if self.grant.is_none() {
            let grant = self.window.turn(self.ctl, self.seq)?;
            // The deadline is the one the turn found, not the one a read begun before it returns past: on one thread
            // each read is checked before it starts, and what it returns is delivered.
            let late = grant.late;
            self.grant = Some(grant);
            if late {
                return Err(io::Error::other(Halt::Deadline));
            }
        }
        Ok(())
    }

    fn left(&mut self) -> &mut Option<usize> {
        &mut self.grant.as_mut().expect("the file's turn came").left
    }

    fn emit(&mut self, item: SearchMatch) -> bool {
        let matched = item.line > 0 || item.count > 0;
        let queued = self.grant.as_ref().expect("the file's turn came").out.send(Ok(item));
        if queued && matched {
            (self.found)();
        }
        queued
    }
}

/// A file as a parallel search's reader reads it: at most [`READ_CHUNK`] bytes at a time, each read after a check of
/// the stop, the deadline and the search's end, as the scan reads one ([`Linked`]).
pub(super) struct Direct<'a> {
    pub(super) file: Box<dyn Read + Send>,
    pub(super) ctl: &'a Control,
    pub(super) window: &'a Window,
}

impl Read for Direct<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ctl.check()?;
        if self.window.over() {
            return Err(io::Error::other(Halt::Stopped));
        }
        let n = buf.len().min(READ_CHUNK);
        // A read [`cancel_io`] cancelled fails once the stop is set.
        self.file.read(&mut buf[..n]).map_err(|error| if self.ctl.stopped() { io::Error::other(Halt::Stopped) } else { error })
    }
}

pub(super) fn deliver<M: Matcher + Clone + Send + 'static>(readers: &Readers<M>, out: &Out<SearchMatch>, left: &mut Option<usize>) {
    let ctl = &*out.ctl;
    let window = &*readers.reader.window;
    let _delivering = Delivering { window, ticket: readers.ticket.clone() };
    while *left != Some(0) {
        if ctl.stopped() {
            return;
        }
        if ctl.expired() {
            out.send(Err(timed_out(None)));
            return;
        }
        readers.grow();
        let mut win = window.lock();
        let next = loop {
            if window.over() {
                return;
            }
            let next = win.slots.front().map(|slot| match &slot.entry {
                Entry::File(path) => Some(path.clone()),
                _ => None,
            });
            match next {
                Some(next) => break next,
                None => win = window.wait(win),
            }
        };
        let Some(path) = next else {
            let slot = win.pop();
            window.changed.notify_all();
            drop(win);
            match slot.entry {
                Entry::End => break,
                Entry::Failed(error) if matches!(error.kind, FsErrorKind::CancelStalled { .. }) => {
                    out.send(Err(error));
                    return;
                }
                Entry::Failed(error) => {
                    if !out.send(Err(error)) {
                        return;
                    }
                    continue;
                }
                Entry::File(_) => unreachable!("a file is delivered through its items"),
            }
        };
        ctl.in_file.store(true, Ordering::SeqCst);
        // Paused without the window: a hook may wait for a reader, and a reader takes its file through the window. Only
        // this loop pops slots, so the head is still `path`'s; its work may have finished meanwhile, which is read below.
        #[cfg(test)]
        {
            drop(win);
            pause::at(&readers.ticket.root, pause::Point::DeliverEntry, path.as_path());
            win = window.lock();
            if window.over() {
                return;
            }
        }
        // On one thread the file would be read from now on, its first read after a check of the deadline.
        let late = ctl.expired();
        if !matches!(win.slots[0].work, Work::Finished { .. }) {
            let head = win.head;
            win.turn = Some((head, Grant { left: *left, out: out.clone(), late }));
            window.changed.notify_all();
            #[cfg(test)]
            pause::at(&readers.ticket.root, pause::Point::Granted, path.as_path());
        }
        let (opened, searched, turn) = loop {
            if window.over() {
                return;
            }
            if matches!(win.slots[0].work, Work::Finished { .. }) {
                let Work::Finished { opened, searched, turn } = win.pop().work else { unreachable!("a finished file") };
                break (opened, searched, turn);
            }
            // No reader is left to take it (each gave its place to a search that waited) and the walk may be in a
            // directory read: places free again are taken here, looked for now and then, as nothing tells of them.
            if win.alive == 0 && win.slots[0].pending() {
                #[cfg(test)]
                pause::at(&readers.ticket.root, pause::Point::Regrow, path.as_path());
                drop(win);
                readers.grow();
                win = window.lock();
                // The walk's thread may have taken it meanwhile ([`walk_into`]): its reads then report the deadline.
                if win.alive == 0 && !window.over() && win.slots[0].pending() {
                    // Nobody reads the file, so no read of it reports a deadline that passes meanwhile.
                    if ctl.expired() {
                        drop(win);
                        out.send(Err(timed_out(Some(path))));
                        return;
                    }
                    win = window.changed.wait_timeout(win, REGROW).unwrap_or_else(PoisonError::into_inner).0;
                }
                continue;
            }
            win = window.wait(win);
        };
        // On one thread a file opened past the deadline is answered by its first read's check, before anything is
        // read: so is one read ahead of a late turn, whatever its reads found or failed with.
        let stopped = matches!(searched.as_ref().err().and_then(halt_of), Some(Halt::Stopped));
        let searched = if late && opened && !stopped { Err(io::Error::other(Halt::Deadline)) } else { searched };
        // A file with no match finished without taking its turn.
        win.turn = None;
        window.changed.notify_all();
        drop(win);
        let sent = match turn {
            Some((after, sent)) => {
                *left = after;
                sent
            }
            None => 0,
        };
        if !settle(out, left, sent, path, searched) {
            return;
        }
        ctl.in_file.store(false, Ordering::SeqCst);
    }
    if ctl.expired_at_end() {
        out.send(Err(timed_out(None)));
    }
}

/// Ends a parallel search's window when its scan ends, however it ends: its readers stop at their next turn, and those
/// in a blocking call are cancelled, so the slot they hold is freed as soon as the search has its answer.
pub(super) struct Delivering<'a> {
    pub(super) window: &'a Window,
    pub(super) ticket: Arc<Ticket>,
}

impl Drop for Delivering<'_> {
    fn drop(&mut self) {
        self.window.end();
        cancel_io::readers_until_ended(self.ticket.clone());
    }
}
