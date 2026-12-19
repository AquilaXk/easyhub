//! Search producer scheduling, admission and cancellation limits.

use super::*;

/// How long a producer its stream let go of may take to end before it is given up ([`Producers::give_up`]): Node's
/// `CANCEL_GRACE_MS` (native-search-client.mjs:28), after which its client ends the search server whose search did not
/// stop (`armNativeCancellationWatchdog`, :501-520); `EASYHUB_SEARCH_CANCEL_GRACE_MS` replaces it as there
/// ([`cancel_grace`]).
pub(super) const CLOSE_GRACE: Duration = Duration::from_secs(1);

/// The bytes one read of a searched file asks for: the stop and the deadline are checked before each, as Node's search
/// server checks them before each read of its 64 KiB chunks (`serve_search/matching.rs`, `CancellableReader`).
pub(super) const READ_CHUNK: usize = 64 * 1024;

/// The walks Node does not send to its search server (`WalkRequest::server` `None`: the listing, read's same-name scan)
/// that run at once, process-wide; the rest wait for one to end. Node runs those in its own process, unbounded; this
/// bounds the threads they take.
pub const MAX_LOCAL_PRODUCERS: usize = 64;

/// The given-up producer threads one volume may hold ([`Producers::give_up`]). Once a volume holds this many, a stream
/// that would read on it is answered with Node's answer to a request whose server was ended for a cancel that did not
/// take ([`FsErrorKind::CancelStalled`]): at once when made or admitted, starting no thread, when its root's volume is
/// fixed by its text, else by its producer once it told that volume afresh ([`Stuck::admission`]), or by its producer
/// before a call that would read on it. Node gives that answer too, after its client ended the stuck server
/// (native-search-client.mjs:501-520); here it comes sooner, without the wait. The count falls as the stuck reads
/// return. The searches already reading on the volume when it reached this many may still be given up: the threads one
/// volume holds never pass [`SchedulerConfig::max_stranded_per_volume`].
pub const MAX_STUCK_PER_VOLUME: usize = 8;

/// The given-up producer threads the process may hold over every volume: three volumes' worth. Once it holds this many,
/// a stream is refused with the same answer whatever volume it would read on, one with fewer than
/// [`MAX_STUCK_PER_VOLUME`] included (a volume at its own bound refuses it anyway), at the same points; the count falls
/// as the stuck reads return. The threads the process holds never pass [`SchedulerConfig::max_stranded_total`]
/// (23 + 8 + 1 + 64 = 96 with the defaults). At 24 stranded threads every search is refused: this protects the process,
/// and Node's server would be dead in that state.
pub const MAX_STUCK_TOTAL: usize = 3 * MAX_STUCK_PER_VOLUME;

/// A producer's state, changed only under [`Producers`]' lock, so each start, release, give-up and end is counted once.
pub(super) const WAITING: u8 = 0;
pub(super) const RUNNING: u8 = 1;
pub(super) const RELEASED: u8 = 2;
pub(super) const ENDED: u8 = 3;
pub(super) const STALLED: u8 = 4;

/// What a stream stands for: the search-server request class it is admitted as (`None`: a walk Node does not send to
/// its server, [`SchedulerConfig::local`]), its root and the volume it is admitted by ([`known_volume`]), and Node's
/// name for its request's kind (`requestKind`, native-search-client.mjs:57-62: `content`, `file inventory`, `fuzzy`).
pub(super) struct Origin {
    pub(super) server: Option<SearchClass>,
    pub(super) root: PathBuf,
    pub(super) volume: String,
    pub(super) search: &'static str,
}

impl Origin {
    pub(super) fn new(server: Option<SearchClass>, root: &Path, search: &'static str) -> Self {
        Self { server, root: root.to_path_buf(), volume: known_volume(root), search }
    }
}

/// One volume's given-up producer threads: each holds a clone of `marks` until it ends ([`Ticket::stuck`]), so their
/// number is the clones alive besides this one. `last`: Node's name for the request of the latest one given up, which
/// the volume's refusals name, as Node's names the request whose cancel stalled.
pub(super) struct Volume {
    pub(super) marks: Arc<()>,
    pub(super) last: &'static str,
}

impl Volume {
    pub(super) fn stuck(&self) -> usize {
        Arc::strong_count(&self.marks) - 1
    }
}

pub(super) fn class_index(class: SearchClass) -> usize {
    match class {
        SearchClass::Interactive => 0,
        SearchClass::Fuzzy => 1,
        SearchClass::Bulk => 2,
    }
}

