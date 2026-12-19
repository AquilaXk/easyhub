//! Walk and text search production: listing, scanning and settling files.

use super::*;

/// A text search's scan ([`Searching`]), on a thread of its own. Its end, however it ends, ends the serving thread's
/// wait ([`IoLink::finish`]).
pub(super) struct Scan {
    pub(super) searcher: Searcher,
    pub(super) left: Option<usize>,
    pub(super) first_per_file: bool,
    pub(super) summary: bool,
    pub(super) link: Arc<IoLink>,
    /// How it reads on several threads once the tree proves large; `None`: never.
    pub(super) parallel: Option<Parallel>,
    #[cfg(feature = "count-jobs")]
    pub(super) root: PathBuf,
    #[cfg(feature = "count-jobs")]
    pub(super) _live: probe::Live,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.link.finish();
    }
}

/// `request`'s walk: the walker runs on its own thread, at most [`QUEUE`] entries and [`QUEUE_BYTES`] ahead of the
/// consumer (see [`Streamed`]).
pub(super) fn walk_stream(request: &WalkRequest) -> Streamed<DirEntry> {
    let root = request.root.as_path();
    let walking = match walking(request, Box::new(tree::RealDirs)) {
        Ok(walking) => Box::new(walking),
        Err(error) => return failed(error),
    };
    #[cfg(feature = "replay-controls")]
    let full = request.server.is_some() && deadline_script::queue_full(root);
    #[cfg(not(feature = "replay-controls"))]
    let full = false;
    // A find's inventory is Node's fuzzy request, a glob's (and a walk Node makes itself) a file inventory.
    let search = if request.server == Some(SearchClass::Fuzzy) { "fuzzy" } else { "file inventory" };
    streamed(&PRODUCERS, walking, Deadline::default(), Origin::new(request.server, root, search), full)
}
/// `request`'s text search (`summary`: a row per file, [`FileService::search_summary`]): the search runs on its own
/// thread, at most [`QUEUE`] matches and [`QUEUE_BYTES`] ahead of the consumer (see [`Streamed`]).
pub(super) fn search_stream(request: &SearchRequest, summary: bool) -> Streamed<SearchMatch> {
    let walked = match text_listing(request, Box::new(tree::RealDirs)) {
        Ok(walked) => walked,
        Err(error) => return failed(error),
    };
    search_with_output(&PRODUCERS, request, walked, Box::new(open_to_search), summary, Some(Arc::new(open_to_search)))
}

