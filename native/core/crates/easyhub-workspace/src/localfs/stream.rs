//! Bounded streams, queue control and served stream handles.

use super::*;

/// Items a stream holds ahead of its consumer, the capacity of its queue; the producer waits while it is full.
pub const QUEUE: usize = 256;

/// The bytes of items a stream holds ahead of its consumer ([`Weigh`]: a match's text and path, an entry's path): the
/// producer waits to queue an item that would take the queue past this. An item larger than this alone waits for an
/// empty queue, so the queue holds at most `QUEUE_BYTES`, or one item when one is larger; a long line's preview (its
/// first 500 grapheme clusters, as the printer writes it) is kept whole, as Node's server prints it.
///
/// What one search holds is bounded by the searcher's heap limit ([`search_heap_bytes`], 32 MiB): a line longer than
/// its buffer can take fails the file's search, as in Node's server (a 100 MB line is such a line: the file answers a
/// read failure, and its buffer stopped growing at the limit). A match's preview is part of its line, so it is at most
/// that too; the producer holds the buffer, the printer's copy of the line it prints and the item it builds from it,
/// beside a queue of `QUEUE_BYTES` or that one item.
pub const QUEUE_BYTES: usize = 1 << 20;

/// What a queued item weighs against [`QUEUE_BYTES`].
pub(super) trait Weigh {
    fn weight(&self) -> usize;
}

impl Weigh for SearchMatch {
    fn weight(&self) -> usize {
        self.text.len() + self.path.as_path().as_os_str().len()
    }
}

impl Weigh for DirEntry {
    fn weight(&self) -> usize {
        self.path.as_path().as_os_str().len()
    }
}

impl<T: Weigh> Weigh for Result<T, FsError> {
    fn weight(&self) -> usize {
        match self {
            Ok(item) => item.weight(),
            Err(error) => error.path.as_ref().map_or(0, |p| p.as_path().as_os_str().len()),
        }
    }
}

/// When a search's deadline passes.
#[derive(Clone, Copy, Default)]
pub(super) struct Deadline {
    /// The soft deadline ([`SearchRequest::deadline`]).
    pub(super) at: Option<Instant>,
    /// A replay's scripted deadline ([`deadline_script`]): it passes once this many files with matches were searched,
    /// or when the search ends, whichever comes first.
    #[cfg(feature = "replay-controls")]
    pub(super) after_files: Option<usize>,
}

/// What a stream's queue holds, reserved by its producer ([`Control::reserve`]) and given back by its consumer
/// ([`Control::taken`]).
#[derive(Default)]
pub(super) struct Queued {
    pub(super) items: usize,
    pub(super) bytes: usize,
}

/// What a stream and its producer thread share.
pub(super) struct Control {
    /// Set by `close` and by dropping the stream ([`Control::halt`]): the producer ends at its next check.
    pub(super) stop: AtomicBool,
    /// The items in the queue and their bytes ([`QUEUE`], [`QUEUE_BYTES`]); a served stream's until its consumer in the
    /// other process has taken them ([`Served`]).
    pub(super) queued: Mutex<Queued>,
    /// Notified when an item leaves the queue and when the stream stops.
    pub(super) room: Condvar,
    pub(super) deadline: Deadline,
    /// Files searched that had matches (for [`Deadline::after_files`]).
    #[cfg(feature = "replay-controls")]
    pub(super) files_with_lines: AtomicUsize,
    /// The producer is inside one file's search. A deadline that passes now is reported by the file's next read; a read
    /// that never returns leaves the stream unanswered, as Node's server, stuck in a file, never answers.
    pub(super) in_file: AtomicBool,
    /// A text search's link to the thread making its blocking calls ([`IoLink`]), woken by [`Control::halt`].
    pub(super) link: OnceLock<Arc<IoLink>>,
    /// A text search's files read on several threads ([`Window`]), ended by [`Control::halt`].
    pub(super) window: OnceLock<Arc<Window>>,
    /// The search hands, or handed, its walk over to read on several threads ([`Parallel::start`]): set before the
    /// window is, so a stream that ends meanwhile lets go of the threads in flight ([`Streamed::next`]).
    pub(super) parallel: AtomicBool,
    /// A test's deadline, passed when it says ([`pause::expire`]).
    #[cfg(test)]
    pub(super) forced: AtomicBool,
    /// A test's deadline of the stream's own wait, passed when it says ([`pause::expire_stream`]).
    #[cfg(test)]
    pub(super) stream_forced: (AtomicBool, tokio::sync::Notify),
    #[cfg(test)]
    pub(super) parked: AtomicUsize,
}

