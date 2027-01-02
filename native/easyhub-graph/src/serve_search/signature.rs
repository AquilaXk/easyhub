// Trigram content signatures and the file metadata cache: what lets a
// literal search skip a file without reading it, with USN-journal and
// watcher-backed trust deciding when a cached entry may be reused.
use super::*;

#[derive(Clone)]
pub(super) struct TrigramSignature {
    pub(super) bits: [u64; CONTENT_SIGNATURE_WORDS],
    pub(super) folded_bits: [u64; CONTENT_SIGNATURE_WORDS],
    pub(super) previous: [u8; 2],
    pub(super) folded_previous: [u8; 2],
    pub(super) seen: usize,
    pub(super) complete: bool,
}

impl TrigramSignature {
    pub(super) fn new() -> Self {
        Self {
            bits: [0; CONTENT_SIGNATURE_WORDS],
            folded_bits: [0; CONTENT_SIGNATURE_WORDS],
            previous: [0; 2],
            folded_previous: [0; 2],
            seen: 0,
            complete: false,
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut idx = 0usize;
        while self.seen < 2 && idx < bytes.len() {
            let byte = bytes[idx];
            let folded = byte.to_ascii_lowercase();
            self.previous[0] = self.previous[1];
            self.previous[1] = byte;
            self.folded_previous[0] = self.folded_previous[1];
            self.folded_previous[1] = folded;
            self.seen += 1;
            idx += 1;
        }
        if idx >= bytes.len() {
            return;
        }
        let mut p0 = self.previous[0];
        let mut p1 = self.previous[1];
        let mut fp0 = self.folded_previous[0];
        let mut fp1 = self.folded_previous[1];
        let bits = &mut self.bits;
        let folded_bits = &mut self.folded_bits;
        for &byte in &bytes[idx..] {
            let (first, second) = trigram_bits(p0, p1, byte);
            bits[first >> 6] |= 1u64 << (first & 63);
            bits[second >> 6] |= 1u64 << (second & 63);
            let folded = byte.to_ascii_lowercase();
            let (folded_first, folded_second) = trigram_bits(fp0, fp1, folded);
            folded_bits[folded_first >> 6] |= 1u64 << (folded_first & 63);
            folded_bits[folded_second >> 6] |= 1u64 << (folded_second & 63);
            p0 = p1;
            p1 = byte;
            fp0 = fp1;
            fp1 = folded;
        }
        self.previous = [p0, p1];
        self.folded_previous = [fp0, fp1];
        self.seen = self.seen.saturating_add(bytes.len() - idx);
    }

    pub(super) fn contains(&self, first: usize, second: usize, folded: bool) -> bool {
        let bits = if folded { &self.folded_bits } else { &self.bits };
        (bits[first / 64] & (1u64 << (first % 64))) != 0 && (bits[second / 64] & (1u64 << (second % 64))) != 0
    }
}

#[derive(Clone)]
pub(super) struct ContentSignatureEntry {
    pub(super) size: u64,
    pub(super) modified_ns: u128,
    pub(super) identity: Option<crate::serve_search_usn::FileIdentity>,
    pub(super) persisted: bool,
    pub(super) signature: TrigramSignature,
}

#[derive(Clone)]
pub(super) struct FileMetadataEntry {
    pub(super) size: u64,
    pub(super) modified_ns: u128,
    pub(super) mtime_ms: u128,
    pub(super) identity: Option<crate::serve_search_usn::FileIdentity>,
}

pub(super) static CONTENT_SIGNATURE_CACHE: OnceLock<[Mutex<HashMap<PathBuf, ContentSignatureEntry>>; CONTENT_SIGNATURE_CACHE_SHARDS]> = OnceLock::new();
// Not a OnceLock: an in-process server releases this cache on idle and must be
// able to reload it from the snapshot on the next search, exactly as a fresh
// standalone process would. A OnceLock can never be re-armed.
pub(super) static CONTENT_SIGNATURE_CACHE_LOADED: AtomicBool = AtomicBool::new(false);
pub(super) static CONTENT_SIGNATURE_CACHE_LOAD: Mutex<()> = Mutex::new(());
pub(super) static CONTENT_SIGNATURE_CACHE_DIRTY: AtomicUsize = AtomicUsize::new(0);
pub(super) static CONTENT_SIGNATURE_CACHE_PERSISTING: AtomicBool = AtomicBool::new(false);
pub(super) static FILE_METADATA_CACHE: OnceLock<[Mutex<HashMap<PathBuf, FileMetadataEntry>>; CONTENT_SIGNATURE_CACHE_SHARDS]> = OnceLock::new();
pub(super) static TRUSTED_USN_VOLUMES: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
pub(super) static TRUSTED_WATCH_ROOTS: OnceLock<RwLock<HashSet<PathBuf>>> = OnceLock::new();

pub(super) fn content_signature_cache() -> &'static [Mutex<HashMap<PathBuf, ContentSignatureEntry>>; CONTENT_SIGNATURE_CACHE_SHARDS] {
    ensure_content_signature_cache_loaded();
    raw_content_signature_cache()
}