/// Node's search server's scheduler (b6f10295a `native/easyhub-graph/src/serve_search/scheduler.rs:197-232`), each limit
/// read from the environment variable it reads there, with its default and bounds (`config.rs`), and its client's
/// cancel grace. The streams that stand for a search-server request ([`SearchClass`]) are admitted by these, as the
/// server admits its requests; the other walks by [`MAX_LOCAL_PRODUCERS`].
#[derive(Clone, Copy, Debug)]
pub struct SchedulerConfig {
    /// The places of the searches running at once across the three classes and of their reader threads: the cores the
    /// OS reports (at least 2), since each place keeps at most one thread on a core, so more places add no throughput
    /// and fewer leave cores idle while searches wait; `EASYHUB_SEARCH_SERVER_MAX_INFLIGHT` above 0 replaces it, within
    /// 1..=16 (`server_parallelism()`, config.rs:139-146, whose default of the available parallelism within 2..=8 held
    /// a many-core machine to 8).
    pub total: usize,
    /// The threads one stream reads on, its own and its readers', when it holds the only slot: Node's
    /// `server_parallelism()` default (the cores the OS reports within 2..=8), at most `total`. Every reader of a search
    /// hands its files over through the search's one window, so past this bound a lone search on a many-core machine
    /// spends more on that handover than its readers add; more searches at once each still get their even share of
    /// `total` below it.
    pub per_stream: usize,
    /// `interactive_reserve(total)` (config.rs:154-160, `EASYHUB_SEARCH_INTERACTIVE_RESERVE`, 1, at most `total`): the
    /// interactive searches that may run past `total` while one waits (scheduler.rs:292-298).
    pub interactive_reserve: usize,
    /// The bulk searches (inventories, fan-out passes) running at once: half of `total` (at least 1), so interactive and
    /// fuzzy searches always find the other half; `EASYHUB_SEARCH_SERVER_MAX_BULK_INFLIGHT` above 0 replaces it, at most
    /// `total` (`bulk_parallelism()`, config.rs:148-152, whose default of 2 held every session's inventories to two at
    /// once).
    pub bulk: usize,
    /// `queue_capacity()` (config.rs:162-169, `EASYHUB_SEARCH_SERVER_QUEUE_CAPACITY`, 2,048, within 1..=8,192): the
    /// searches that may wait.
    pub queue: usize,
    /// `priority_queue_reserve(queue)` (config.rs:171-181): the waiting places a bulk search may not take.
    pub priority_reserve: usize,
    /// `aimd_target()` and `aimd_increase_every()` (config.rs:109-125), which move the bulk window.
    pub aimd_target: Duration,
    pub aimd_increase_every: usize,
    /// The client's cancel grace ([`cancel_grace`]).
    pub grace: Duration,
    /// [`MAX_LOCAL_PRODUCERS`].
    pub local: usize,
    /// [`MAX_STUCK_PER_VOLUME`].
    pub stuck_per_volume: usize,
    /// [`MAX_STUCK_TOTAL`].
    pub stuck_total: usize,
}
impl SchedulerConfig {
    pub(super) fn from_env() -> Self {
        let available = std::thread::available_parallelism().map_or(2, |n| n.get());
        let total = positive_env("EASYHUB_SEARCH_SERVER_MAX_INFLIGHT").map_or_else(|| available.max(2), |n| n.clamp(1, 16));
        let queue = bounded_env("EASYHUB_SEARCH_SERVER_QUEUE_CAPACITY", 2_048, 1, 8_192);
        let priority_reserve = if queue <= 1 { 0 } else { bounded_env("EASYHUB_SEARCH_PRIORITY_QUEUE_RESERVE", queue.div_ceil(8).clamp(1, 64), 1, queue - 1) };
        Self {
            total,
            per_stream: available.clamp(2, 8).min(total),
            interactive_reserve: env_usize("EASYHUB_SEARCH_INTERACTIVE_RESERVE").unwrap_or(1).min(total),
            bulk: positive_env("EASYHUB_SEARCH_SERVER_MAX_BULK_INFLIGHT").unwrap_or((total / 2).max(1)).min(total),
            queue,
            priority_reserve,
            aimd_target: Duration::from_millis(bounded_env("EASYHUB_SEARCH_AIMD_TARGET_MS", 250, 10, 10_000) as u64),
            aimd_increase_every: bounded_env("EASYHUB_SEARCH_AIMD_INCREASE_EVERY", 8, 1, 1_024),
            grace: cancel_grace(),
            local: MAX_LOCAL_PRODUCERS,
            stuck_per_volume: MAX_STUCK_PER_VOLUME,
            stuck_total: MAX_STUCK_TOTAL,
        }
    }

    /// The given-up threads the process can ever hold: `stuck_total - 1` plus the producers that can run at once, 24 - 1
    /// plus `total` + 1 + 64 with the defaults (`total` the cores reported), as
    /// [`SchedulerConfig::max_stranded_per_volume`] counts them: a producer names any volume only while the process holds
    /// fewer than `stuck_total`.
    pub fn max_stranded_total(&self) -> usize {
        self.stuck_total - 1 + self.total + self.interactive_reserve + self.local
    }