impl Control {
    pub(super) fn new(deadline: Deadline) -> Self {
        Self {
            stop: AtomicBool::new(false),
            queued: Mutex::new(Queued::default()),
            room: Condvar::new(),
            deadline,
            #[cfg(feature = "replay-controls")]
            files_with_lines: AtomicUsize::new(0),
            in_file: AtomicBool::new(false),
            link: OnceLock::new(),
            window: OnceLock::new(),
            parallel: AtomicBool::new(false),
            #[cfg(test)]
            forced: AtomicBool::new(false),
            #[cfg(test)]
            stream_forced: (AtomicBool::new(false), tokio::sync::Notify::new()),
            #[cfg(test)]
            parked: AtomicUsize::new(0),
        }
    }

    /// Ends once the deadline `at` has passed for the stream waiting on its producer.
    pub(super) async fn passes(&self, at: Instant) {
        #[cfg(test)]
        {
            let told = self.stream_forced.1.notified();
            let mut told = std::pin::pin!(told);
            told.as_mut().enable();
            if self.stream_forced.0.load(Ordering::SeqCst) {
                return;
            }
            tokio::select! {
                () = &mut told => {}
                () = easyhub_rt::time::sleep_until(at.into()) => {}
            }
        }
        #[cfg(not(test))]
        easyhub_rt::time::sleep_until(at.into()).await;
    }

    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub(super) fn check(&self) -> io::Result<()> {
        if self.stopped() {
            return Err(io::Error::other(Halt::Stopped));
        }
        if self.expired() {
            return Err(io::Error::other(Halt::Deadline));
        }
        Ok(())
    }

    /// Stops the producer, waking it if it waits for room in the queue or for a blocking call's answer.
    pub(super) fn halt(&self) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let _queued = locked(&self.queued);
            self.room.notify_all();
        }
        if let Some(link) = self.link.get() {
            link.wake();
        }
        if let Some(window) = self.window.get() {
            window.stop();
        }
    }

    /// Takes a place and `weight` bytes of the queue, waiting while it holds [`QUEUE`] items or the bytes would take it
    /// past [`QUEUE_BYTES`] (an item larger than that waits for an empty queue); `false` once the stream is stopped.
    pub(super) fn reserve(&self, weight: usize) -> bool {
        let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.stopped() {
                return false;
            }
            if queued.items < QUEUE && (queued.bytes == 0 || queued.bytes + weight <= QUEUE_BYTES) {
                queued.items += 1;
                queued.bytes += weight;
                return true;
            }
            #[cfg(test)]
            self.parked.fetch_add(1, Ordering::SeqCst);
            queued = self.room.wait(queued).unwrap_or_else(PoisonError::into_inner);
            #[cfg(test)]
            self.parked.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// The consumer took an item of `weight` bytes off the queue.
    pub(super) fn taken(&self, weight: usize) {
        let mut queued = self.queued.lock().unwrap_or_else(PoisonError::into_inner);
        // A stream that is one error ([`one_item`]) queued it without reserving it.
        queued.items = queued.items.saturating_sub(1);
        queued.bytes = queued.bytes.saturating_sub(weight);
        self.room.notify_all();
    }

    pub(super) fn expired(&self) -> bool {
        #[cfg(test)]
        if self.forced.load(Ordering::SeqCst) {
            return true;
        }
        #[cfg(feature = "replay-controls")]
        if self.deadline.after_files.is_some_and(|n| self.files_with_lines.load(Ordering::SeqCst) >= n) {
            return true;
        }
        self.deadline.at.is_some_and(|at| Instant::now() >= at)
    }

    /// The check after the search's last file (Node's `handle_content_search` checks its deadline once more).
    pub(super) fn expired_at_end(&self) -> bool {
        #[cfg(feature = "replay-controls")]
        if self.deadline.after_files.is_some() {
            return true;
        }
        self.expired()
    }

    /// A searched file had matches.
    pub(super) fn file_with_lines(&self) {
        #[cfg(feature = "replay-controls")]
        self.files_with_lines.fetch_add(1, Ordering::SeqCst);
    }
}