pub(super) fn raw_content_signature_cache() -> &'static [Mutex<HashMap<PathBuf, ContentSignatureEntry>>; CONTENT_SIGNATURE_CACHE_SHARDS] {
    CONTENT_SIGNATURE_CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::new(HashMap::new())))
}

pub(super) fn content_signature_snapshot_path() -> Option<PathBuf> {
    let data_dir = std::env::var_os("EASYHUB_DATA_DIR").map(PathBuf::from).or_else(|| {
        let home = std::env::var_os("EASYHUB_HOME").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))?;
        Some(home.join(if std::env::var_os("EASYHUB_HOME").is_some() { "data" } else { ".easyhub/data" }))
    })?;
    Some(data_dir.join("search-index/content-signatures-v2.bin"))
}

/// One persisted signature: the file it describes (front-coded against `prev_path`),
/// the size/mtime/identity it was computed from, and both lossless adaptive trigram
/// bit planes (`bits` and `bits ^ folded_bits`).
pub(super) fn read_signature_entry_with_prev<R: Read>(reader: &mut R, prev_path: &mut Vec<u8>) -> io::Result<(PathBuf, ContentSignatureEntry)> {
    let path = PathBuf::from(read_front_coded(reader, prev_path, CONTENT_SIGNATURE_SNAPSHOT_MAX_PATH_BYTES)?);
    let size = read_varint_u64(reader)?;
    let modified_ns = read_varint_u128(reader)?;
    let volume = u32::try_from(read_varint_u64(reader)?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "signature volume"))?;
    let file_id = read_varint_u64(reader)?;
    let identity = crate::serve_search_usn::FileIdentity { volume, file_id };
    let (bits, folded_bits) = read_trigram_pair(reader)?;
    Ok((
        path,
        ContentSignatureEntry {
            size,
            modified_ns,
            identity: Some(identity),
            persisted: true,
            signature: TrigramSignature { bits, folded_bits, previous: [0; 2], folded_previous: [0; 2], seen: 0, complete: true },
        },
    ))
}

#[cfg(test)]
pub(super) fn read_signature_entry<R: Read>(reader: &mut R) -> io::Result<(PathBuf, ContentSignatureEntry)> {
    let mut prev = Vec::new();
    read_signature_entry_with_prev(reader, &mut prev)
}

pub(super) fn load_content_signature_cache_binary(path: &Path) -> bool {
    let Some(payload) =
        read_verified_snapshot(path, CONTENT_SIGNATURE_SNAPSHOT_MAGIC, CONTENT_SIGNATURE_SNAPSHOT_VERSION, CONTENT_SIGNATURE_SNAPSHOT_MAX_BYTES)
    else {
        return false;
    };
    let mut inserted = Vec::new();
    let loaded = (|| -> io::Result<Vec<crate::serve_search_usn::JournalCheckpoint>> {
        let mut cursor = io::Cursor::new(payload.as_slice());
        let words = read_varint_usize(&mut cursor, CONTENT_SIGNATURE_WORDS, "signature width")?;
        if words != CONTENT_SIGNATURE_WORDS {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "signature width mismatch"));
        }
        let checkpoint_count = read_varint_usize(&mut cursor, 256, "signature checkpoint count")?;
        let entry_count = read_varint_usize(&mut cursor, CONTENT_SIGNATURE_CACHE_MAX, "signature entry count")?;
        let checkpoints = read_snapshot_checkpoints(&mut cursor, checkpoint_count)?;
        inserted.reserve(entry_count);
        let mut prev_path = Vec::new();
        for _ in 0..entry_count {
            let (entry_path, entry) = read_signature_entry_with_prev(&mut cursor, &mut prev_path)?;
            lock_recover(&raw_content_signature_cache()[content_signature_shard(&entry_path)]).insert(entry_path.clone(), entry);
            inserted.push(entry_path);
        }
        if cursor.position() as usize != payload.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "signature trailing bytes"));
        }
        Ok(checkpoints)
    })();
    match loaded {
        Ok(checkpoints) if !checkpoints.is_empty() => {
            crate::serve_search_usn::restore_journal_checkpoints(&checkpoints);
            true
        }
        _ => {
            for entry_path in inserted {
                lock_recover(&raw_content_signature_cache()[content_signature_shard(&entry_path)]).remove(&entry_path);
            }
            remove_damaged_cache_file(path);
            false
        }
    }
}