    /// The given-up threads one volume can ever hold: `stuck_per_volume - 1` plus the producers that can run at once
    /// (`total + interactive_reserve + local`): 8 - 1 + `total` + 1 + 64 with the defaults. A producer
    /// names a volume as the one it reads on ([`Ticket::reading`], at its admission and before a call that reads on
    /// another, [`Producers::reading`]) only while that volume holds fewer than `stuck_per_volume`, under the lock its
    /// give-up is counted under; so given-up threads plus producers reading on the volume grow only by such a naming, to
    /// at most `stuck_per_volume - 1` plus every producer, and a give-up moves one from the second to the first. A
    /// content search's reader threads are counted as producers are: each takes a place of `total`, only while its
    /// volume holds fewer than `stuck_per_volume` ([`Producers::read_places`]), and each is a given-up thread of its own
    /// ([`Producers::give_up`]).
    pub fn max_stranded_per_volume(&self) -> usize {
        self.stuck_per_volume - 1 + self.total + self.interactive_reserve + self.local
    }

    /// `queue_admission_capacity` (config.rs:183-193): a bulk search is queued while fewer than the capacity less the
    /// priority reserve wait, any other while fewer than the capacity wait (scheduler.rs:234-247).
    pub(super) fn admission(&self, class: SearchClass) -> usize {
        if class == SearchClass::Bulk { self.queue.saturating_sub(self.priority_reserve).max(1) } else { self.queue }
    }
}
/// serve_search/config.rs `bounded_env_usize` (:39-45) and `positive_env_usize` (:49-54).
pub(super) fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|raw| raw.parse::<usize>().ok())
}
pub(super) fn bounded_env(name: &str, default: usize, min: usize, max: usize) -> usize {
    env_usize(name).unwrap_or(default).clamp(min, max)
}
pub(super) fn positive_env(name: &str) -> Option<usize> {
    env_usize(name).filter(|n| *n > 0)
}
/// `cancelGraceMs()` (native-search-client.mjs:489-493): `EASYHUB_SEARCH_CANCEL_GRACE_MS` when it is a number above 0
/// (whole milliseconds, at least 1), else [`CLOSE_GRACE`].
pub(super) fn cancel_grace() -> Duration {
    std::env::var("EASYHUB_SEARCH_CANCEL_GRACE_MS")
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .map_or(CLOSE_GRACE, |ms| Duration::from_millis(ms.floor().max(1.0) as u64))
}
/// Every stream's producer threads, process-wide, as one Node process has one search server.
pub(super) static PRODUCERS: LazyLock<Arc<Producers>> = LazyLock::new(|| Arc::new(Producers::new(SchedulerConfig::from_env())));
/// The stream producer threads alive now, process-wide ([`Producers`]).
pub fn producer_counts() -> ProducerCounts {
    PRODUCERS.counts()
}
/// What [`Producers`] counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProducerCounts {
    /// Producers holding a slot: started, or admitted and about to start, and neither ended nor given up.
    pub live: usize,
    /// Of those, the ones their stream has let go of (closed, or dropped, a `close` cut short included) that are still
    /// running: a thread held in a blocking OS call (a directory read, an open or a read on a dead network share, a
    /// pipe) whose call is being cancelled ([`cancel_io`]). Each ends when its call returns, or is given up once the
    /// cancel grace has passed ([`Producers::give_up`]); nothing waits for it.
    pub abandoned: usize,
    /// Streams waiting for a slot, no thread yet.
    pub waiting: usize,
    /// Producer threads given up that have not ended, over every volume: each held a call the cancel did not end within
    /// its grace, holds no slot, and ends by itself if its call ever returns. Not a counter: each such thread holds a
    /// mark of its volume ([`Ticket::stuck`]) until it ends, and these are the marks alive.
    pub stalled: usize,
}
/// A stream's place in its [`Producers`]: its state ([`WAITING`] to [`ENDED`]), the server class whose slot it takes
/// (`None`: a walk Node does not send to its server), and when it was queued and started, the samples the bulk window
/// moves by (scheduler.rs `execute_scheduled_search`, :447-489).
pub(super) struct Ticket {
    pub(super) state: AtomicU8,
    pub(super) class: Option<SearchClass>,
    pub(super) queued_at: Instant,
    pub(super) started_at: OnceLock<Instant>,
    /// The stream's root, the volume it was admitted by when made, and Node's name for its request ([`Origin`]).
    pub(super) root: PathBuf,
    pub(super) volume: String,
    pub(super) search: &'static str,
    /// The volume its producer reads on now ([`Producers::reading`]), changed under the scheduler's lock: set at its
    /// admission, then named by the producer before a call that reads on another; a give-up charges it.
    pub(super) reading: Mutex<Option<String>>,
    /// Its refusal at admission ([`admit`]): it never started.
    pub(super) refused: OnceLock<FsErrorKind>,
    /// Set at admission when its root's last-found volume would refuse it but may have changed: its producer tells it
    /// afresh before anything else ([`Volumes::start`], [`Stuck::admission`]).
    pub(super) retell: AtomicBool,
    /// The scheduler the producer's end is reported to, taken by whichever comes first: the end of the producer's
    /// threads ([`Started`]), which reports it, or its give-up ([`Producers::give_up`]), which settles everything at
    /// once. A given-up thread so holds no reference to the scheduler, and its end touches nothing of it.
    pub(super) owner: Mutex<Option<Arc<Producers>>>,
    /// Set when the producer is given up: its volume's mark ([`Volume`]), dropped when its thread ends, which is how the
    /// volume's count of given-up threads falls.
    pub(super) stuck: Mutex<Option<Arc<()>>>,
    /// Notified when the scheduler admits this stream ([`admit`]): only the stream given the slot wakes, however many
    /// wait.
    pub(super) admitted: Notify,
    /// The threads its search reads files on besides its own while they run ([`Parallel`]): cancelled with its own
    /// thread ([`cancel_io`]), and each counted as a given-up thread when it is given up.
    pub(super) readers: Mutex<Vec<ReaderThread>>,
    /// Its place in the streams made, in order ([`probe::answer_order`]).
    #[cfg(feature = "count-jobs")]
    pub(super) seq: u64,
}
/// A reader thread of a parallel search ([`Parallel`]), from its place's taking ([`Producers::read_places`]) until its
/// end ([`ReaderEnd`]), which drops this: its handle, its interrupt and, once given up, its volume's mark.
pub(super) struct ReaderThread {
    pub(super) id: usize,
    /// Set once started.
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
    pub(super) interrupt: Option<Arc<cancel_io::Interrupt>>,
    /// Set when its producer is given up while it runs ([`Producers::give_up`]): its place is free, and it is counted
    /// on the volume it reads on until it ends, as a given-up producer thread is ([`Volume`]).
    pub(super) mark: Option<Arc<()>>,
}
impl Ticket {
    /// The ticket of a stream with a producer, reported to `owner`.
    pub(super) fn new(origin: Origin, owner: &Arc<Producers>) -> Arc<Self> {
        let Origin { server, root, volume, search } = origin;
        Arc::new(Self {
            state: AtomicU8::new(ENDED),
            class: server,
            queued_at: Instant::now(),
            started_at: OnceLock::new(),
            root,
            volume,
            search,
            reading: Mutex::new(None),
            refused: OnceLock::new(),
            retell: AtomicBool::new(false),
            owner: Mutex::new(Some(owner.clone())),
            stuck: Mutex::new(None),
            admitted: Notify::new(),
            readers: Mutex::new(Vec::new()),
            #[cfg(feature = "count-jobs")]
            seq: probe::stream_made(),
        })
    }