/// A walk request's walk, its entries listed through `dirs` ([`tree`]).
pub(super) fn walking(request: &WalkRequest, dirs: Box<dyn tree::Dirs>) -> Result<Walking, FsError> {
    let root = request.root.as_path();
    let mut builder = WalkBuilder::new(root);
    builder.overrides(overrides_for(root, Vec::new()).map_err(|error| invalid_pattern(&error, root))?);
    ignore_rules(&mut builder, request.respect_ignore, request.require_git);
    let prune = request.prune.iter().map(|p| p.as_path().to_path_buf()).collect();
    let rules = tree::Rules::new(root, &mut builder, !request.include_hidden, prune);
    let max_depth = request.descent.max_depth.or((!request.recursive).then_some(1));
    let volumes = Volumes::shared(root);
    let walk = tree::Tree::new(root, rules, max_depth, dirs, volumes.clone())
        .bare(request.descent.bare.clone(), request.descent.bare_dotted)
        .guard(request.descent.guard.as_ref())
        .map_err(|error| plain(FsErrorKind::InvalidPattern { message: error.to_string() }, root))?;
    Ok(Walking { walk, volumes, root: root.to_path_buf(), include_dirs: request.include_dirs })
}
/// A text search's walk, its entries listed through `dirs` ([`tree`]): siblings in name order, depth first, so the
/// files come in `PathBuf` order, the order Node's server answers in, each searched as the walk reaches it.
pub(super) fn text_listing(request: &SearchRequest, dirs: Box<dyn tree::Dirs>) -> Result<Walked, FsError> {
    let root = request.root.as_path();
    // The excludes are overrides; the includes only choose among the files the ignore rules let through. A whitelist
    // override would list a gitignored file its glob names, which the ignore rules exist to hide.
    let globs = request.exclude_globs.iter().map(|g| format!("!{g}")).collect();
    let mut builder = WalkBuilder::new(root);
    builder.overrides(overrides_for(root, globs).map_err(|error| invalid_pattern(&error, root))?);
    let includes = include_matcher(root, &request.include_globs).map_err(|error| invalid_pattern(&error, root))?;
    // Node's grep leaves `--no-require-git` off: a `.gitignore` outside a repository is not read.
    ignore_rules(&mut builder, request.respect_ignore, true);
    let rules = tree::Rules::new(root, &mut builder, !request.include_hidden, Vec::new());
    let walk_root = root.to_path_buf();
    let volumes = Volumes::shared(root);
    // A refused call is the search's answer; a call after the producer was given up ends the walk.
    let listing: Listing = Box::new(tree::Tree::new(root, rules, None, dirs, volumes.clone()).alone().map_while(move |item| match item {
        Ok(entry) => {
            Some(Ok((entry.kind == EntryKind::File && includes.as_ref().is_none_or(|g| g.matched(&entry.path, false).is_ignore())).then_some(entry.path)))
        }
        Err(error) => match halt_of(&error) {
            Some(Halt::Refused(refusal)) => Some(Err(FsError::new(refusal.clone(), None))),
            Some(_) => None,
            None => Some(Err(io_error(&error, &walk_root))),
        },
    }));
    Ok(Walked { listing, volumes })
}
/// A text search's walk ([`text_listing`]) and the volumes it names its calls on ([`Volumes`]).
pub(super) struct Walked {
    pub(super) listing: Listing,
    pub(super) volumes: SharedVolumes,
}
/// `request`'s search of the files `listing` names, each read through `open`, its producer counted in `producers`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn search_over(
    producers: &Arc<Producers>,
    request: &SearchRequest,
    listing: Listing,
    open: Opener,
) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
    search_with(producers, request, Walked { listing, volumes: Volumes::shared(request.root.as_path()) }, open)
}
/// [`search_over`] of a walk that names the volumes of its calls ([`Walked`], [`Volumes`]).
pub(super) fn search_with(
    producers: &Arc<Producers>,
    request: &SearchRequest,
    walked: Walked,
    open: Opener,
) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
    Box::new(search_with_output(producers, request, walked, open, false, None))
}

/// [`search_with`] of a summary (`summary`: a row per file) or not, its files read through `parallel` on several
/// threads too once the tree proves large ([`Parallel`]; `None`: on the stream's thread alone).
pub(super) fn search_with_output(
    producers: &Arc<Producers>,
    request: &SearchRequest,
    Walked { listing, volumes }: Walked,
    open: Opener,
    summary: bool,
    parallel: Option<SharedOpener>,
) -> Streamed<SearchMatch> {
    // A pattern that does not parse is reported with the parser's own text, as Node shows it.
    let matcher = match compile(request) {
        Ok(m) => m,
        Err(message) => {
            return failed(FsError::new(FsErrorKind::InvalidPattern { message }, Some(request.root.clone())));
        }
    };
    let searching = Searching {
        matcher,
        // The server's searcher (serve_search/matching.rs:164-176), its heap limit included: a line its buffer cannot hold
        // within `search_heap_bytes()` fails the file's search.
        searcher: SearcherBuilder::new()
            .line_number(true)
            .multi_line(request.multiline)
            .heap_limit(Some(search_heap_bytes()))
            .binary_detection(if request.binary_as_text { BinaryDetection::none() } else { BinaryDetection::quit(b'\x00') })
            .build(),
        listing,
        open,
        parallel,
        left: request.limit,
        first_per_file: request.first_per_file,
        summary,
        volumes,
        #[cfg(feature = "count-jobs")]
        root: request.root.as_path().to_path_buf(),
        #[cfg(feature = "count-jobs")]
        _live: probe::Live::new(request.root.as_path()),
    };
    let origin = || Origin::new(Some(request.class), request.root.as_path(), CONTENT);
    #[cfg(feature = "replay-controls")]
    let after_files = match deadline_script::for_root(request.root.as_path()) {
        Some(deadline_script::Script::Silent) => {
            return streamed(producers, Box::new(deadline_script::Silent { _search: Box::new(searching) }), Deadline::default(), origin(), false);
        }
        Some(deadline_script::Script::Stuck) => {
            // Told now, so the held search is admitted, and given up, on its root's volume however soon its caller lets
            // go of it (a replay's timers pass at once).
            if let Some((volume, fixed)) = root_volume_id(request.root.as_path()) {
                remember_volume(request.root.as_path(), (&volume, fixed));
            }
            let held = deadline_script::Held { root: request.root.as_path().to_path_buf() };
            return streamed(producers, Box::new(held), Deadline::default(), origin(), false);
        }
        Some(deadline_script::Script::QueueFull) => return streamed(producers, Box::new(searching), Deadline::default(), origin(), true),
        Some(deadline_script::Script::Unpassed) => return streamed(producers, Box::new(searching), Deadline::default(), origin(), false),
        Some(deadline_script::Script::AfterFiles(n)) => Some(n),
        None => None,
    };
    #[cfg(feature = "replay-controls")]
    let deadline = Deadline { at: request.deadline, after_files };
    #[cfg(not(feature = "replay-controls"))]
    let deadline = Deadline { at: request.deadline };
    streamed(producers, Box::new(searching), deadline, origin(), false)
}
/// serve_search/config.rs `search_heap_bytes()` (:82-89, `EASYHUB_SEARCH_HEAP_BYTES`, default 32 MiB, within
/// 1 MiB..=128 MiB): the heap a file's search may take for its line buffer (matching.rs:171). A line the buffer cannot
/// hold within it fails the file's search, so it also bounds what one line of a search holds in memory.
pub(super) fn search_heap_bytes() -> usize {
    bounded_env("EASYHUB_SEARCH_HEAP_BYTES", 32 << 20, 1 << 20, 128 << 20)
}