pub(super) fn ensure_content_signature_cache_loaded() {
    if CONTENT_SIGNATURE_CACHE_LOADED.load(Ordering::Acquire) {
        return;
    }
    let _guard = lock_recover(&CONTENT_SIGNATURE_CACHE_LOAD);
    // Re-check under the lock: the snapshot read is expensive enough that two
    // threads racing here would both pay for it.
    if CONTENT_SIGNATURE_CACHE_LOADED.load(Ordering::Acquire) {
        return;
    }
    if let Some(path) = content_signature_snapshot_path() {
        let _ = load_content_signature_cache_binary(&path);
    }
    // A missing snapshot path still counts as loaded: there is nothing to read
    // and retrying per call would probe the environment on every search.
    CONTENT_SIGNATURE_CACHE_LOADED.store(true, Ordering::Release);
}

fn sync_cached_signature_volumes() {
    let mut volumes = HashSet::new();
    for shard in content_signature_cache() {
        let cache = lock_recover(shard);
        for path in cache.keys() {
            if let Some(volume) = crate::serve_search_usn::volume_for_path(path) {
                volumes.insert(volume);
            }
        }
    }
    for volume in volumes {
        apply_content_signature_journal_sync(crate::serve_search_usn::sync_volume(volume));
    }
}

/// Writes one entry (front-coded against `prev_path`) unless its volume is untrusted
/// or its path is unstorable; returns whether it was written and updates `prev_path`.
pub(super) fn write_signature_entry_with_prev<W: Write>(
    writer: &mut W,
    prev_path: &mut Vec<u8>,
    path: &Path,
    entry: &ContentSignatureEntry,
    trusted_serials: &HashSet<u32>,
) -> io::Result<bool> {
    let Some(identity) = entry.identity.filter(|identity| trusted_serials.contains(&identity.volume)) else {
        return Ok(false);
    };
    let path_str = path.to_string_lossy();
    let path_bytes = path_str.as_bytes();
    if path_bytes.is_empty() || path_bytes.len() > CONTENT_SIGNATURE_SNAPSHOT_MAX_PATH_BYTES {
        return Ok(false);
    }
    write_front_coded(writer, prev_path, path_bytes, CONTENT_SIGNATURE_SNAPSHOT_MAX_PATH_BYTES)?;
    write_varint_u64(writer, entry.size)?;
    write_varint_u128(writer, entry.modified_ns)?;
    write_varint_u64(writer, u64::from(identity.volume))?;
    write_varint_u64(writer, identity.file_id)?;
    write_trigram_pair(writer, &entry.signature.bits, &entry.signature.folded_bits)?;
    prev_path.clear();
    prev_path.extend_from_slice(path_bytes);
    Ok(true)
}

#[cfg(test)]
pub(super) fn write_signature_entry<W: Write>(writer: &mut W, path: &Path, entry: &ContentSignatureEntry, trusted_serials: &HashSet<u32>) -> io::Result<bool> {
    let mut prev = Vec::new();
    write_signature_entry_with_prev(writer, &mut prev, path, entry, trusted_serials)
}

