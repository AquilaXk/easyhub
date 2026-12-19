//! Search pattern compilation, glob rules and match printers.

use super::*;

/// The matcher Node's resident search server compiles (serve_search/matching.rs `CompiledMatcher`).
#[derive(Clone)]
pub(super) enum Compiled {
    Rust(grep::regex::RegexMatcher),
    Pcre2(grep::pcre2::RegexMatcher),
}

/// Node's server's `build_matcher` (serve_search/matching.rs:11-40): PCRE2 when the request asks for it, else the Rust
/// engine on `\n`-terminated lines; a multi-line search drops the terminator and lets `.` match a line break
/// (`--multiline-dotall`). The error is the parser's own text.
pub(super) fn compile(request: &SearchRequest) -> Result<Compiled, String> {
    if request.pcre2 {
        return grep::pcre2::RegexMatcherBuilder::new()
            .caseless(!request.case_sensitive)
            .fixed_strings(!request.regex)
            .multi_line(true)
            .dotall(request.multiline)
            .utf(true)
            .ucp(true)
            .jit_if_available(true)
            .build(&request.pattern)
            .map(Compiled::Pcre2)
            .map_err(|error| error.to_string());
    }
    let mut builder = grep::regex::RegexMatcherBuilder::new();
    builder.case_insensitive(!request.case_sensitive).fixed_strings(!request.regex).multi_line(true).dot_matches_new_line(request.multiline);
    if !request.multiline {
        builder.line_terminator(Some(b'\n'));
    }
    builder.build(&request.pattern).map(Compiled::Rust).map_err(|error| error.to_string())
}

/// The request's globs, then the resident search server's implicit `.git` exclusions
/// (`serve_search/keys.rs`, `prune_globs`): kept unless the root is itself inside a `.git` directory.
pub(super) fn overrides_for(root: &Path, mut globs: Vec<String>) -> Result<ignore::overrides::Override, ignore::Error> {
    if !root.components().any(|c| c.as_os_str() == ".git") {
        globs.push("!**/.git".to_owned());
        globs.push("!**/.git/**".to_owned());
    }
    let mut overrides = OverrideBuilder::new(root);
    for glob in &globs {
        overrides.add(glob)?;
    }
    overrides.build()
}

/// The include globs as one matcher (`None`: no include, every file stays), in the override's glob syntax.
pub(super) fn include_matcher(root: &Path, globs: &[String]) -> Result<Option<ignore::gitignore::Gitignore>, ignore::Error> {
    if globs.is_empty() {
        return Ok(None);
    }
    let mut matcher = ignore::gitignore::GitignoreBuilder::new(root);
    for glob in globs {
        matcher.add_line(None, glob)?;
    }
    matcher.build().map(Some)
}

pub(super) fn invalid_pattern(error: &ignore::Error, root: &Path) -> FsError {
    plain(FsErrorKind::InvalidPattern { message: error.to_string() }, root)
}

/// Node: `apply_ignore_rules` (`--no-ignore` turns off all four sources; `--no-require-git` honours them outside a
/// repository).
pub(super) fn ignore_rules(builder: &mut WalkBuilder, respect_ignore: bool, require_git: bool) {
    if !respect_ignore {
        builder.ignore(false).git_ignore(false).git_global(false).git_exclude(false);
    } else if !require_git {
        builder.require_git(false);
    }
}

/// The search server's `max_columns` (serve_search/matching.rs:276-277, `.max_columns(500)` with
/// `.max_columns_preview(true)`).
pub(super) const MAX_COLUMNS: u64 = 500;

/// What the printer writes, shared with the sink that reads each match's line back.
#[derive(Clone, Default)]
pub(super) struct Printed(Rc<RefCell<Vec<u8>>>);

impl Write for Printed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The text of each line the printer wrote for a match (`N:` and the line), read as Node's server reads its printer's
/// output (`output_lines`, matching.rs:180-186: decoded lossily, split with `str::lines`) and its client reads a line
/// (the text after the line number's `:`).
pub(super) fn printed_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes).lines().map(|line| line.split_once(':').map_or(line, |(_, text)| text).to_owned()).collect()
}

/// What a match adds to its file's count, as grep-printer's summary printer counts it for Node's server's `--count`
/// (`Summary::matched`): 1 for a line searched line by line; in a multi-line search each match its lines hold, the regex
/// seeing at most 128 bytes past them (`find_iter_at_in_context`, `MAX_LOOK_AHEAD`).
pub(super) fn match_count<M: Matcher>(searcher: &Searcher, matcher: &M, found: &SinkMatch<'_>, check: impl Fn() -> io::Result<()>) -> io::Result<u64> {
    check()?;
    if !searcher.multi_line_with_matcher(matcher) {
        return Ok(1);
    }
    let range = found.bytes_range_in_buffer();
    let buffer = found.buffer();
    let mut count = 0;
    let mut cancelled = Ok(());
    matcher
        .find_iter_at(&buffer[..buffer.len().min(range.end + 128)], range.start, |m| {
            if m.start() >= range.end {
                return false;
            }
            cancelled = check();
            if cancelled.is_err() {
                return false;
            }
            count += 1;
            true
        })
        .map_err(|error| io::Error::other(error.to_string()))?;
    cancelled?;
    Ok(count)
}