/// The producer's end of a stream.
pub(super) struct Out<T> {
    pub(super) tx: mpsc::Sender<Result<T, FsError>>,
    pub(super) ctl: Arc<Control>,
}

impl<T> Clone for Out<T> {
    fn clone(&self) -> Self {
        Self { tx: self.tx.clone(), ctl: self.ctl.clone() }
    }
}

impl<T: Weigh> Out<T> {
    /// Queues `item`, waiting while the queue is full, in items or in bytes; `false` once the stream is stopped or gone.
    pub(super) fn send(&self, item: Result<T, FsError>) -> bool {
        self.ctl.reserve(item.weight()) && !self.ctl.stopped() && self.tx.blocking_send(item).is_ok()
    }
}

pub(super) fn timed_out(path: Option<AbsPath>) -> FsError {
    FsError::new(FsErrorKind::TimedOut, path)
}

/// A producer that has not started, with its end of the queue and the end `close` waits for.
pub(super) struct Waiting<T> {
    pub(super) producer: Box<dyn Produce<T>>,
    pub(super) out: Out<T>,
    pub(super) done: oneshot::Sender<()>,
}

/// A queue holding one item.
pub(super) fn one_item<T>(item: Result<T, FsError>) -> mpsc::Receiver<Result<T, FsError>> {
    let (tx, rx) = mpsc::channel(1);
    let _ = tx.try_send(item);
    rx
}

/// A walk or text search served to its consumer in another process (the search helper's to the core's): its producer
/// runs at most [`QUEUE`] items and [`QUEUE_BYTES`] ahead of that consumer, as it runs ahead of one in this process, since
/// an item's room in the queue is given back when the far consumer has taken it ([`Room::taken`]), not when this hands
/// it on.
pub struct Served<T>(Streamed<T>);
/// The queue of a [`Served`] stream, whose room its far consumer gives back.
pub struct Room(Arc<Control>);
impl Room {
    /// The far consumer took an item of `weight` bytes, the weight [`Served`] handed on with it.
    pub fn taken(&self, weight: usize) {
        self.0.taken(weight);
    }
}
/// `request`'s walk ([`walk_stream`]), served.
pub fn served_walk(request: &WalkRequest) -> Served<DirEntry> {
    Served(walk_stream(request))
}
/// `request`'s text search ([`search_stream`]), served.
pub fn served_search(request: &SearchRequest, summary: bool) -> Served<SearchMatch> {
    Served(search_stream(request, summary))
}
impl<T> Served<T> {
    pub fn room(&self) -> Room {
        Room(self.0.ctl.clone())
    }
}
impl Served<DirEntry> {
    /// The next entry or error, with its weight when it holds room in the queue until [`Room::taken`]; `None` at the end.
    pub async fn next(&mut self) -> Option<(Result<DirEntry, FsError>, Option<usize>)> {
        self.0.pull().await
    }

    /// [`EventSource::close`]: returns once nothing of the producer still runs.
    pub async fn close(&mut self) {
        self.0.close().await;
    }
}
impl Served<SearchMatch> {
    /// The next match or error, with its weight when it holds room in the queue until [`Room::taken`]; `None` at the end.
    pub async fn next(&mut self) -> Option<(Result<SearchMatch, FsError>, Option<usize>)> {
        self.0.pull().await
    }