pub(super) fn persist_content_signature_snapshot_to(
    path: &Path,
    checkpoints: &[crate::serve_search_usn::JournalCheckpoint],
    mut rows: Vec<(PathBuf, ContentSignatureEntry)>,
) -> bool {
    if checkpoints.is_empty() {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let trusted_serials = checkpoints.iter().map(|checkpoint| checkpoint.volume_serial).collect::<HashSet<_>>();
    // Sorting by path maximizes shared directory prefixes for front-coding.
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut entry_payload = Vec::new();
    let mut prev_path = Vec::new();
    let mut entry_count = 0usize;
    for (entry_path, entry) in &rows {
        match write_signature_entry_with_prev(&mut entry_payload, &mut prev_path, entry_path, entry, &trusted_serials) {
            Ok(true) => entry_count = entry_count.saturating_add(1),
            Ok(false) => {}
            Err(_) => return false,
        }
    }
    let mut payload = Vec::with_capacity(32 + checkpoints.len() * 22 + entry_payload.len());
    let encoded = (|| -> io::Result<()> {
        write_varint_usize(&mut payload, CONTENT_SIGNATURE_WORDS)?;
        write_varint_usize(&mut payload, checkpoints.len())?;
        write_varint_usize(&mut payload, entry_count)?;
        write_snapshot_checkpoints(&mut payload, checkpoints)?;
        payload.extend_from_slice(&entry_payload);
        Ok(())
    })();
    if encoded.is_err() {
        return false;
    }
    write_verified_snapshot(path, CONTENT_SIGNATURE_SNAPSHOT_MAGIC, CONTENT_SIGNATURE_SNAPSHOT_VERSION, &payload)
}

pub(super) fn persist_content_signature_cache() {
    let dirty = CONTENT_SIGNATURE_CACHE_DIRTY.swap(0, Ordering::AcqRel);
    if dirty == 0 {
        return;
    }
    sync_cached_signature_volumes();
    let checkpoints = crate::serve_search_usn::journal_checkpoints();
    if checkpoints.is_empty() {
        return;
    }
    let Some(path) = content_signature_snapshot_path() else {
        return;
    };
    let mut rows = Vec::new();
    for shard in content_signature_cache() {
        let cache = lock_recover(shard);
        for (entry_path, entry) in cache.iter() {
            rows.push((entry_path.clone(), entry.clone()));
        }
    }
    if !persist_content_signature_snapshot_to(&path, &checkpoints, rows) {
        CONTENT_SIGNATURE_CACHE_DIRTY.fetch_add(dirty, Ordering::Relaxed);
    }
}

pub(super) fn schedule_content_signature_cache_persist() {
    if CONTENT_SIGNATURE_CACHE_DIRTY.load(Ordering::Acquire) == 0
        || CONTENT_SIGNATURE_CACHE_PERSISTING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
    {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(50));
        persist_content_signature_cache();
        CONTENT_SIGNATURE_CACHE_PERSISTING.store(false, Ordering::Release);
        if CONTENT_SIGNATURE_CACHE_DIRTY.load(Ordering::Acquire) > 0 {
            schedule_content_signature_cache_persist();
        }
    });
}

pub(super) fn file_metadata_cache() -> &'static [Mutex<HashMap<PathBuf, FileMetadataEntry>>; CONTENT_SIGNATURE_CACHE_SHARDS] {
    FILE_METADATA_CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::new(HashMap::new())))
}

pub(super) fn trusted_usn_volumes() -> &'static Mutex<HashSet<u32>> {
    TRUSTED_USN_VOLUMES.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(super) fn trusted_watch_roots() -> &'static RwLock<HashSet<PathBuf>> {
    TRUSTED_WATCH_ROOTS.get_or_init(|| RwLock::new(HashSet::new()))
}

#[derive(Clone)]
pub(super) struct TrustSnapshot {
    pub(super) usn_volumes: Arc<HashSet<u32>>,
    pub(super) watch_roots: Arc<Vec<PathBuf>>,
}

impl TrustSnapshot {
    pub(super) fn capture() -> Self {
        Self {
            usn_volumes: Arc::new(lock_recover(trusted_usn_volumes()).clone()),
            watch_roots: Arc::new(read_recover(trusted_watch_roots()).iter().cloned().collect()),
        }
    }

    pub(super) fn watcher_covers(&self, path: &Path) -> bool {
        self.watch_roots.iter().any(|root| path.starts_with(root) || path_starts_with(path, root))
    }
}