pub(super) struct Walking {
    pub(super) walk: tree::Tree,
    /// The volumes its producer reads on, shared with its walk ([`Volumes`]).
    pub(super) volumes: SharedVolumes,
    pub(super) root: PathBuf,
    pub(super) include_dirs: bool,
}
impl Produce<DirEntry> for Walking {
    fn run(self: Box<Self>, out: Out<DirEntry>, hold: Hold) {
        let out = &out;
        let refused = |refusal: Option<FsErrorKind>| {
            if let Some(refusal) = refusal {
                out.send(Err(FsError::new(refusal, None)));
            }
        };
        let started = {
            let mut volumes = locked(&self.volumes);
            volumes.bind(&hold);
            volumes.start()
        };
        if let Err(refusal) = started {
            return refused(refusal);
        }
        let mut walk = self.walk;
        loop {
            if out.ctl.stopped() {
                return;
            }
            let Some(item) = walk.next() else { return };
            let sent = match item {
                Ok(entry) if entry.depth == 0 => true,
                Ok(entry) => {
                    if entry.kind == EntryKind::Dir && !self.include_dirs {
                        continue;
                    }
                    let Some(path) = AbsPath::new(entry.path) else { continue };
                    out.send(Ok(DirEntry { path, kind: entry.kind }))
                }
                Err(error) => match halt_of(&error) {
                    Some(Halt::Refused(refusal)) => return refused(Some(refusal.clone())),
                    Some(_) => return,
                    None => out.send(Err(io_error(&error, &self.root))),
                },
            };
            if !sent {
                return;
            }
        }
    }
}
/// Why a searched file's read stopped short.
#[derive(Debug)]
pub(super) enum Halt {
    Stopped,
    Deadline,
    /// The file lies on a volume holding as many given-up threads as one may ([`Volumes`]): the search's answer.
    Refused(FsErrorKind),
}
impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Halt::Stopped => "search stopped",
            Halt::Deadline => "search deadline passed",
            Halt::Refused(_) => "the file's volume holds as many given-up reads as one may",
        })
    }
}
impl std::error::Error for Halt {}
pub(super) fn halt_of(error: &io::Error) -> Option<&Halt> {
    error.get_ref()?.downcast_ref::<Halt>()
}

