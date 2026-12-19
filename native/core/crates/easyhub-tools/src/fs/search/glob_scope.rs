use super::common::*;
use super::*;

pub(super) struct OrderedGlobs {
    rules: Vec<(GlobMatcher, bool)>,
    any_include: bool,
    pub(super) max_depth: Option<usize>,
}

impl OrderedGlobs {
    pub(super) fn keeps(&self, relative: &str) -> bool {
        self.rules.iter().rev().find(|(glob, _)| glob.is_match(relative)).map_or(!self.any_include, |(_, negated)| !negated)
    }
}

pub(super) fn compile_globs(patterns: &[String]) -> Result<OrderedGlobs, ToolError> {
    let mut rules = Vec::with_capacity(patterns.len());
    let mut any_include = false;
    let mut max_depth: Option<usize> = Some(0);
    for raw in patterns {
        let (neg, body) = match raw.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, raw.as_str()),
        };
        // On POSIX a backslash is a glob escape; `canonical_glob_slashes` already made it a separator on Windows.
        let trimmed = body.trim();
        // A leading `/` or `./` anchors the glob at the walk root.
        let anchored = trimmed.starts_with('/') || trimmed.starts_with("./");
        let mut p = strip_dot_slash(trimmed).trim_start_matches('/').to_owned();
        if p.ends_with('/') {
            p.push_str("**");
        }
        if !anchored && !p.contains('/') {
            p = format!("**/{p}");
        }
        let glob: Glob = GlobBuilder::new(&p)
            .literal_separator(true)
            .case_insensitive(cfg!(windows))
            .build()
            .map_err(|e| invalid("pattern", "glob", format!("Error: invalid glob {raw:?}: {e}")))?;
        if !neg {
            any_include = true;
            max_depth = match (max_depth, (!p.contains("**")).then(|| p.split('/').filter(|s| !s.is_empty()).count())) {
                (Some(cur), Some(depth)) => Some(cur.max(depth)),
                _ => None,
            };
        }
        rules.push((glob.compile_matcher(), neg));
    }
    Ok(OrderedGlobs { rules, any_include, max_depth: if any_include { max_depth } else { None } })
}

/// The mtime in ms (0 when the file service has none); `None` when the stat failed.
/// On POSIX a leading `/` is absolute; on Windows only drive-rooted or UNC/device paths are absolute,
/// leaving a single leading `/` to anchor at `path`.
pub(super) fn is_absolute_pattern(pattern: &str) -> bool {
    if cfg!(windows) { is_unc_or_smb(pattern) || Path::new(pattern).is_absolute() } else { pattern.starts_with('/') || Path::new(pattern).is_absolute() }
}

/// `requestedGlobPatterns`: each pattern as `normalizeInputPath` (`~` expanded) and `canonicalizeGlobSlashes` leave it,
/// without repeats.
pub(in crate::fs) fn glob_patterns(args: &JsonValue) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pattern in arg_strings(args, "pattern").iter().filter(|p| !p.is_empty()) {
        let pattern = canonical_glob_slashes(&super::super::read::normalize_input_path(pattern));
        if !out.contains(&pattern) {
            out.push(pattern);
        }
    }
    out
}

/// The `path` and patterns as the glob reads them, shared by the call and its cache roots: `path` as `normalizeInputPath`
/// leaves it (`~` expanded; search-glob-tool.mjs:553), and a glob written as the path (with no pattern) is the pattern,
/// searched from the cwd (`requestedGlobPatterns`), unless the path is a UNC or device spelling, which stays a path to be refused.
pub(in crate::fs) fn glob_scope(path: Option<&str>, mut patterns: Vec<String>) -> (String, Vec<String>) {
    let mut path = super::super::read::normalize_input_path(path.unwrap_or("."));
    if path.is_empty() {
        path = ".".to_owned();
    }
    let unc = is_unc_or_smb(&path) || win32_unc_resolution(&path).is_some();
    if !unc && patterns.is_empty() && has_glob_magic(&path) {
        patterns = vec![canonical_glob_slashes(&path)];
        path = ".".to_owned();
    }
    (path, patterns)
}