pub(super) fn apply_content_signature_journal_sync(result: crate::serve_search_usn::SyncResult) {
    let mut trusted = lock_recover(trusted_usn_volumes());
    let Some(serial) = result.volume_serial.filter(|_| result.trusted) else {
        trusted.clear();
        drop(trusted);
        for shard in raw_content_signature_cache() {
            lock_recover(shard).retain(|_, entry| !entry.persisted);
        }
        CONTENT_SIGNATURE_CACHE_DIRTY.fetch_add(1, Ordering::Relaxed);
        return;
    };
    trusted.insert(serial);
    drop(trusted);
    if result.changed.is_empty() {
        return;
    }
    CONTENT_SIGNATURE_CACHE_DIRTY.fetch_add(1, Ordering::Relaxed);
    let changed = |identity: Option<crate::serve_search_usn::FileIdentity>| {
        identity.is_some_and(|identity| identity.volume == serial && result.changed.contains(&identity.file_id))
    };
    for shard in content_signature_cache() {
        lock_recover(shard).retain(|_, entry| !changed(entry.identity));
    }
    for shard in file_metadata_cache() {
        lock_recover(shard).retain(|_, entry| !changed(entry.identity));
    }
}

pub(super) fn refresh_content_signature_journals(targets: &[String], cwd: &Path) {
    ensure_content_signature_cache_loaded();
    // Path::join replaces the base when the target is absolute.
    let absolute_targets = targets.iter().map(|target| cwd.join(target)).collect::<Vec<_>>();
    let mut volumes = HashSet::new();
    for absolute in absolute_targets {
        if let Some(volume) = crate::serve_search_usn::volume_for_path(&absolute) {
            volumes.insert(volume);
        }
    }
    for volume in volumes {
        apply_content_signature_journal_sync(crate::serve_search_usn::sync_volume(volume));
    }
}

pub(super) fn content_signature_shard(path: &Path) -> usize {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish() as usize & (CONTENT_SIGNATURE_CACHE_SHARDS - 1)
}

pub(super) fn trigram_bits(first: u8, second: u8, third: u8) -> (usize, usize) {
    let packed = ((first as u32) << 16) | ((second as u32) << 8) | third as u32;
    let one = packed.wrapping_mul(0x9E37_79B1) as usize & (CONTENT_SIGNATURE_BITS - 1);
    let two = packed.rotate_left(13).wrapping_mul(0x85EB_CA6B) as usize & (CONTENT_SIGNATURE_BITS - 1);
    (one, two)
}

pub(super) fn literal_trigram_requirements(parsed: &ParsedArgs) -> Option<Vec<Vec<(usize, usize)>>> {
    if parsed.patterns.is_empty() {
        return None;
    }
    let mut all = Vec::with_capacity(parsed.patterns.len());
    for pattern in &parsed.patterns {
        let literal = if parsed.fixed_strings { pattern.as_bytes().to_vec() } else { mandatory_regex_literal(pattern)? };
        if literal.len() < 3 || (parsed.case_insensitive && !literal.is_ascii()) {
            return None;
        }
        let folded;
        let bytes = if parsed.case_insensitive {
            folded = literal.iter().map(|byte| byte.to_ascii_lowercase()).collect::<Vec<_>>();
            folded.as_slice()
        } else {
            literal.as_slice()
        };
        all.push(bytes.windows(3).map(|window| trigram_bits(window[0], window[1], window[2])).collect());
    }
    Some(all)
}

pub(super) fn mandatory_regex_literal(pattern: &str) -> Option<Vec<u8>> {
    let bytes = pattern.as_bytes();
    let mut index = usize::from(bytes.first() == Some(&b'^'));
    let end = bytes.len().saturating_sub(usize::from(bytes.last() == Some(&b'$')));
    let mut runs = Vec::<Vec<u8>>::new();
    let mut current = Vec::new();
    while index < end {
        if bytes[index] == b'\\' {
            index += 1;
            let escaped = *bytes.get(index)?;
            if !b".*+?()[]{}|^$\\".contains(&escaped) {
                return None;
            }
            current.push(escaped);
            index += 1;
            continue;
        }
        if bytes[index] == b'.' {
            if !current.is_empty() {
                runs.push(std::mem::take(&mut current));
            }
            index += 1;
            if index < end && matches!(bytes[index], b'*' | b'+') {
                index += 1;
            }
            continue;
        }
        if b"*+?()[]{}|^$".contains(&bytes[index]) {
            return None;
        }
        current.push(bytes[index]);
        index += 1;
    }
    if !current.is_empty() {
        runs.push(current);
    }
    runs.into_iter().max_by_key(Vec::len)
}

