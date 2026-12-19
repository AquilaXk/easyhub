//! The text search serving thread link and file open helpers.

use super::*;

/// A file opened for its search, as the search server opens it (`File::open`, serve_search/matching.rs:228). On Unix a
/// FIFO, a socket or a terminal is opened non-blocking and each of its reads waits with `poll` beside the reading
/// thread's cancel ([`unix_io`], [`cancel_io::current`]), so a cancel ends a read no writer would ever answer; any other
/// file reads as `std` reads it.
pub(super) fn open_to_search(path: &Path) -> io::Result<Box<dyn Read + Send>> {
    #[cfg(unix)]
    return Ok(Box::new(unix_io::open(path, cancel_io::current())?));
    #[cfg(not(unix))]
    Ok(Box::new(File::open(&easyhub_fsio::Unlaned, path)?))
}

/// The search's walk, one entry at a time: a file to search, another entry (`None`), or a walk error.
pub(super) type Listing = Box<dyn Iterator<Item = Result<Option<PathBuf>, FsError>> + Send>;
/// Opens a file for its search.
pub(super) type Opener = Box<dyn Fn(&Path) -> io::Result<Box<dyn Read + Send>> + Send>;

/// What a text search asks of the thread making its blocking calls ([`serve`]).
pub(super) enum Ask {
    /// The walk's next entry.
    Next,
    /// Open this file (the previous one is closed).
    Open(PathBuf),
    /// Read at most this many bytes of the open file.
    Read(usize),
    /// Walk the rest of the tree into this window ([`walk_into`]) if every call reads on the root's volume, searching
    /// its files with this reader while it has no other.
    Parallel(Arc<Window>, Box<dyn ReadFiles>),
}

/// That thread's answer; a read's bytes are in [`IoState::bytes`].
pub(super) enum Answer {
    Next(Option<Result<Option<PathBuf>, FsError>>),
    Open(io::Result<()>),
    Read(io::Result<usize>),
    /// It walks into the window from now on.
    Parallel(bool),
}

#[derive(Default)]
pub(super) struct IoState {
    pub(super) asked: Option<Ask>,
    pub(super) answer: Option<Answer>,
    /// The bytes of the last read, handed over.
    pub(super) bytes: Vec<u8>,
    /// The scan has ended: the serving thread ends at its next turn, and drops a late answer.
    pub(super) done: bool,
}

#[derive(Default)]
pub(super) struct IoLink {
    pub(super) state: Mutex<IoState>,
    pub(super) changed: Condvar,
}