/// `globBaseEntry`: the walk root and pattern prefix of a `path` carrying glob magic, unless it literally names a directory.
pub(super) async fn wildcard_scope(ctx: &ToolContext, raw: &str) -> (String, String) {
    let literal = async {
        let abs = super::super::read::guarded_target(ctx, raw).await.ok()?.ok()?;
        ctx.files.stat(ctx.io.interactive, abs).await.ok().filter(|stat| stat.kind == EntryKind::Dir)
    };
    if !has_glob_magic(raw) || literal.await.is_some() {
        return (raw.to_owned(), String::new());
    }
    let (base, rest) = extract_glob_base_directory(&canonical_glob_slashes(raw));
    let mut segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    // A trailing `*` ("cache/*") is the children themselves: the pattern supplies the leaf match.
    if segments.last() == Some(&"*") {
        segments.pop();
    }
    (base.unwrap_or_else(|| ".".to_owned()), segments.join("/"))
}

/// path-utils.mjs `canonicalizeGlobSlashes`: rg reads `/` only, so on Windows a glob's `\` is a separator.
pub(super) fn canonical_glob_slashes(glob: &str) -> String {
    if cfg!(windows) { glob.replace('\\', "/") } else { glob.to_owned() }
}

/// The base used by each glob group, including groups outside the caller's project.
pub fn glob_result_roots(args: &JsonValue) -> Option<Vec<String>> {
    let args = promote_legacy_args(args.clone(), true);
    let given = super::super::common::optional_path_arg(&args, "path", |_| String::new()).ok()?;
    let (mut path, patterns) = glob_scope(given, glob_patterns(&args));
    // A `path` naming a set of directories is walked from its static base, as the call does; a directory literally so
    // named lies below that base, so the base covers it.
    if has_glob_magic(&path) && !is_unc_or_smb(&path) && win32_unc_resolution(&path).is_none() {
        path = extract_glob_base_directory(&canonical_glob_slashes(&path)).0.unwrap_or_else(|| ".".to_owned());
    }
    let mut roots = Vec::new();
    if patterns.is_empty() || patterns.iter().any(|p| !is_absolute_pattern(p.trim_start_matches('!'))) {
        roots.push(path.clone());
    }
    roots.extend(patterns.iter().filter(|p| is_absolute_pattern(p)).map(|p| extract_glob_base_directory(p).0.unwrap_or_else(|| path.clone())));
    Some(roots)
}

/// Node `isUncOrSmbPath`: a `\\` or `//` spelling, the device namespaces (`//./`, `//?/`) included.
pub(super) fn is_unc_or_smb(path: &str) -> bool {
    path.starts_with("\\\\") || path.starts_with("//")
}

/// Node's win32 `path.resolve` of a path it reads as a UNC or device root whatever its separators (`/\server/share`,
/// `\/./C:/x`): the `\\server\share\…` it resolves to; `None` for any other path.
fn win32_unc_resolution(raw: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let fwd = raw.replace('\\', "/");
    let root_len = parse_root_len(&fwd);
    if !fwd.starts_with("//") || root_len <= 1 {
        return None;
    }
    let mut rest: Vec<&str> = Vec::new();
    for segment in fwd[root_len..].split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                rest.pop();
            }
            s => rest.push(s),
        }
    }
    let root = format!("{}/", fwd[..root_len].trim_end_matches('/'));
    Some(format!("{root}{}", rest.join("/")).replace('/', "\\"))
}

