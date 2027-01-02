// Binary framing for on-disk caches plus the file-list (inventory)
// snapshot: load at startup, persist on a debounced background thread.
use super::*;

pub(super) const INVENTORY_SNAPSHOT_MAGIC: &[u8; 8] = b"MDINV002";
pub(super) const INVENTORY_SNAPSHOT_VERSION: u32 = 4;
pub(super) const INVENTORY_SNAPSHOT_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub(super) const INVENTORY_SNAPSHOT_MAX_STRING_BYTES: usize = 1024 * 1024;

// WHY: unique suffix per snapshot replacement prevents concurrent writers from clobbering each other's temp file.
static SNAPSHOT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// WHY: bit 4 in entry flags indicates every stored file path is relative to the operand root.
const ENTRY_FLAG_ALL_RELATIVE: u8 = 16;

pub(super) fn inventory_snapshot_path() -> Option<PathBuf> {
    content_signature_snapshot_path().map(|path| path.with_file_name("file-inventories-v1.bin"))
}

pub(super) fn read_snapshot_u16<R: Read>(reader: &mut R) -> io::Result<u16> {
    let mut bytes = [0u8; 2];
    reader.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

pub(super) fn read_snapshot_u32<R: Read>(reader: &mut R) -> io::Result<u32> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

pub(super) fn read_snapshot_u64<R: Read>(reader: &mut R) -> io::Result<u64> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

#[cfg(test)]
pub(super) fn read_snapshot_u128<R: Read>(reader: &mut R) -> io::Result<u128> {
    let mut bytes = [0u8; 16];
    reader.read_exact(&mut bytes)?;
    Ok(u128::from_le_bytes(bytes))
}

pub(super) fn read_snapshot_i64<R: Read>(reader: &mut R) -> io::Result<i64> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(i64::from_le_bytes(bytes))
}

/// The journal checkpoints a snapshot carries, in file order. Both on-disk
/// caches frame them identically, so they are decoded in one place.
pub(super) fn read_snapshot_checkpoints<R: Read>(reader: &mut R, count: usize) -> io::Result<Vec<crate::serve_search_usn::JournalCheckpoint>> {
    let mut checkpoints = Vec::with_capacity(count);
    for _ in 0..count {
        checkpoints.push(crate::serve_search_usn::JournalCheckpoint {
            volume: read_snapshot_u16(reader)?,
            volume_serial: read_snapshot_u32(reader)?,
            journal_id: read_snapshot_u64(reader)?,
            next_usn: read_snapshot_i64(reader)?,
        });
    }
    Ok(checkpoints)
}

/// Encode `checkpoints` in the framing `read_snapshot_checkpoints` decodes.
pub(super) fn write_snapshot_checkpoints<W: Write>(writer: &mut W, checkpoints: &[crate::serve_search_usn::JournalCheckpoint]) -> io::Result<()> {
    for checkpoint in checkpoints {
        writer.write_all(&checkpoint.volume.to_le_bytes())?;
        writer.write_all(&checkpoint.volume_serial.to_le_bytes())?;
        writer.write_all(&checkpoint.journal_id.to_le_bytes())?;
        writer.write_all(&checkpoint.next_usn.to_le_bytes())?;
    }
    Ok(())
}

/// Write a snapshot through a sibling temp file, then move it over `path`.
/// `write` must flush what it wrote. Returns false — with the temp file
/// removed and the previous snapshot untouched — when any step fails.
pub(super) fn replace_snapshot_file(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>) -> bool {
    let seq = SNAPSHOT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("tmp-{}-{seq}", std::process::id()));
    let written = File::create(&temp).and_then(|file| write(&mut BufWriter::new(file))).is_ok();
    // Rename replaces an existing destination atomically, so a crash never
    // leaves the directory without a snapshot.
    if !written || fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    true
}