pub(super) struct Searching {
    pub(super) matcher: Compiled,
    pub(super) searcher: Searcher,
    pub(super) listing: Listing,
    pub(super) open: Opener,
    /// Opens files on the threads it reads on besides its own once the tree proves large ([`Parallel`]).
    pub(super) parallel: Option<SharedOpener>,
    pub(super) left: Option<usize>,
    /// [`SearchRequest::first_per_file`].
    pub(super) first_per_file: bool,
    pub(super) summary: bool,
    /// The volumes its producer reads on, shared with its walk ([`Volumes`]).
    pub(super) volumes: SharedVolumes,
    #[cfg(feature = "count-jobs")]
    pub(super) root: PathBuf,
    #[cfg(feature = "count-jobs")]
    pub(super) _live: probe::Live,
}
impl Produce<SearchMatch> for Searching {
    fn run(self: Box<Self>, out: Out<SearchMatch>, hold: Hold) {
        let Searching {
            matcher,
            searcher,
            listing,
            open,
            parallel,
            left,
            first_per_file,
            summary,
            volumes,
            #[cfg(feature = "count-jobs")]
            root,
            #[cfg(feature = "count-jobs")]
            _live,
        } = *self;
        locked(&volumes).bind(&hold);
        let link = Arc::new(IoLink::default());
        let _ = out.ctl.link.set(link.clone());
        let failure = out.clone();
        #[cfg(feature = "count-jobs")]
        let found: Found = {
            let root = root.clone();
            Arc::new(move || probe::found(&root))
        };
        #[cfg(not(feature = "count-jobs"))]
        let found: Found = Arc::new(|| {});
        let scan = Scan {
            searcher,
            left,
            first_per_file,
            summary,
            link: link.clone(),
            parallel: parallel.map(|open| Parallel { open, ticket: hold.ticket.clone(), found }),
            #[cfg(feature = "count-jobs")]
            root,
            #[cfg(feature = "count-jobs")]
            _live,
        };
        let scan_hold = hold.clone();
        let spawned = std::thread::Builder::new().name("easyhub-fs-scan".into()).spawn(move || {
            let _hold = scan_hold;
            let mut scan = scan;
            // As Node's server's `scan_file` runs its scan with whichever matcher it compiled.
            match &matcher {
                Compiled::Rust(matcher) => scan.run(matcher, &out),
                Compiled::Pcre2(matcher) => scan.run(matcher, &out),
            }
        });
        match spawned {
            Ok(_) => {
                drop(failure);
                serve(&link, listing, open, hold, volumes);
            }
            // The closure, dropped unrun, let go of its share of the slot.
            Err(error) => {
                failure.send(Err(FsError::new(FsErrorKind::Io { os_code: error.raw_os_error() }, None)));
            }
        }
    }
}
impl Scan {
    pub(super) fn run<M: Matcher + Clone + Send + 'static>(&mut self, matcher: &M, out: &Out<SearchMatch>) {
        let ctl = &*out.ctl;
        #[cfg(feature = "count-jobs")]
        let root = self.root.clone();
        let found = || {
            #[cfg(feature = "count-jobs")]
            probe::found(&root);
        };
        let Scan { searcher, left, first_per_file, summary, link, parallel, .. } = self;
        let how = How { first_per_file: *first_per_file, summary: *summary };
        let link = &**link;
        let mut files = 0;
        while *left != Some(0) {
            if ctl.stopped() {
                return;
            }
            if ctl.expired() {
                out.send(Err(timed_out(None)));
                return;
            }
            let Some((Answer::Next(next), state)) = link.ask(ctl, Ask::Next) else { return };
            drop(state);
            let file = match next {
                None => break,
                Some(Ok(Some(file))) => file,
                Some(Ok(None)) => continue,
                // Its volume's refusal answers the search ([`Volumes`]).
                Some(Err(error)) if matches!(error.kind, FsErrorKind::CancelStalled { .. }) => {
                    out.send(Err(error));
                    return;
                }
                Some(Err(error)) => {
                    if !out.send(Err(error)) {
                        return;
                    }
                    continue;
                }
            };
            let Some(path) = AbsPath::new(&file) else { continue };
            // A tree that has more files than one thread searches alone is read on several from this file on,
            // delivered in the same order.
            if files == PARALLEL_AFTER
                && let Some(parallel) = parallel.take()
                && let Some(readers) = parallel.start(path.clone(), matcher, searcher, link, out, how)
            {
                return deliver(&readers, out, left);
            }
            files += 1;
            ctl.in_file.store(true, Ordering::SeqCst);
            let opened = match link.ask(ctl, Ask::Open(file)) {
                Some((Answer::Open(opened), state)) => {
                    drop(state);
                    opened
                }
                _ => Err(io::Error::other(Halt::Stopped)),
            };
            let mut sent = 0;
            let searched = opened.and_then(|()| {
                let mut queue = Queue { out, left: &mut *left, found: &found };
                search_file(searcher, matcher, Linked { link, ctl }, FileSearch { ctl, path: &path, how }, &mut queue, &mut sent)
            });
            // Keep `in_file` set until `settle` enqueues any file-scoped `TimedOut(Some(path))`,
            // so `Streamed::pull` cannot observe `in_file == false` at the deadline instant and
            // drop the cut file path.
            if !settle(out, left, sent, path, searched) {
                return;
            }
            ctl.in_file.store(false, Ordering::SeqCst);
        }
        if ctl.expired_at_end() {
            out.send(Err(timed_out(None)));
        }
    }
}