/// Node `globUncRefusal`: the base path (as given, then resolved) and every absolute pattern, before any walk.
pub(super) fn glob_unc_refusal(ctx: &ToolContext, raw: &str, patterns: &[String]) -> Option<String> {
    let refuse = |shown: &str| {
        format!(
            "Error: glob refuses UNC/SMB path {}; remote share access is blocked to prevent NTLM credential leaks",
            serde_json::to_string(&super::super::patch_guard::normalize_output_path(shown)).unwrap_or_default()
        )
    };
    // A project root may itself be a share or an extended-length path: what lies inside it is not a share.
    let roots = super::super::path_admit::roots_of(ctx.cwd.as_path());
    let leaves = |p: &str| !super::super::path_admit::inside(&roots, p);
    if leaves(raw) && is_unc_or_smb(raw) {
        return Some(refuse(raw));
    }
    if leaves(raw)
        && let Some(resolved) = win32_unc_resolution(raw)
    {
        return Some(refuse(&resolved));
    }
    if let Ok(resolved) = super::super::common::lexical_path(&ctx.cwd, raw)
        && leaves(&resolved.as_path().to_string_lossy())
        && is_unc_or_smb(&resolved.as_path().to_string_lossy())
    {
        return Some(refuse(&resolved.as_path().to_string_lossy()));
    }
    patterns.iter().find(|p| is_absolute_pattern(p) && leaves(p) && is_unc_or_smb(p)).map(|p| refuse(p))
}

/// The byte length of Node's `path.parse(raw).root` (win32 on Windows, posix elsewhere) of a `/`-spelled path:
/// a UNC share keeps its server and share, a device path its namespace, a drive its letter in either case.
pub(in crate::fs) fn parse_root_len(raw: &str) -> usize {
    let b = raw.as_bytes();
    if !cfg!(windows) {
        return usize::from(b.first() == Some(&b'/'));
    }
    let sep = |i: usize| b.get(i) == Some(&b'/');
    if sep(0) {
        if b.len() == 1 || !sep(1) {
            return 1;
        }
        let mut j = 2;
        let mut last = j;
        while j < b.len() && !sep(j) {
            j += 1;
        }
        if j < b.len() && j != last {
            last = j;
            while j < b.len() && sep(j) {
                j += 1;
            }
            if j < b.len() && j != last {
                last = j;
                while j < b.len() && !sep(j) {
                    j += 1;
                }
                if j == b.len() {
                    return j;
                }
                if j != last {
                    return j + 1;
                }
            }
        }
        return 1;
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return if sep(2) { 3 } else { 2 };
    }
    0
}

const EXPAND_DEADLINE: Duration = Duration::from_millis(1_500);
const EXPAND_CANDIDATE_CAP: usize = 200;

/// Node `segmentMatcher`: one path segment's matcher; `None` for `**` or an unclosed class or brace.
fn segment_matcher(segment: &str) -> Option<regex::Regex> {
    if segment.contains("**") {
        return None;
    }
    let mut source = String::new();
    let mut rest = segment;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        match ch {
            '*' => source.push_str("[^/]*"),
            '?' => source.push_str("[^/]"),
            '[' => {
                let end = rest.find(']')?;
                let inner: String = rest[..end].chars().map(|c| if matches!(c, '\\' | '[' | '&' | '~') { format!("\\{c}") } else { c.to_string() }).collect();
                source.push_str(&format!("[{inner}]"));
                rest = &rest[end + 1..];
            }
            '{' => {
                let end = rest.find('}')?;
                let alternatives: Vec<String> = rest[..end].split(',').map(regex::escape).collect();
                source.push_str(&format!("(?:{})", alternatives.join("|")));
                rest = &rest[end + 1..];
            }
            other => source.push_str(&regex::escape(&other.to_string())),
        }
    }
    let flags = if cfg!(windows) { "(?i)" } else { "" };
    regex::Regex::new(&format!("{flags}^{source}$")).ok()
}