/// One cached inventory: the walk key it answers, its sorted file list and the
/// accounting a restored cache entry carries. Paths are stored relative to
/// `operand` with front-coding and varint counts (~4x-9x smaller on disk).
pub(super) fn read_inventory_entry<R: Read>(reader: &mut R, now: Instant, ttl: Duration) -> io::Result<(WalkKey, ReadyEntry)> {
    let operand_raw = read_compact_str(reader, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
    let operand = PathBuf::from(wire_path(Path::new(&operand_raw)));
    let root_prefix = normalized_root_prefix(&operand);
    let volume = u32::try_from(read_varint_u64(reader)?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "inventory volume"))?;
    let file_id = read_varint_u64(reader)?;
    let root_identity = Some(crate::serve_search_usn::FileIdentity { volume, file_id });
    let mut flags = [0u8; 1];
    reader.read_exact(&mut flags)?;
    let all_relative = flags[0] & ENTRY_FLAG_ALL_RELATIVE != 0;
    let max_depth = read_varint_u64(reader)?;
    let prune_count = read_varint_usize(reader, 4096, "inventory prune count")?;
    let iglob_count = read_varint_usize(reader, 4096, "inventory iglob count")?;
    let file_count = read_varint_usize(reader, 2_000_000, "inventory file count")?;
    let mut prune = Vec::with_capacity(prune_count);
    for _ in 0..prune_count {
        prune.push(read_compact_str(reader, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?);
    }
    let mut iglobs = Vec::with_capacity(iglob_count);
    for _ in 0..iglob_count {
        iglobs.push(read_compact_str(reader, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?);
    }
    let mut files = Vec::with_capacity(file_count);
    let mut prev = Vec::new();
    for _ in 0..file_count {
        let path_flag = if all_relative {
            1u8
        } else {
            let mut b = [0u8; 1];
            reader.read_exact(&mut b)?;
            b[0]
        };
        let decoded = read_front_coded(reader, &mut prev, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
        let restored = restore_operand_prefix(&root_prefix, path_flag, decoded)?;
        files.push(PathBuf::from(wire_path(Path::new(&restored))));
    }
    files.par_sort_unstable();
    files.dedup();
    let estimated_bytes = paths_storage_bytes(&files);
    Ok((
        WalkKey {
            operand,
            hidden: flags[0] & 1 != 0,
            no_ignore: flags[0] & 2 != 0,
            no_require_git: flags[0] & 4 != 0,
            directories: flags[0] & 8 != 0,
            max_depth: (max_depth != u64::from(u32::MAX)).then_some(max_depth as usize),
            prune,
            iglobs,
        },
        ReadyEntry {
            files: Arc::new(files),
            directory_failures: Arc::new(Vec::new()),
            expires_at: now + ttl,
            generation: 0,
            touched_at: now,
            estimated_bytes,
            root_identity,
        },
    ))
}

pub(super) fn load_file_list_snapshot_from(
    path: &Path,
    ttl: Duration,
) -> (HashMap<WalkKey, ReadyEntry>, Option<Vec<crate::serve_search_usn::JournalCheckpoint>>) {
    let Some(payload) = read_verified_snapshot(path, INVENTORY_SNAPSHOT_MAGIC, INVENTORY_SNAPSHOT_VERSION, INVENTORY_SNAPSHOT_MAX_BYTES) else {
        return (HashMap::new(), None);
    };
    let loaded = (|| -> io::Result<_> {
        let mut cursor = io::Cursor::new(payload.as_slice());
        let checkpoint_count = read_varint_usize(&mut cursor, 256, "inventory checkpoint count")?;
        let entry_count = read_varint_usize(&mut cursor, FILE_LIST_CACHE_MAX, "inventory entry count")?;
        let checkpoints = read_snapshot_checkpoints(&mut cursor, checkpoint_count)?;
        let mut ready = HashMap::new();
        let now = Instant::now();
        let mut total_bytes = 0usize;
        for _ in 0..entry_count {
            let (key, entry) = read_inventory_entry(&mut cursor, now, ttl)?;
            total_bytes = total_bytes.saturating_add(entry.estimated_bytes);
            if total_bytes > file_list_cache_bytes() {
                continue;
            }
            ready.insert(key, entry);
        }
        if cursor.position() as usize != payload.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "inventory trailing bytes"));
        }
        Ok((ready, checkpoints))
    })();
    match loaded {
        Ok((ready, checkpoints)) if !checkpoints.is_empty() => {
            crate::serve_search_usn::restore_journal_checkpoints(&checkpoints);
            (ready, Some(checkpoints))
        }
        _ => {
            remove_damaged_cache_file(path);
            (HashMap::new(), None)
        }
    }
}

pub(super) fn load_file_list_snapshot() -> (HashMap<WalkKey, ReadyEntry>, Option<Vec<crate::serve_search_usn::JournalCheckpoint>>) {
    ensure_content_signature_cache_loaded();
    let Some(ttl) = file_list_ttl() else {
        return (HashMap::new(), None);
    };
    let Some(path) = inventory_snapshot_path() else {
        return (HashMap::new(), None);
    };
    load_file_list_snapshot_from(&path, ttl)
}