/// Modification time in nanoseconds since the epoch, or `None` when the
/// platform or filesystem cannot report one.
fn modified_ns(metadata: &std::fs::Metadata) -> Option<u128> {
    Some(metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos())
}

pub(super) fn file_content_fingerprint(path: &Path) -> Option<(u64, u128)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), modified_ns(&metadata)?))
}

pub(super) fn file_mtime_ms(path: &Path, trust: &TrustSnapshot) -> Option<u128> {
    let shard = content_signature_shard(path);
    let cached = {
        let cache = lock_recover(&file_metadata_cache()[shard]);
        cache.get(path).cloned()
    };
    if let Some(entry) = cached.as_ref()
        && entry.identity.is_some_and(|identity| trust.usn_volumes.contains(&identity.volume))
    {
        return Some(entry.mtime_ms);
    }
    let (metadata, identity) = crate::serve_search_usn::metadata_and_identity(path)?;
    let modified_ns = modified_ns(&metadata)?;
    if cached.as_ref().is_some_and(|entry| entry.size == metadata.len() && entry.modified_ns == modified_ns) {
        return cached.map(|entry| entry.mtime_ms);
    }
    let entry = FileMetadataEntry { size: metadata.len(), modified_ns, mtime_ms: modified_ns / 1_000_000, identity };
    let mtime_ms = entry.mtime_ms;
    lock_recover(&file_metadata_cache()[shard]).insert(path.to_path_buf(), entry);
    Some(mtime_ms)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CachedSignatureState {
    Missing,
    Reusable,
    Excludes,
}

pub(super) fn cached_signature_state(path: &Path, requirements: &[Vec<(usize, usize)>], folded: bool, trust: &TrustSnapshot) -> CachedSignatureState {
    let shard = content_signature_shard(path);
    let watcher_trusted = trust.watcher_covers(path);
    let entry = {
        let cache = lock_recover(&content_signature_cache()[shard]);
        let Some(entry) = cache.get(path) else {
            return CachedSignatureState::Missing;
        };
        let usn_trusted = entry.identity.is_some_and(|identity| trust.usn_volumes.contains(&identity.volume));
        if usn_trusted || (!entry.persisted && watcher_trusted) {
            return reusable_signature_state(&entry.signature, requirements, folded);
        }
        entry.clone()
    };
    let Some((size, modified_ns)) = file_content_fingerprint(path) else {
        return CachedSignatureState::Missing;
    };
    if entry.size != size || entry.modified_ns != modified_ns {
        let mut cache = lock_recover(&content_signature_cache()[shard]);
        cache.remove(path);
        return CachedSignatureState::Missing;
    }
    reusable_signature_state(&entry.signature, requirements, folded)
}

/// What a trusted cached signature says about this request: the file cannot
/// contain every required trigram, or it has to be scanned.
fn reusable_signature_state(signature: &TrigramSignature, requirements: &[Vec<(usize, usize)>], folded: bool) -> CachedSignatureState {
    if !requirements.is_empty() && signature_excludes_requirements(signature, requirements, folded) {
        CachedSignatureState::Excludes
    } else {
        CachedSignatureState::Reusable
    }
}

pub(super) fn signature_excludes_requirements(signature: &TrigramSignature, requirements: &[Vec<(usize, usize)>], folded: bool) -> bool {
    requirements.iter().all(|pattern| pattern.iter().any(|&(first, second)| !signature.contains(first, second, folded)))
}

pub(super) fn remember_content_signature(path: &Path, signature: &TrigramSignature, identity: Option<crate::serve_search_usn::FileIdentity>) {
    if !signature.complete {
        return;
    }
    // The watcher sees only resolved paths, never a link's target.
    if !is_canonical_path(path) {
        return;
    }
    let Some((size, modified_ns)) = file_content_fingerprint(path) else {
        return;
    };
    let mut cache = lock_recover(&content_signature_cache()[content_signature_shard(path)]);
    if cache.len() >= CONTENT_SIGNATURE_CACHE_MAX / CONTENT_SIGNATURE_CACHE_SHARDS
        && let Some(oldest) = cache.keys().next().cloned()
    {
        cache.remove(&oldest);
    }
    cache.insert(path.to_path_buf(), ContentSignatureEntry { size, modified_ns, identity, persisted: false, signature: signature.clone() });
    CONTENT_SIGNATURE_CACHE_DIRTY.fetch_add(1, Ordering::Relaxed);
}

pub(super) static SIGNATURE_PREWARM_RUNNING: AtomicBool = AtomicBool::new(false);

pub(super) fn schedule_signature_prewarm(files: Arc<Vec<PathBuf>>) {
    if SIGNATURE_PREWARM_RUNNING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let mut total_bytes = 0u64;
        let mut buffer = vec![0u8; 256 * 1024];
        for path in files.iter().take(8_192) {
            if lock_recover(&raw_content_signature_cache()[content_signature_shard(path)]).contains_key(path) {
                continue;
            }
            let Ok(metadata) = fs::metadata(path) else {
                continue;
            };
            total_bytes = total_bytes.saturating_add(metadata.len());
            if total_bytes > 256 * 1024 * 1024 {
                break;
            }
            let Ok(mut file) = File::open(path) else {
                continue;
            };
            let identity = crate::serve_search_usn::file_identity(&file);
            let mut signature = TrigramSignature::new();
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => {
                        signature.complete = true;
                        break;
                    }
                    Ok(read) => signature.push(&buffer[..read]),
                    Err(_) => break,
                }
            }
            remember_content_signature(path, &signature, identity);
        }
        SIGNATURE_PREWARM_RUNNING.store(false, Ordering::Release);
    });
}