/// Node `expandAbsoluteGlob`: the pattern descended segment by segment (one listing per surviving
/// directory, at most 200 candidates, 1.5 s), its matches that are files or directories; `None`
/// when the pattern is not absolute, has no magic, or uses a construct this does not expand.
async fn expand_absolute_glob(ctx: &ToolContext, pattern: &str, limit: usize) -> Option<Vec<String>> {
    let raw = pattern.replace('\\', "/");
    if !is_absolute_pattern(&raw) || !has_glob_magic(&raw) {
        return None;
    }
    let stop = Instant::now() + EXPAND_DEADLINE;
    let root_len = parse_root_len(&raw);
    if root_len == 0 {
        return None;
    }
    let segments: Vec<&str> = raw[root_len..].split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return None;
    }
    let root = if cfg!(windows) { raw[..root_len].replace('/', "\\") } else { raw[..root_len].to_owned() };
    let cache = super::super::common::FollowCache::new(&ctx.cwd);
    let mut current = vec![super::super::read::guarded_target(ctx, &root).await.ok()?.ok()?];
    for segment in segments {
        if Instant::now() >= stop {
            return None;
        }
        if !has_glob_magic(segment) {
            current = current.iter().filter_map(|dir| AbsPath::new(dir.as_path().join(segment))).collect();
            continue;
        }
        let matcher = segment_matcher(segment)?;
        let mut next = Vec::new();
        for dir in &current {
            if next.len() >= EXPAND_CANDIDATE_CAP || Instant::now() >= stop {
                break;
            }
            if !super::super::common::followable_cached(ctx, &cache, dir).await {
                continue;
            }
            let Ok(entries) = ctx.files.list_dir(ctx.io.interactive, dir.clone()).await else { continue };
            for entry in entries {
                let Some(name) = entry.path.as_path().file_name() else { continue };
                if !matcher.is_match(&name.to_string_lossy()) {
                    continue;
                }
                next.push(entry.path);
                if next.len() >= EXPAND_CANDIDATE_CAP {
                    break;
                }
            }
        }
        current = next;
        if current.is_empty() {
            return Some(Vec::new());
        }
    }
    let mut found = Vec::new();
    for candidate in current {
        if found.len() >= limit || Instant::now() >= stop {
            break;
        }
        if super::super::common::followable_cached(ctx, &cache, &candidate).await
            && let Ok(stat) = ctx.files.stat(ctx.io.interactive, candidate.clone()).await
            && matches!(stat.kind, EntryKind::File | EntryKind::Dir)
        {
            found.push(fwd(candidate.as_path()));
        }
    }
    Some(found)
}

/// Node `expandAbsoluteGlobs`: every absolute pattern expanded, deduplicated, in order.
pub(super) async fn expand_absolute_globs(ctx: &ToolContext, patterns: &[String], limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pattern in patterns {
        if out.len() >= limit {
            break;
        }
        for found in expand_absolute_glob(ctx, pattern, limit).await.unwrap_or_default() {
            if !out.contains(&found) {
                out.push(found);
            }
        }
    }
    out
}
pub(super) fn strip_dot_slash(mut s: &str) -> &str {
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s
}

fn anchor_glob_rest(rest: &str) -> String {
    if rest.is_empty() { "/**".to_owned() } else { format!("/{rest}") }
}

fn fixed_relative_prefix(pattern: &str) -> Option<(Vec<String>, String)> {
    let trimmed = strip_dot_slash(pattern.trim());
    let (base, rest) = extract_glob_base_directory(trimmed);
    let base = base?;
    if !cfg!(windows) && base.contains('\\') {
        return None;
    }
    let parts: Vec<String> = base.split('/').filter(|s| !s.is_empty() && *s != ".").map(str::to_owned).collect();
    if parts.is_empty() || parts.iter().any(|s| s == "..") {
        return None;
    }
    Some((parts, rest))
}

enum SubdirProbe {
    Dir(AbsPath),
    Missing,
    Fallback,
}