    /// [`EventSource::close`]: returns once nothing of the producer still runs.
    pub async fn close(&mut self) {
        self.0.close().await;
    }
}

pub(super) struct Streamed<T> {
    pub(super) rx: Option<mpsc::Receiver<Result<T, FsError>>>,
    pub(super) ctl: Arc<Control>,
    /// Ends when the producer's thread ends.
    pub(super) finished: Option<oneshot::Receiver<()>>,
    /// The deadline passed while the producer was inside a file: that file's read reports it.
    pub(super) late: bool,
    pub(super) producers: Arc<Producers>,
    /// The producer's place in `producers`.
    pub(super) ticket: Arc<Ticket>,
    /// The producer, while it waits for a slot.
    pub(super) waiting: Option<Waiting<T>>,
    /// The producer's thread once started (the one making its blocking calls), and its interrupt, through which
    /// [`cancel_io`] cancels its blocking call when it is let go of.
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
    pub(super) interrupt: Option<Arc<cancel_io::Interrupt>>,
}
/// A stream that is one error: no producer.
pub(super) fn failed<T>(error: FsError) -> Streamed<T> {
    Streamed {
        rx: Some(one_item(Err(error))),
        ctl: Arc::new(Control::new(Deadline::default())),
        finished: None,
        late: false,
        producers: PRODUCERS.clone(),
        ticket: Ticket::detached(),
        waiting: None,
        thread: None,
        interrupt: None,
    }
}
/// A stream of `producer`'s items: its producer starts at once if a slot is free, waits for one otherwise, or is refused
/// ([`Producers::enqueue`]): standing for a search-server request when the queue is full, or on a volume holding as
/// many given-up threads as one may.
pub(super) fn streamed<T: Weigh + Send + 'static>(
    producers: &Arc<Producers>,
    producer: Box<dyn Produce<T>>,
    deadline: Deadline,
    origin: Origin,
    full: bool,
) -> Streamed<T> {
    let ticket = Ticket::new(origin, producers);
    let start = match producers.enqueue(&ticket, full) {
        Ok(start) => start,
        Err(refusal) => return failed(FsError::new(refusal, None)),
    };
    let (tx, rx) = mpsc::channel(QUEUE);
    let ctl = Arc::new(Control::new(deadline));
    #[cfg(test)]
    pause::control(&ticket.root, &ctl);
    let (done, finished) = oneshot::channel::<()>();
    let out = Out { tx, ctl: ctl.clone() };
    let mut stream = Streamed {
        rx: Some(rx),
        ctl,
        finished: Some(finished),
        late: false,
        producers: producers.clone(),
        ticket,
        waiting: Some(Waiting { producer, out, done }),
        thread: None,
        interrupt: None,
    };
    if start {
        stream.spawn();
    }
    stream
}
impl<T: Weigh + Send + 'static> Streamed<T> {
    /// Starts the waiting producer once its [`Producers`] gave it a slot; `false` while it still waits.
    pub(super) fn try_start(&mut self) -> bool {
        if self.waiting.is_none() {
            return true;
        }
        if let Some(refusal) = self.ticket.refused.get() {
            self.waiting = None;
            self.finished = None;
            self.rx = Some(one_item(Err(FsError::new(refusal.clone(), None))));
            return true;
        }
        if self.ticket.state.load(Ordering::SeqCst) != RUNNING {
            return false;
        }
        self.spawn();
        true
    }

    /// Starts the producer's thread, its slot taken.
    pub(super) fn spawn(&mut self) {
        let Some(Waiting { producer, out, done }) = self.waiting.take() else { return };
        let hold: Hold = Arc::new(Started { ticket: self.ticket.clone(), _done: done });
        // Without an interrupt (no descriptor for it) a call nothing else cancels is given up after the grace.
        let interrupt = cancel_io::Interrupt::new().ok().map(Arc::new);
        let entered = interrupt.clone();
        let spawned = std::thread::Builder::new().name("easyhub-fs-stream".into()).spawn(move || {
            cancel_io::enter(entered);
            let _ = hold.ticket.started_at.set(Instant::now());
            producer.run(out, hold);
        });
        match spawned {
            Ok(thread) => {
                self.thread = Some(thread);
                self.interrupt = interrupt;
            }
            // The closure, dropped unrun, gave up the slot and ended the queue.
            Err(error) => {
                self.rx = Some(one_item(Err(FsError::new(FsErrorKind::Io { os_code: error.raw_os_error() }, None))));
                self.finished = None;
            }
        }
    }

    /// Waits for a slot and starts the producer. Dropping this wait keeps the producer waiting in the stream. Woken only
    /// when this stream is admitted ([`Ticket::admitted`]): a change of the counts wakes no waiting stream, so a queue of
    /// thousands is not polled whole at each change.
    pub(super) async fn started(&mut self) {
        let ticket = self.ticket.clone();
        loop {
            let admitted = ticket.admitted.notified();
            let mut admitted = std::pin::pin!(admitted);
            admitted.as_mut().enable();
            if self.try_start() {
                return;
            }
            admitted.await;
        }
    }

    /// The next item, with its weight when it came off the queue, its room not yet given back ([`Control::taken`]).
    pub(super) async fn pull(&mut self) -> Option<(Result<T, FsError>, Option<usize>)> {
        self.rx.as_ref()?;
        self.started().await;
        let rx = self.rx.as_mut()?;
        let queued = |item: Option<Result<T, FsError>>| {
            item.map(|item| {
                let weight = item.weight();
                (item, Some(weight))
            })
        };
        let item = match self.ctl.deadline.at.filter(|_| !self.late) {
            Some(at) => tokio::select! {
                biased;
                item = rx.recv() => queued(item),
                () = self.ctl.passes(at) => {
                    if self.ctl.in_file.load(Ordering::SeqCst) {
                        self.late = true;
                        queued(rx.recv().await)
                    } else {
                        self.ctl.halt();
                        Some((Err(timed_out(None)), None))
                    }
                }
            },
            None => queued(rx.recv().await),
        };
        if matches!(item, None | Some((Err(FsError { kind: FsErrorKind::TimedOut, .. }), _))) {
            self.rx = None;
            // A search read on several threads may have reads and its walk still in flight when it has its answer
            // ([`Parallel`]): they are let go of now, as a dropped stream's are, so one no cancel reaches is given up
            // after the grace and its slot is free while the caller still holds the stream.
            if self.ctl.parallel.load(Ordering::SeqCst) {
                self.ctl.halt();
                self.producers.release(&self.ticket, self.thread.take(), self.interrupt.take());
            }
        }
        item
    }
}
#[async_trait]
impl<T: Weigh + Send + 'static> EventSource<Result<T, FsError>> for Streamed<T> {
    async fn next(&mut self) -> Option<Result<T, FsError>> {
        let (item, weight) = self.pull().await?;
        if let Some(weight) = weight {
            self.ctl.taken(weight);
        }
        Some(item)
    }

    async fn close(&mut self) {
        self.ctl.halt();
        // A producer waiting on a full queue is released; one waiting for a slot never starts.
        self.rx = None;
        self.waiting = None;
        // Counted before the wait, so a caller that drops this `close` leaves the count right.
        self.producers.release(&self.ticket, self.thread.take(), self.interrupt.take());
        if let Some(finished) = self.finished.take()
            && easyhub_rt::time::timeout(self.producers.config.grace, finished).await.is_err()
        {
            self.producers.give_up(&self.ticket);
        }
    }
}
impl<T> Drop for Streamed<T> {
    fn drop(&mut self) {
        self.ctl.halt();
        self.producers.release(&self.ticket, self.thread.take(), self.interrupt.take());
    }
}