    /// Its producer is about to make a call that reads on `volume` ([`Producers::reading`]); `Err(None)` once it was given
    /// up (its scheduler is no longer its own): it stops.
    pub(super) fn read_on(&self, volume: &str) -> Result<(), Option<FsErrorKind>> {
        let owner = locked(&self.owner).clone();
        owner.map_or(Err(None), |producers| producers.reading(self, volume))
    }

    /// The ticket of a stream that is one item, no producer.
    pub(super) fn detached() -> Arc<Self> {
        Arc::new(Self {
            state: AtomicU8::new(ENDED),
            class: None,
            queued_at: Instant::now(),
            started_at: OnceLock::new(),
            root: PathBuf::new(),
            volume: String::new(),
            search: CONTENT,
            reading: Mutex::new(None),
            refused: OnceLock::new(),
            retell: AtomicBool::new(false),
            owner: Mutex::new(None),
            stuck: Mutex::new(None),
            admitted: Notify::new(),
            readers: Mutex::new(Vec::new()),
            #[cfg(feature = "count-jobs")]
            seq: u64::MAX,
        })
    }
}
/// The scheduler's state (scheduler.rs `SchedulerState`, :58-74): the waiting streams of each class in arrival order,
/// the running ones of each class (interactive, fuzzy, bulk) and the bulk window, beside the walks Node does not queue.
pub(super) struct Sched {
    pub(super) counts: ProducerCounts,
    pub(super) interactive: VecDeque<Arc<Ticket>>,
    pub(super) fuzzy: VecDeque<Arc<Ticket>>,
    pub(super) bulk: VecDeque<Arc<Ticket>>,
    pub(super) local: VecDeque<Arc<Ticket>>,
    pub(super) inflight: [usize; 3],
    /// The places of content searches' reader threads, counted with `inflight` against `total` ([`Producers::read_places`]).
    pub(super) readers: usize,
    /// The number the next reader place is noted by ([`ReaderThread::id`]).
    pub(super) next_reader: usize,
    pub(super) local_live: usize,
    pub(super) bulk_window: usize,
    pub(super) healthy_completions: usize,
    /// The given-up threads of each volume holding any.
    pub(super) volumes: std::collections::HashMap<String, Volume>,
    /// Node's name for the request of the latest producer given up, which a refusal for the process-wide bound names.
    pub(super) last: &'static str,
}
impl Sched {
    /// `queue_depth()` (scheduler.rs:93-100): the searches waiting across the three classes.
    pub(super) fn queue_depth(&self) -> usize {
        self.interactive.len() + self.fuzzy.len() + self.bulk.len()
    }