async fn probe_relative_subdir(ctx: &ToolContext, root: &AbsPath, parts: &[String], include_noise: bool) -> Result<SubdirProbe, ToolError> {
    if !include_noise && parts.iter().any(|part| super::super::list::is_noise(part.as_str())) {
        return Ok(SubdirProbe::Missing);
    }
    let prunes = root_scan_prunes(root, cfg!(not(windows)));
    let mut cur = root.clone();
    for (idx, part) in parts.iter().enumerate() {
        let Some(mut target) = AbsPath::new(cur.as_path().join(part)) else { return Ok(SubdirProbe::Fallback) };
        if idx == 0 && prunes.contains(&target) {
            return Ok(SubdirProbe::Missing);
        }
        match ctx.files.lstat_for_locator(ctx.io.interactive, target.clone()).await {
            Ok(stat) if stat.kind == EntryKind::Dir => {}
            Ok(stat) if stat.kind == EntryKind::Symlink => {
                // A walk from `root` never enters a symlink directory; only a leaf symlink could itself match.
                return Ok(if idx + 1 < parts.len() { SubdirProbe::Missing } else { SubdirProbe::Fallback });
            }
            Ok(_) => return Ok(SubdirProbe::Missing),
            Err(e) if matches!(e.kind, FsErrorKind::NotFound | FsErrorKind::NotADirectory) => return Ok(SubdirProbe::Missing),
            Err(_) => return Ok(SubdirProbe::Fallback),
        }
        if !super::super::common::followable(ctx, &target).await {
            return Ok(SubdirProbe::Fallback);
        }
        if !include_noise {
            // Verify the root walk's ignore rules (.gitignore, .ignore, excludes) admit this directory before entering it.
            let probe_req = WalkRequest {
                root: cur.clone(),
                recursive: false,
                include_hidden: true,
                respect_ignore: true,
                require_git: true,
                include_dirs: true,
                prune: if idx == 0 { prunes.clone() } else { Vec::new() },
                descent: Descent { max_depth: Some(1), bare: noise_bare(), ..Descent::default() },
                server: None,
            };
            let mut walk = ctx.files.walk(ctx.io.maintenance, probe_req);
            let mut admitted = false;
            loop {
                match guarded(ctx, "glob", walk.next()).await {
                    Ok(Some(Ok(entry)))
                        if if cfg!(windows) {
                            entry.path.as_path().to_string_lossy().eq_ignore_ascii_case(&target.as_path().to_string_lossy())
                        } else {
                            entry.path == target
                        } =>
                    {
                        admitted = entry.kind == EntryKind::Dir;
                        if admitted {
                            target = entry.path;
                        }
                        break;
                    }
                    Ok(Some(Ok(_))) => {}
                    Ok(Some(Err(_))) => {
                        let _ = guarded(ctx, "close", walk.close()).await;
                        return Ok(SubdirProbe::Fallback);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = guarded(ctx, "close", walk.close()).await;
                        return Err(e);
                    }
                }
            }
            let _ = guarded(ctx, "close", walk.close()).await;
            if !admitted {
                return Ok(SubdirProbe::Missing);
            }
            // A nested `.git` stops a walk rooted at `target` from loading parent `.gitignore` files from `root`.
            if ctx.files.lstat_for_locator(ctx.io.interactive, target.join(".git")).await.is_ok() {
                return Ok(SubdirProbe::Fallback);
            }
        }
        cur = target;
    }
    Ok(SubdirProbe::Dir(cur))
}

fn relative_group_label(raw: &str, prefix: &str) -> String {
    let raw = raw.replace('\\', "/");
    let raw = raw.trim_end_matches('/');
    if raw.is_empty() || raw == "." { prefix.to_owned() } else { format!("{raw}/{prefix}") }
}

fn push_positive_group(groups: &mut Vec<(AbsPath, Vec<String>, String)>, group_root: AbsPath, rest: String, label: String) {
    match groups.iter_mut().find(|(r, rels, _)| *r == group_root && !rels.is_empty() && !rels.iter().any(|p| p.starts_with('!'))) {
        Some((_, rels, _)) if rels.contains(&rest) => {}
        Some((_, rels, _)) => rels.push(rest),
        None => groups.push((group_root, vec![rest], label)),
    }
}