fn invalidate_path_keyed_shards<T>(
    resident: &'static [Mutex<HashMap<PathBuf, T>>; CONTENT_SIGNATURE_CACHE_SHARDS],
    whole: impl FnOnce() -> &'static [Mutex<HashMap<PathBuf, T>>; CONTENT_SIGNATURE_CACHE_SHARDS],
    paths: &[PathBuf],
    recursive: bool,
) {
    if !recursive && !paths.is_empty() {
        for path in paths {
            lock_recover(&resident[content_signature_shard(path)]).remove(path);
        }
        return;
    }
    for shard in whole() {
        let mut cache = lock_recover(shard);
        if paths.is_empty() {
            cache.clear();
        } else {
            cache.retain(|cached, _| !paths.iter().any(|changed| FileListStore::paths_overlap(cached, changed)));
        }
    }
}

pub(super) fn invalidate_content_signatures(paths: &[PathBuf], recursive: bool) {
    invalidate_path_keyed_shards(raw_content_signature_cache(), content_signature_cache, paths, recursive);
}

pub(super) fn invalidate_file_metadata(paths: &[PathBuf], recursive: bool) {
    invalidate_path_keyed_shards(file_metadata_cache(), file_metadata_cache, paths, recursive);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigram_signature_push_matches_chunked_and_whole_inputs() {
        let input = b"AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        let mut whole = TrigramSignature::new();
        whole.push(input);

        // Feed 1-byte and mixed-size chunks to verify warmup and sliding-window carryover.
        let mut chunked = TrigramSignature::new();
        chunked.push(&[]);
        chunked.push(&input[..1]);
        chunked.push(&input[1..2]);
        chunked.push(&input[2..5]);
        chunked.push(&input[5..]);

        assert_eq!(whole.bits, chunked.bits);
        assert_eq!(whole.folded_bits, chunked.folded_bits);
        assert_eq!(whole.previous, chunked.previous);
        assert_eq!(whole.folded_previous, chunked.folded_previous);
        assert_eq!(whole.seen, chunked.seen);

        let (f, s) = trigram_bits(b'a', b'b', b'c');
        assert!(whole.contains(f, s, true));
        assert!(!whole.contains(f, s, false));
        let (f_exact, s_exact) = trigram_bits(b'A', b'b', b'C');
        assert!(whole.contains(f_exact, s_exact, false));
    }
}