/// One item per printed line, printed by the printer Node's search server prints with: grep-printer's standard printer
/// built as serve_search builds it (matching.rs:271-278: no heading, no path, `max_columns(500)` with preview, no
/// colour), fed by the same searcher, so a long line's trigger and preview are the crate's own; a multi-line match is a
/// line each. The column is the first match's byte start (1 on a match's later lines). Stops the file when the request's
/// match budget is spent or the stream is closed.
pub(super) struct Collect<'a, P, M> {
    /// The printer's sink, and what it writes.
    pub(super) printer: P,
    pub(super) printed: Printed,
    pub(super) matcher: &'a M,
    pub(super) path: &'a AbsPath,
    /// Where its items go, with the request's budget ([`Turn`]).
    pub(super) turn: &'a mut dyn Turn,
    /// [`SearchRequest::first_per_file`].
    pub(super) first_per_file: bool,
    /// Matches queued from this file.
    pub(super) sent: usize,
    /// The stream was closed under the sink.
    pub(super) closed: bool,
    /// Binary detection quit this file.
    pub(super) binary: bool,
}

impl<P: Sink<Error = io::Error>, M: Matcher> Sink for Collect<'_, P, M> {
    type Error = io::Error;

    fn begin(&mut self, searcher: &Searcher) -> Result<bool, io::Error> {
        self.printer.begin(searcher)
    }

    fn binary_data(&mut self, searcher: &Searcher, binary_byte_offset: u64) -> Result<bool, io::Error> {
        self.binary = true;
        self.printer.binary_data(searcher, binary_byte_offset)
    }

    fn finish(&mut self, searcher: &Searcher, finish: &SinkFinish) -> Result<(), io::Error> {
        self.printer.finish(searcher, finish)
    }

    fn matched(&mut self, searcher: &Searcher, found: &SinkMatch<'_>) -> Result<bool, io::Error> {
        // Nothing of the match is built before its file's turn: a reader waiting for it holds no item.
        self.turn.wait()?;
        if *self.turn.left() == Some(0) {
            return Ok(false);
        }
        self.printer.matched(searcher, found)?;
        let printed = printed_lines(&self.printed.0.take());
        let mut column = self.matcher.find(found.bytes()).ok().flatten().map_or(0, |m| m.start()) as u64 + 1;
        let mut count = match_count(searcher, self.matcher, found, || Ok(()))?;
        for (line, text) in (found.line_number().unwrap_or(0)..).zip(printed) {
            if !self.turn.emit(SearchMatch { path: self.path.clone(), line, column, text, count }) {
                self.closed = true;
                return Ok(false);
            }
            (column, count) = (1, 0);
            self.sent += 1;
            let left = self.turn.left();
            if let Some(left) = left.as_mut() {
                *left -= 1;
            }
            if *left == Some(0) {
                break;
            }
        }
        Ok(*self.turn.left() != Some(0) && !self.first_per_file)
    }
}

/// Where a file's items go: the stream's queue, at once ([`Queue`]), or, for a file a parallel search's reader
/// searches, the queue from its turn to be delivered on ([`Lane`]).
pub(super) trait Turn {
    /// Waits for the file's turn; an error (the stop, the deadline, the search's end) ends the file's search.
    fn wait(&mut self) -> io::Result<()>;
    /// The request's budget, spent per printed line (after [`Turn::wait`]).
    fn left(&mut self) -> &mut Option<usize>;
    /// Queues an item (after [`Turn::wait`]); `false` once the stream takes no more.
    fn emit(&mut self, item: SearchMatch) -> bool;
}

/// The scan's own file: its items go to the queue at once.
pub(super) struct Queue<'a> {
    pub(super) out: &'a Out<SearchMatch>,
    pub(super) left: &'a mut Option<usize>,
    pub(super) found: &'a dyn Fn(),
}

impl Turn for Queue<'_> {
    fn wait(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn left(&mut self) -> &mut Option<usize> {
        self.left
    }

    fn emit(&mut self, item: SearchMatch) -> bool {
        let matched = item.line > 0 || item.count > 0;
        let queued = self.out.send(Ok(item));
        if queued && matched {
            (self.found)();
        }
        queued
    }
}

/// Keep only the file's total; the producer sends it after a successful scan, so a failed file emits no partial row.
pub(super) struct Summarize<'a, M> {
    pub(super) matcher: &'a M,
    pub(super) ctl: &'a Control,
    pub(super) first_per_file: bool,
    pub(super) count: Option<u64>,
    pub(super) binary: bool,
}

impl<M: Matcher> Sink for Summarize<'_, M> {
    type Error = io::Error;

    fn binary_data(&mut self, _searcher: &Searcher, _binary_byte_offset: u64) -> Result<bool, io::Error> {
        self.binary = true;
        Ok(true)
    }

    fn matched(&mut self, searcher: &Searcher, found: &SinkMatch<'_>) -> Result<bool, io::Error> {
        if self.first_per_file {
            // One block of a multiline search may hold many matches: the first is the one counted.
            self.count = Some(1);
            return Ok(false);
        }
        *self.count.get_or_insert(0) += match_count(searcher, self.matcher, found, || self.ctl.check())?;
        Ok(true)
    }
}