/// Common fixed directory prefix of relative patterns when negated patterns are present, with rewritten patterns.
fn narrowed_negated_relative(relative: &[&String]) -> Option<(Vec<String>, Vec<String>)> {
    let mut common: Option<Vec<String>> = None;
    for p in relative.iter().filter(|p| !p.starts_with('!')) {
        let (parts, _) = fixed_relative_prefix(p)?;
        common = Some(match common {
            None => parts,
            Some(prev) => prev.into_iter().zip(parts).take_while(|(a, b)| a == b).map(|(a, _)| a).collect(),
        });
    }
    let common = common.filter(|c| !c.is_empty())?;
    let prefix_slash = format!("{}/", common.join("/"));
    let mut rewritten = Vec::with_capacity(relative.len());
    for p in relative {
        if let Some(neg_body) = p.strip_prefix('!') {
            let neg_trimmed = neg_body.trim();
            let anchored = neg_trimmed.starts_with('/') || neg_trimmed.starts_with("./");
            let stripped = strip_dot_slash(neg_trimmed).trim_start_matches('/');
            if let Some(rest) = stripped.strip_prefix(&prefix_slash) {
                rewritten.push(format!("!{}", anchor_glob_rest(rest.trim_start_matches('/'))));
            } else if !anchored && (!stripped.contains('/') || stripped.strip_prefix("**/").is_some_and(|rest| !rest.contains('/'))) {
                rewritten.push((*p).clone());
            } else {
                return None;
            }
        } else {
            let stripped = strip_dot_slash(p.trim()).trim_start_matches('/');
            let rest = stripped.strip_prefix(&prefix_slash)?;
            rewritten.push(anchor_glob_rest(rest.trim_start_matches('/')));
        }
    }
    Some((common, rewritten))
}

/// Node `buildGlobPatternGroups`: each pattern with a fixed directory prefix is walked from that prefix, anchored there;
/// the others from `root`. Each group carries the root Node names it by (`normalizeOutputPath(root)`). The inner `Err` is
/// the answer for a `root` that is not a directory.
pub(super) async fn glob_groups(
    ctx: &ToolContext,
    raw: &str,
    root: &AbsPath,
    patterns: &[String],
    include_noise: bool,
) -> Result<Result<Vec<(AbsPath, Vec<String>, String)>, String>, ToolError> {
    let (absolute, relative): (Vec<&String>, Vec<&String>) = patterns.iter().partition(|p| is_absolute_pattern(p));
    let mut groups: Vec<(AbsPath, Vec<String>, String)> = Vec::new();
    if !relative.is_empty() || absolute.is_empty() {
        if let Some(missing) = require_dir(ctx, raw, root).await? {
            return Ok(Err(missing));
        }
        if relative.is_empty() {
            groups.push((root.clone(), Vec::new(), raw.replace('\\', "/")));
        } else if relative.iter().any(|p| p.starts_with('!')) {
            if let Some((parts, rewritten)) = narrowed_negated_relative(&relative) {
                match probe_relative_subdir(ctx, root, &parts, include_noise).await? {
                    SubdirProbe::Dir(sub_root) => {
                        groups.push((sub_root, rewritten, relative_group_label(raw, &parts.join("/"))));
                    }
                    SubdirProbe::Missing => {}
                    SubdirProbe::Fallback => {
                        groups.push((root.clone(), relative.into_iter().cloned().collect(), raw.replace('\\', "/")));
                    }
                }
            } else {
                groups.push((root.clone(), relative.into_iter().cloned().collect(), raw.replace('\\', "/")));
            }
        } else {
            for pattern in relative {
                if let Some((parts, rest)) = fixed_relative_prefix(pattern) {
                    match probe_relative_subdir(ctx, root, &parts, include_noise).await? {
                        SubdirProbe::Dir(sub_root) => {
                            push_positive_group(&mut groups, sub_root, anchor_glob_rest(&rest), relative_group_label(raw, &parts.join("/")));
                        }
                        SubdirProbe::Missing => {}
                        SubdirProbe::Fallback => {
                            push_positive_group(&mut groups, root.clone(), pattern.clone(), raw.replace('\\', "/"));
                        }
                    }
                } else {
                    push_positive_group(&mut groups, root.clone(), pattern.clone(), raw.replace('\\', "/"));
                }
            }
        }
    }
    for pattern in absolute {
        let (base, rest) = extract_glob_base_directory(pattern);
        let (group_root, label) = match base {
            Some(base) => match super::super::read::guarded_target(ctx, &base).await? {
                Ok(abs) => (abs, base.replace('\\', "/")),
                Err(refusal) => return Ok(Err(refusal)),
            },
            None => (root.clone(), raw.replace('\\', "/")),
        };
        let rest = anchor_glob_rest(&rest);
        push_positive_group(&mut groups, group_root, rest, label);
    }
    Ok(Ok(groups))
}