/// What a file's search reports: [`SearchRequest::first_per_file`], and a row per file ([`Summarize`]) rather than
/// one per printed line ([`Collect`]).
#[derive(Clone, Copy)]
pub(super) struct How {
    pub(super) first_per_file: bool,
    pub(super) summary: bool,
}

pub(super) struct FileSearch<'a> {
    pub(super) ctl: &'a Control,
    pub(super) path: &'a AbsPath,
    pub(super) how: How,
}

/// One file's search, read from `reader`, its items through `turn` (`sent`: the items it took). `Ok(true)`: `turn`
/// took no more.
pub(super) fn search_file<M: Matcher, R: Read>(
    searcher: &mut Searcher,
    matcher: &M,
    reader: R,
    req: FileSearch<'_>,
    turn: &mut dyn Turn,
    sent: &mut usize,
) -> io::Result<bool> {
    let FileSearch { ctl, path, how } = req;
    if how.summary {
        let mut sink = Summarize { matcher, ctl, first_per_file: how.first_per_file, count: None, binary: false };
        searcher.search_reader(matcher, reader, &mut sink)?;
        if let Some(count) = sink.count {
            turn.wait()?;
            ctl.check()?;
            if !turn.emit(SearchMatch { path: path.clone(), line: 1, column: 1, text: String::new(), count }) {
                return Ok(true);
            }
            *sent = 1;
            if sink.binary && !turn.emit(SearchMatch { path: path.clone(), line: 0, column: 0, text: String::new(), count: 0 }) {
                return Ok(true);
            }
            return Ok(false);
        }
        if sink.binary {
            turn.wait()?;
            ctl.check()?;
            if !turn.emit(SearchMatch { path: path.clone(), line: 0, column: 0, text: String::new(), count: 0 }) {
                return Ok(true);
            }
            return Ok(false);
        }
        ctl.check()?;
        return Ok(false);
    }
    let printed = Printed::default();
    let mut printer =
        StandardBuilder::new().heading(false).path(false).max_columns(Some(MAX_COLUMNS)).max_columns_preview(true).build_no_color(printed.clone());
    let mut sink =
        Collect { printer: printer.sink(matcher), printed, matcher, path, turn, first_per_file: how.first_per_file, sent: 0, closed: false, binary: false };
    let searched = searcher.search_reader(matcher, reader, &mut sink);
    *sent = sink.sent;
    if searched.is_ok() && sink.binary && !sink.closed {
        sink.turn.wait()?;
        if *sink.turn.left() != Some(0) && !sink.turn.emit(SearchMatch { path: path.clone(), line: 0, column: 0, text: String::new(), count: 0 }) {
            return Ok(true);
        }
    }
    searched.map(|()| sink.closed)
}

/// The scan's answer to a file's search (`searched`, [`search_file`]) once its `sent` items are queued; `false`: the
/// search ends.
pub(super) fn settle(out: &Out<SearchMatch>, left: &mut Option<usize>, sent: usize, path: AbsPath, searched: io::Result<bool>) -> bool {
    match searched {
        Ok(true) => false,
        Ok(false) => {
            if sent > 0 {
                out.ctl.file_with_lines();
            }
            true
        }
        Err(error) => match halt_of(&error) {
            Some(Halt::Stopped) => false,
            Some(Halt::Deadline) => {
                out.send(Err(timed_out(Some(path))));
                false
            }
            Some(Halt::Refused(refusal)) => {
                out.send(Err(FsError::new(refusal.clone(), None)));
                false
            }
            None => {
                // Node's server answers nothing of a file whose search failed (matching.rs:213-250,
                // `scan_with_printer`): the error that names the file withdraws its lines already queued
                // (the consumer drops them), and they count no more against the request's limit.
                if let Some(left) = left.as_mut() {
                    *left += sent;
                }
                out.send(Err(io_error(&error, path.as_path())))
            }
        },
    }
}