impl IoLink {
    /// Asks the serving thread and waits for its answer, with the state still locked so a read's bytes can be taken;
    /// `None` once the stream is stopped (the serving thread may still be in its call).
    pub(super) fn ask(&self, ctl: &Control, ask: Ask) -> Option<(Answer, MutexGuard<'_, IoState>)> {
        let mut state = locked(&self.state);
        state.asked = Some(ask);
        self.changed.notify_all();
        loop {
            if let Some(answer) = state.answer.take() {
                return Some((answer, state));
            }
            if ctl.stopped() {
                return None;
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The serving thread's next ask; `None` once the scan has ended.
    pub(super) fn next_ask(&self) -> Option<Ask> {
        let mut state = locked(&self.state);
        loop {
            if state.done {
                return None;
            }
            if let Some(ask) = state.asked.take() {
                return Some(ask);
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Hands `answer`, and a read's `bytes`, to the scan; `false` once the scan has ended.
    pub(super) fn answer(&self, answer: Answer, bytes: &[u8]) -> bool {
        let mut state = locked(&self.state);
        if state.done {
            return false;
        }
        state.bytes.clear();
        state.bytes.extend_from_slice(bytes);
        state.answer = Some(answer);
        self.changed.notify_all();
        true
    }

    /// The scan has ended, done or stopped: its buffer is freed, and the serving thread ends at its next turn.
    pub(super) fn finish(&self) {
        let mut state = locked(&self.state);
        state.done = true;
        state.bytes = Vec::new();
        state.asked = None;
        state.answer = None;
        self.changed.notify_all();
    }

    /// Wakes a scan waiting for an answer: its stream stopped.
    pub(super) fn wake(&self) {
        let _state = locked(&self.state);
        self.changed.notify_all();
    }
}

/// A searched file as the scan reads it: through the serving thread, at most [`READ_CHUNK`] bytes at a time, each read
/// after a check of the stop and the deadline.
pub(super) struct Linked<'a> {
    pub(super) link: &'a IoLink,
    pub(super) ctl: &'a Control,
}

/// The serving thread of a text search ([`IoLink`]): makes the calls its scan asks for until the scan ends, reading at
/// most [`READ_CHUNK`] bytes at a time into a buffer of its own, each call after naming the volume it reads on
/// ([`Volumes`]). It lets go of its [`Hold`] before the rest of what it holds.
pub(super) fn serve(link: &IoLink, mut listing: Listing, open: Opener, hold: Hold, volumes: SharedVolumes) {
    let mut file: Option<Box<dyn Read + Send>> = None;
    let mut chunk = vec![0; READ_CHUNK];
    let refused = locked(&volumes).start().err();
    let mut walk = None;
    while let Some(ask) = link.next_ask() {
        let (answer, read) = match ask {
            // Its reads on other threads name no volume: they are taken only while every call reads on the root's
            // volume, the one this thread names, so a give-up still charges the volume of every call in flight.
            Ask::Parallel(window, own) => {
                file = None;
                let parallel = refused.is_none() && locked(&volumes).single();
                if parallel {
                    walk = Some((window, own));
                }
                #[cfg(test)]
                {
                    let root = locked(&volumes).root.clone();
                    pause::at(&root, pause::Point::ServeParallel, &root);
                }
                (Answer::Parallel(parallel), 0)
            }
            Ask::Next => {
                file = None;
                match &refused {
                    None => (Answer::Next(listing.next()), 0),
                    Some(Some(refusal)) => (Answer::Next(Some(Err(FsError::new(refusal.clone(), None)))), 0),
                    Some(None) => break,
                }
            }
            Ask::Open(path) => {
                file = None;
                let named = locked(&volumes).name(&path);
                match named {
                    Err(Some(refusal)) => (Answer::Open(Err(io::Error::other(Halt::Refused(refusal)))), 0),
                    Err(None) => break,
                    Ok(()) => match open(&path) {
                        Ok(opened) => {
                            file = Some(opened);
                            (Answer::Open(Ok(())), 0)
                        }
                        Err(error) => (Answer::Open(Err(error)), 0),
                    },
                }
            }
            Ask::Read(n) => match file.as_mut().map_or(Ok(0), |f| f.read(&mut chunk[..n.min(READ_CHUNK)])) {
                Ok(read) => (Answer::Read(Ok(read)), read),
                Err(error) => (Answer::Read(Err(error)), 0),
            },
        };
        if !link.answer(answer, &chunk[..read]) {
            break;
        }
        if let Some((window, own)) = walk.take() {
            #[cfg(test)]
            {
                let root = locked(&volumes).root.clone();
                pause::at(&root, pause::Point::Walk, &root);
            }
            walk_into(&window, &mut listing, own);
            break;
        }
    }
    drop(hold);
    drop(file);
    drop(open);
    drop(listing);
}
impl Read for Linked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.ctl.check()?;
        let n = buf.len().min(READ_CHUNK);
        let Some((Answer::Read(read), state)) = self.link.ask(self.ctl, Ask::Read(n)) else {
            return Err(io::Error::other(Halt::Stopped));
        };
        // A read [`cancel_io`] cancelled fails once the stop is set.
        let read = read.map_err(|error| if self.ctl.stopped() { io::Error::other(Halt::Stopped) } else { error })?;
        buf[..read].copy_from_slice(&state.bytes[..read]);
        Ok(read)
    }
}