pub(super) fn write_inventory_entry<W: Write>(
    writer: &mut W,
    key: &WalkKey,
    files: &[PathBuf],
    root_identity: crate::serve_search_usn::FileIdentity,
) -> io::Result<()> {
    let operand_wire = wire_path(&key.operand);
    let root_prefix = normalized_root_prefix(&key.operand);
    let normalized_files: Vec<String> = files.iter().map(|file| wire_path(file)).collect();
    let all_relative = !root_prefix.is_empty() && normalized_files.iter().all(|path| path.strip_prefix(&root_prefix).is_some_and(|rel| !rel.is_empty()));

    write_compact_str(writer, &operand_wire, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
    write_varint_u64(writer, u64::from(root_identity.volume))?;
    write_varint_u64(writer, root_identity.file_id)?;
    let flags = u8::from(key.hidden)
        | (u8::from(key.no_ignore) << 1)
        | (u8::from(key.no_require_git) << 2)
        | (u8::from(key.directories) << 3)
        | if all_relative { ENTRY_FLAG_ALL_RELATIVE } else { 0 };
    writer.write_all(&[flags])?;
    write_varint_u64(writer, u64::from(key.max_depth.map(|depth| depth as u32).unwrap_or(u32::MAX)))?;
    write_varint_usize(writer, key.prune.len())?;
    write_varint_usize(writer, key.iglobs.len())?;
    write_varint_usize(writer, normalized_files.len())?;
    for prune in &key.prune {
        write_compact_str(writer, prune, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
    }
    for glob in &key.iglobs {
        write_compact_str(writer, glob, INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
    }
    let mut prev: &[u8] = &[];
    for normalized in &normalized_files {
        let (flag, slice) = strip_operand_prefix(&root_prefix, normalized);
        if !all_relative {
            writer.write_all(&[flag])?;
        }
        write_front_coded(writer, prev, slice.as_bytes(), INVENTORY_SNAPSHOT_MAX_STRING_BYTES)?;
        prev = slice.as_bytes();
    }
    Ok(())
}

pub(super) fn persist_file_list_snapshot_to(
    path: &Path,
    checkpoints: &[crate::serve_search_usn::JournalCheckpoint],
    entries: &[(WalkKey, Arc<Vec<PathBuf>>, crate::serve_search_usn::FileIdentity)],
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
    let mut payload = Vec::new();
    let encoded = (|| -> io::Result<()> {
        write_varint_usize(&mut payload, checkpoints.len())?;
        write_varint_usize(&mut payload, entries.len())?;
        write_snapshot_checkpoints(&mut payload, checkpoints)?;
        for (key, files, root_identity) in entries {
            write_inventory_entry(&mut payload, key, files, *root_identity)?;
        }
        Ok(())
    })();
    if encoded.is_err() {
        return false;
    }
    write_verified_snapshot(path, INVENTORY_SNAPSHOT_MAGIC, INVENTORY_SNAPSHOT_VERSION, &payload)
}

pub(super) fn persist_file_list_snapshot(ready_cache: &Mutex<HashMap<WalkKey, ReadyEntry>>) {
    let Some(path) = inventory_snapshot_path() else {
        return;
    };
    let checkpoints = crate::serve_search_usn::journal_checkpoints();
    if checkpoints.is_empty() {
        return;
    }
    let entries = lock_recover(ready_cache)
        .iter()
        .filter(|(_, entry)| entry.directory_failures.is_empty())
        .filter_map(|(key, entry)| entry.root_identity.map(|identity| (key.clone(), Arc::clone(&entry.files), identity)))
        .collect::<Vec<_>>();
    let _ = persist_file_list_snapshot_to(&path, &checkpoints, &entries);
}

pub(super) static INVENTORY_SNAPSHOT_DIRTY: AtomicBool = AtomicBool::new(false);
pub(super) static INVENTORY_SNAPSHOT_WRITING: AtomicBool = AtomicBool::new(false);

pub(super) fn schedule_file_list_snapshot(ready: Arc<Mutex<HashMap<WalkKey, ReadyEntry>>>) {
    INVENTORY_SNAPSHOT_DIRTY.store(true, Ordering::Release);
    if INVENTORY_SNAPSHOT_WRITING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    std::thread::spawn(move || {
        loop {
            INVENTORY_SNAPSHOT_DIRTY.store(false, Ordering::Release);
            persist_file_list_snapshot(&ready);
            if !INVENTORY_SNAPSHOT_DIRTY.swap(false, Ordering::AcqRel) {
                break;
            }
        }
        INVENTORY_SNAPSHOT_WRITING.store(false, Ordering::Release);
        if INVENTORY_SNAPSHOT_DIRTY.load(Ordering::Acquire) {
            schedule_file_list_snapshot(ready);
        }
    });
}

#[cfg(test)]
mod replace_tests {
    use super::*;

    #[test]
    fn replacing_a_snapshot_keeps_the_previous_one_until_the_new_one_lands() {
        let dir = std::env::temp_dir().join(format!("easyhub-snapshot-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("snapshot.bin");
        assert!(replace_snapshot_file(&path, |w| w.write_all(b"old")));
        let failed = replace_snapshot_file(&path, |w| {
            w.write_all(b"partial")?;
            Err(io::Error::other("fixture write failure"))
        });
        assert!(!failed);
        assert_eq!(fs::read(&path).expect("previous snapshot"), b"old");
        assert!(replace_snapshot_file(&path, |w| w.write_all(b"new")));
        assert_eq!(fs::read(&path).expect("replaced snapshot"), b"new");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inventory_snapshot_shrinks_over_3x_and_safely_rebuilds_damaged_or_foreign_caches() {
        let dir = std::env::temp_dir().join(format!("easyhub-inv-compact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("file-inventories-v1.bin");
        let operand = PathBuf::from("/workspace/monorepo/packages/feature-area");
        let mut files = Vec::new();
        for module in 0..20 {
            for idx in 0..25 {
                files.push(operand.join(format!("src/modules/domain_{module:02}/components/widget_{idx:02}.tsx")));
            }
        }
        files.sort();
        // Legacy uncompressed size: 4-byte length prefix + full absolute path string per entry.
        let legacy_bytes: usize = files.iter().map(|f| 4 + wire_path(f).len()).sum();

        let key = WalkKey {
            operand: operand.clone(),
            hidden: false,
            no_ignore: false,
            no_require_git: true,
            directories: false,
            max_depth: None,
            prune: Vec::new(),
            iglobs: Vec::new(),
        };
        let checkpoints = vec![crate::serve_search_usn::JournalCheckpoint { volume: 67, volume_serial: 7, journal_id: 99, next_usn: 1024 }];
        let entries = vec![(key.clone(), Arc::new(files.clone()), crate::serve_search_usn::FileIdentity { volume: 7, file_id: 1 })];
        assert!(persist_file_list_snapshot_to(&path, &checkpoints, &entries));

        let compact_bytes = fs::metadata(&path).unwrap().len() as usize;
        assert!(compact_bytes * 3 <= legacy_bytes, "expected >= 3x shrink for inventory snapshot: compact={compact_bytes}, legacy={legacy_bytes}");

        let (loaded, loaded_cp) = load_file_list_snapshot_from(&path, Duration::from_secs(30));
        assert_eq!(loaded_cp.as_ref().map(Vec::len), Some(1));
        assert_eq!(*loaded.get(&key).expect("restored entry").files, files);

        // 1. Bit-flipped damaged cache is safely removed and returns empty state for rebuild.
        let mut corrupted = fs::read(&path).unwrap();
        let mid = corrupted.len() / 2;
        corrupted[mid] ^= 0xFF;
        fs::write(&path, &corrupted).unwrap();
        let (rebuilt, rebuilt_cp) = load_file_list_snapshot_from(&path, Duration::from_secs(30));
        assert!(rebuilt.is_empty() && rebuilt_cp.is_none());
        assert!(!path.exists(), "damaged cache must be removed so server rebuilds cleanly");

        // 2. Foreign / legacy magic cache is safely removed instead of failing.
        fs::write(&path, b"MDINV001\x03\x00\x00\x00foreign-payload-data-padding").unwrap();
        let (foreign, foreign_cp) = load_file_list_snapshot_from(&path, Duration::from_secs(30));
        assert!(foreign.is_empty() && foreign_cp.is_none());
        assert!(!path.exists(), "foreign cache must be removed for safe rebuild");

        // 3. Re-persisting after removal succeeds cleanly.
        assert!(persist_file_list_snapshot_to(&path, &checkpoints, &entries));
        let (after_rebuild, _) = load_file_list_snapshot_from(&path, Duration::from_secs(30));
        assert_eq!(*after_rebuild.get(&key).expect("rebuilt entry").files, files);

        let _ = fs::remove_dir_all(&dir);
    }
}