    pub(super) fn queue(&mut self, class: Option<SearchClass>) -> &mut VecDeque<Arc<Ticket>> {
        match class {
            Some(SearchClass::Interactive) => &mut self.interactive,
            Some(SearchClass::Fuzzy) => &mut self.fuzzy,
            Some(SearchClass::Bulk) => &mut self.bulk,
            None => &mut self.local,
        }
    }
}
/// What a refusal reads of the given-up threads, under the scheduler's lock.
#[derive(Clone, Copy)]
pub(super) struct Stuck<'a> {
    pub(super) config: &'a SchedulerConfig,
    pub(super) volumes: &'a std::collections::HashMap<String, Volume>,
    pub(super) last: &'static str,
}
impl Stuck<'_> {
    /// Node's answer naming the request `last` and the cancel grace.
    pub(super) fn answer(&self, last: &'static str) -> FsErrorKind {
        let grace_ms = u64::try_from(self.config.grace.as_millis()).unwrap_or(u64::MAX);
        FsErrorKind::CancelStalled { search: last.to_owned(), grace_ms }
    }

    /// The refusal of a stream that would read on `volume`: once the process holds [`SchedulerConfig::stuck_total`]
    /// given-up threads, whatever the volume, naming the latest one's request; else once `volume` holds
    /// [`SchedulerConfig::stuck_per_volume`], naming its latest one's.
    pub(super) fn on(&self, volume: &str) -> Option<FsErrorKind> {
        if self.volumes.values().map(Volume::stuck).sum::<usize>() >= self.config.stuck_total {
            return Some(self.answer(self.last));
        }
        let volume = self.volumes.get(volume).filter(|v| v.stuck() >= self.config.stuck_per_volume)?;
        Some(self.answer(volume.last))
    }

    pub(super) fn admission(&self, ticket: &Ticket) -> Result<bool, FsErrorKind> {
        if let Some(refusal) = self.on(&telling(&ticket.root)) {
            return Err(refusal);
        }
        let known = locked(&KNOWN).get(&ticket.root).map(|known| (known.volume.clone(), known.fixed));
        let (volume, fixed) = known.unwrap_or_else(|| (ticket.volume.clone(), false));
        let Some(refusal) = self.on(&volume) else { return Ok(false) };
        if !fixed {
            return Ok(true);
        }
        #[cfg(unix)]
        {
            let now = unix_io::volume_of(&ticket.root);
            if now != volume {
                return self.on(&now).map_or(Ok(false), Err);
            }
        }
        Err(refusal)
    }
}
/// Moves waiting streams of one queue to running while the queue's own count stays under `limit` and the total under
/// `ceiling` (scheduler.rs `admit_class`, :360-377). One refused ([`Stuck::admission`]) is answered instead, its refusal
/// its one item, and takes no slot; one admitted reads on its root's telling ([`Ticket::reading`], [`telling`]).
pub(super) fn admit(
    queue: &mut VecDeque<Arc<Ticket>>,
    inflight: &mut usize,
    (limit, ceiling): (usize, usize),
    total: &mut usize,
    counts: &mut ProducerCounts,
    stuck: Stuck<'_>,
) {
    while *inflight < limit && *total < ceiling {
        let Some(ticket) = queue.pop_front() else { break };
        counts.waiting -= 1;
        let retell = match stuck.admission(&ticket) {
            Ok(retell) => retell,
            Err(refusal) => {
                ticket.state.store(ENDED, Ordering::SeqCst);
                let _ = ticket.refused.set(refusal);
                #[cfg(feature = "count-jobs")]
                probe::answered(ticket.seq);
                ticket.admitted.notify_one();
                continue;
            }
        };
        *inflight += 1;
        *total += 1;
        counts.live += 1;
        ticket.retell.store(retell, Ordering::SeqCst);
        *locked(&ticket.reading) = Some(telling(&ticket.root));
        ticket.state.store(RUNNING, Ordering::SeqCst);
        ticket.admitted.notify_one();
    }
}
/// The producer threads of a set of streams, admitted as Node's search server admits its searches ([`SchedulerConfig`]).
/// A stream's state moves through [`WAITING`] (queued), [`RUNNING`] (a slot is its), [`RELEASED`] (its stream let go of
/// it while it ran: abandoned until it ends), [`STALLED`] (given up: its slot back, its thread running on) and [`ENDED`];
/// the counts change with it, under one lock, whichever of the stream (close, drop), the canceller (the grace) and the
/// thread (its end) gets there first.
pub struct Producers {
    pub(super) config: SchedulerConfig,
    pub(super) sched: Mutex<Sched>,
    /// Notified on every change of the counts.
    pub(super) changed: Notify,
    /// Whether a search waits for a slot, set at each dispatch: the readers of running searches give their places back
    /// meanwhile ([`Window::take`]). Read without the scheduler's lock, which a reader never takes.
    pub(super) crowded: Arc<AtomicBool>,
    /// The windows of the parallel searches, woken when a search starts waiting ([`Producers::dispatch`]).
    pub(super) windows: Mutex<Vec<std::sync::Weak<dyn Crew>>>,
    /// The reader threads ever started ([`Readers::spawn`]).
    #[cfg(test)]
    pub(super) readers_started: AtomicUsize,
    /// The helper threads of walks ever started ([`tree::Tree`]).
    #[cfg(test)]
    pub(super) helpers_started: AtomicUsize,
}
impl Producers {
    pub(super) fn new(config: SchedulerConfig) -> Self {
        Self {
            crowded: Arc::new(AtomicBool::new(false)),
            windows: Mutex::new(Vec::new()),
            #[cfg(test)]
            readers_started: AtomicUsize::new(0),
            #[cfg(test)]
            helpers_started: AtomicUsize::new(0),
            config,
            sched: Mutex::new(Sched {
                counts: ProducerCounts::default(),
                interactive: VecDeque::new(),
                fuzzy: VecDeque::new(),
                bulk: VecDeque::new(),
                local: VecDeque::new(),
                inflight: [0; 3],
                readers: 0,
                next_reader: 0,
                local_live: 0,
                bulk_window: config.bulk.max(1),
                healthy_completions: 0,
                volumes: std::collections::HashMap::new(),
                last: CONTENT,
            }),
            changed: Notify::new(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Sched> {
        locked(&self.sched)
    }

    pub(super) fn counts(&self) -> ProducerCounts {
        let s = self.lock();
        ProducerCounts { stalled: s.volumes.values().map(Volume::stuck).sum(), ..s.counts }
    }

    /// Places for at most `wanted` threads `ticket`'s stream reads on besides its own, noted on it ([`ReaderThread`]):
    /// the free ones, up to its share of the capacity, which is `total` divided evenly among the streams holding a slot
    /// (rounded up, its own thread's place included) and at most [`SchedulerConfig::per_stream`], so a stream that asks
    /// first leaves the others theirs. None while a
    /// search waits for a slot, or while the volume it reads on holds as many given-up threads as one may.
    pub(super) fn read_places(&self, ticket: &Ticket, wanted: usize) -> Vec<usize> {
        let mut s = self.lock();
        let reading = locked(&ticket.reading).clone().unwrap_or_default();
        let stuck = Stuck { config: &self.config, volumes: &s.volumes, last: s.last };
        if ticket.state.load(Ordering::SeqCst) != RUNNING || s.queue_depth() > 0 || stuck.on(&reading).is_some() {
            return Vec::new();
        }
        let inflight = s.inflight.iter().sum::<usize>();
        let share = self.config.total.div_ceil((inflight + s.local_live).max(1)).min(self.config.per_stream).saturating_sub(1);
        let mut readers = locked(&ticket.readers);
        let free = self.config.total.saturating_sub(inflight + s.readers).min(share.saturating_sub(readers.len())).min(wanted);
        s.readers += free;
        let first = s.next_reader;
        s.next_reader += free;
        (first..first + free).inspect(|&id| readers.push(ReaderThread { id, thread: None, interrupt: None, mark: None })).collect()
    }

    /// `crew`'s threads are told when a search starts waiting ([`Producers::dispatch`]).
    pub(super) fn watch(&self, crew: Arc<dyn Crew>) {
        let mut crews = locked(&self.windows);
        crews.retain(|crew| crew.strong_count() > 0);
        crews.push(Arc::downgrade(&crew));
    }

    /// Reader `id` of `ticket` ended: its place is free unless it was given up (freed then), and its note, with its
    /// handle, its interrupt and its mark, is dropped.
    pub(super) fn reader_ended(&self, ticket: &Ticket, id: usize) {
        let mut s = self.lock();
        let ended = {
            let mut readers = locked(&ticket.readers);
            readers.iter().position(|reader| reader.id == id).map(|at| readers.swap_remove(at))
        };
        if ended.as_ref().is_some_and(|reader| reader.mark.is_none()) {
            s.readers -= 1;
        }
        self.dispatch(&mut s);
        drop(s);
        drop(ended);
        self.changed.notify_waiters();
    }

    pub(super) fn enqueue(&self, ticket: &Arc<Ticket>, full: bool) -> Result<bool, FsErrorKind> {
        let mut s = self.lock();
        (Stuck { config: &self.config, volumes: &s.volumes, last: s.last }).admission(ticket).inspect_err(|_| {
            #[cfg(feature = "count-jobs")]
            probe::answered(ticket.seq);
        })?;
        if let Some(class) = ticket.class
            && (full || s.queue_depth() >= self.config.admission(class))
        {
            #[cfg(feature = "count-jobs")]
            probe::answered(ticket.seq);
            return Err(FsErrorKind::Saturated);
        }
        ticket.state.store(WAITING, Ordering::SeqCst);
        s.queue(ticket.class).push_back(ticket.clone());
        s.counts.waiting += 1;
        self.dispatch(&mut s);
        drop(s);
        self.changed.notify_waiters();
        Ok(ticket.state.load(Ordering::SeqCst) == RUNNING)
    }

    /// Gives free slots to waiting streams as the server's dispatcher does, one pass per change (scheduler.rs
    /// `dispatch_searches`, :379-421): interactive ones first, up to `total` and the interactive reserve while one waits
    /// (`interactive_dispatch_ceiling`, :292-298), then fuzzy ones up to `total`, then bulk ones up to `total` within the
    /// adaptive bulk limit (`adaptive_bulk_limit`, :300-307: the window, one while an interactive search runs or waits);
    /// then the walks Node does not queue, up to [`SchedulerConfig::local`].
    ///
    /// The server's dispatcher is a thread of its own, so a burst can queue several searches before it runs: here each is
    /// dispatched as it arrives, which is the server's admission when its dispatcher keeps up.
    pub(super) fn dispatch(&self, s: &mut Sched) {
        let c = &self.config;
        // Content searches' reader threads take places in the same capacity ([`Producers::read_places`]).
        let mut total = s.inflight.iter().sum::<usize>() + s.readers;
        let ceiling = c.total + if s.interactive.is_empty() { 0 } else { c.interactive_reserve };
        let stuck = Stuck { config: c, volumes: &s.volumes, last: s.last };
        admit(&mut s.interactive, &mut s.inflight[0], (c.total + c.interactive_reserve, ceiling), &mut total, &mut s.counts, stuck);
        admit(&mut s.fuzzy, &mut s.inflight[1], (c.total, c.total), &mut total, &mut s.counts, stuck);
        let adaptive = c.bulk.min(s.bulk_window.max(1));
        let bulk = if s.inflight[0] > 0 || !s.interactive.is_empty() { adaptive.min(1) } else { adaptive };
        admit(&mut s.bulk, &mut s.inflight[2], (bulk, c.total), &mut total, &mut s.counts, stuck);
        let mut walks = s.local_live;
        admit(&mut s.local, &mut s.local_live, (c.local, c.local), &mut walks, &mut s.counts, stuck);
        // A search left waiting is not queued behind running ones: their readers give their places back as each
        // finishes its file, waking those waiting for one ([`Window::take`]). No lock a reader holds is taken here
        // under another: a window's is taken only after the scheduler's and the list's.
        let crowded = s.queue_depth() > 0;
        if !self.crowded.swap(crowded, Ordering::SeqCst) && crowded && s.readers > 0 {
            for crew in locked(&self.windows).iter().filter_map(std::sync::Weak::upgrade) {
                crew.wake();
            }
        }
    }

    pub(super) fn reading(&self, ticket: &Ticket, volume: &str) -> Result<(), Option<FsErrorKind>> {
        let s = self.lock();
        if !matches!(ticket.state.load(Ordering::SeqCst), RUNNING | RELEASED) {
            return Err(None);
        }
        let mut reading = locked(&ticket.reading);
        if volume.is_empty() || reading.as_deref() == Some(volume) {
            return Ok(());
        }
        if let Some(refusal) = (Stuck { config: &self.config, volumes: &s.volumes, last: s.last }).on(volume) {
            return Err(Some(refusal));
        }
        *reading = Some(volume.to_owned());
        Ok(())
    }

    /// `ticket`'s slot is free.
    pub(super) fn free(s: &mut Sched, ticket: &Ticket) {
        s.counts.live -= 1;
        match ticket.class {
            Some(class) => s.inflight[class_index(class)] -= 1,
            None => s.local_live -= 1,
        }
    }

    /// `ticket`'s stream lets go of its producer: one waiting leaves its queue, one admitted that never started gives its
    /// slot back, and one running is abandoned until it ends or is given up, its blocking OS call, if it is in one,
    /// cancelled through `thread` and its `interrupt` ([`cancel_io`]).
    pub(super) fn release(self: &Arc<Self>, ticket: &Arc<Ticket>, thread: Option<std::thread::JoinHandle<()>>, interrupt: Option<Arc<cancel_io::Interrupt>>) {
        let mut s = self.lock();
        match (ticket.state.load(Ordering::SeqCst), thread) {
            (RUNNING, Some(thread)) => {
                ticket.state.store(RELEASED, Ordering::SeqCst);
                s.counts.abandoned += 1;
                drop(s);
                self.changed.notify_waiters();
                cancel_io::until_ended(thread, interrupt, ticket.clone(), self.clone());
                return;
            }
            (RUNNING, None) => {
                ticket.state.store(ENDED, Ordering::SeqCst);
                Self::free(&mut s, ticket);
            }
            (WAITING, _) => {
                ticket.state.store(ENDED, Ordering::SeqCst);
                s.queue(ticket.class).retain(|t| !Arc::ptr_eq(t, ticket));
                s.counts.waiting -= 1;
            }
            _ => return,
        }
        self.dispatch(&mut s);
        drop(s);
        self.changed.notify_waiters();
    }

    pub(super) fn give_up(&self, ticket: &Ticket) {
        let mut s = self.lock();
        if ticket.state.load(Ordering::SeqCst) != RELEASED {
            return;
        }
        let charged = locked(&ticket.reading).clone().unwrap_or_else(|| ticket.volume.clone());
        // A volume whose given-up threads all ended is forgotten, so the volumes kept are the ones holding any.
        s.volumes.retain(|_, volume| volume.stuck() > 0);
        let volume = s.volumes.entry(charged).or_insert_with(|| Volume { marks: Arc::new(()), last: ticket.search });
        *locked(&ticket.stuck) = Some(volume.marks.clone());
        let mut readers = locked(&ticket.readers);
        if locked(&ticket.owner).take().is_none() {
            locked(&ticket.stuck).take();
            return;
        }
        #[cfg(test)]
        pause::at(&ticket.root, pause::Point::GiveUpOwnerTaken, &ticket.root);
        // Each reader thread still running is a given-up thread too, counted on the same volume (every call of a
        // parallel search reads on it, [`Volumes::single`]) until it ends; its place is free.
        let mut marked = 0;
        for reader in readers.iter_mut().filter(|reader| reader.mark.is_none()) {
            reader.mark = Some(volume.marks.clone());
            marked += 1;
        }
        drop(readers);
        volume.last = ticket.search;
        s.readers -= marked;
        s.last = ticket.search;
        ticket.state.store(STALLED, Ordering::SeqCst);
        s.counts.abandoned -= 1;
        Self::free(&mut s, ticket);
        s.bulk_window = self.config.bulk.max(1);
        s.healthy_completions = 0;
        self.dispatch(&mut s);
        drop(s);
        self.changed.notify_waiters();
    }

    /// `ticket`'s producer threads ended while the scheduler was theirs (it was not given up): its slot is free.
    pub(super) fn end(&self, ticket: &Ticket) {
        let mut s = self.lock();
        if ticket.state.swap(ENDED, Ordering::SeqCst) == RELEASED {
            s.counts.abandoned -= 1;
        }
        Self::free(&mut s, ticket);
        #[cfg(feature = "count-jobs")]
        probe::answered(ticket.seq);
        if ticket.class.is_some() {
            self.observe(&mut s, ticket);
        }
        self.dispatch(&mut s);
        drop(s);
        self.changed.notify_waiters();
    }

    /// The bulk window after a search ends (scheduler.rs `observe_scheduler_latency`, :324-357): halved after a search
    /// that waited past the AIMD target, widened by one after `aimd_increase_every` quick admissions in a row while no
    /// interactive search waits. A search's time to run is not read: it grows with the tree it walks, so it tells how
    /// large the tree is, not how loaded the scheduler is (read, it held every large tree's inventories to one at a time).
    pub(super) fn observe(&self, s: &mut Sched, ticket: &Ticket) {
        let started = ticket.started_at.get().copied().unwrap_or(ticket.queued_at);
        let queued = started.saturating_duration_since(ticket.queued_at);
        let (target, bulk) = (self.config.aimd_target, self.config.bulk);
        if queued > target {
            s.bulk_window = s.bulk_window.max(1).div_ceil(2);
            s.healthy_completions = 0;
        } else if queued <= target / 4 && s.interactive.is_empty() && s.bulk_window < bulk {
            s.healthy_completions += 1;
            if s.healthy_completions >= self.config.aimd_increase_every {
                s.bulk_window = (s.bulk_window + 1).min(bulk);
                s.healthy_completions = 0;
            }
        } else {
            s.healthy_completions = 0;
        }
    }
}
pub(super) struct Started {
    pub(super) ticket: Arc<Ticket>,
    pub(super) _done: oneshot::Sender<()>,
}
/// A producer thread's share of its [`Started`].
pub(super) type Hold = Arc<Started>;
impl Drop for Started {
    fn drop(&mut self) {
        let owner = locked(&self.ticket.owner).take();
        if let Some(producers) = owner {
            producers.end(&self.ticket);
        }
        drop(locked(&self.ticket.stuck).take());
        #[cfg(feature = "count-jobs")]
        probe::ended();
    }
}
/// A stream's producer: runs on a thread of its own, the stream's thread, until it is done or stopped.
pub(super) trait Produce<T>: Send {
    /// Sends every item through `out`; returns once done, once `out` refuses an item, or at a check that finds the
    /// stream stopped. `hold` is the producer's slot: a thread the producer starts holds a clone of it.
    fn run(self: Box<Self>, out: Out<T>, hold: Hold);
}
