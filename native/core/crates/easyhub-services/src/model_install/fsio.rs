//! File access of the model install and memory paths as lane jobs. An async path never touches
//! the file system itself: each call here hands the blocking body to the lane the caller owns
//! and awaits the answer. A job that cannot be queued or is dropped is an `io::Error`.

use std::io;
use std::path::{Path, PathBuf};

use easyhub_fsio::{IoLane, WriteLane};

use crate::lane::{in_lane, io_in_lane};

/// Received bytes are written in batches of this size, one lane job per batch.
const WRITE_BATCH: usize = 1 << 20;

pub async fn read<L: IoLane>(lane: L, path: &Path) -> io::Result<Vec<u8>> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::read(proof, path)).await
}

pub async fn read_to_string<L: IoLane>(lane: L, path: &Path) -> io::Result<String> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::read_to_string(proof, path)).await
}

pub async fn write<L: WriteLane>(lane: L, path: &Path, bytes: Vec<u8>) -> io::Result<()> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::write(proof, path, bytes)).await
}

pub async fn create_dir_all<L: WriteLane>(lane: L, path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::create_dir_all(proof, path)).await
}

pub async fn rename<L: WriteLane>(lane: L, from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (from.to_owned(), to.to_owned());
    io_in_lane(lane, move |proof| easyhub_fsio::rename(proof, from, to)).await
}

pub async fn remove_file<L: WriteLane>(lane: L, path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::remove_file(proof, path)).await
}

pub async fn remove_dir<L: WriteLane>(lane: L, path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::remove_dir(proof, path)).await
}

/// Removes `path` and everything in it; a missing one is no error (`rmSync(path, { recursive: true, force: true })`).
pub async fn remove_dir_all<L: WriteLane>(lane: L, path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_core_base::support::remove_dir_all_forced(proof, &path).map_err(|failure| failure.error)).await
}

/// The names directly inside `path`; a directory that cannot be read has none (`readdirSync` in a
/// `try`).
pub async fn list_names<L: IoLane>(lane: L, path: &Path) -> Vec<String> {
    let path = path.to_owned();
    let names = io_in_lane(lane, move |proof| match easyhub_fsio::read_dir(proof, path) {
        Ok(read) => Ok(read.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()),
        Err(_) => Ok(Vec::new()),
    })
    .await;
    names.unwrap_or_default()
}

/// Makes the file runnable (`chmodSync(path, 0o755)`, best effort); nothing to do off Unix.
pub async fn make_executable<L: WriteLane>(lane: L, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = path.to_owned();
        let _ = io_in_lane(lane, move |proof| easyhub_fsio::set_permissions(proof, path, std::fs::Permissions::from_mode(0o755))).await;
    }
    #[cfg(not(unix))]
    let _ = (lane, path);
}

/// Whether `path` exists; a lane failure is an error, not "absent".
pub async fn exists<L: IoLane>(lane: L, path: &Path) -> io::Result<bool> {
    let path = path.to_owned();
    in_lane(lane, move |proof| easyhub_fsio::exists(proof, path).unwrap_or(false)).await
}

/// Whether `path` exists, `false` only when it is confirmed absent: a metadata failure other than "not found" is an error.
pub async fn exists_confirmed<L: IoLane>(lane: L, path: &Path) -> io::Result<bool> {
    let path = path.to_owned();
    io_in_lane(lane, move |proof| easyhub_fsio::exists(proof, path)).await
}

/// A file being written in lane-sized batches: created, written and synced on `lane`.
pub struct LaneWriter<L: WriteLane> {
    lane: L,
    file: Option<easyhub_fsio::File>,
    pending: Vec<u8>,
}

impl<L: WriteLane> LaneWriter<L> {
    pub async fn create(lane: L, path: &Path) -> io::Result<Self> {
        let path: PathBuf = path.to_owned();
        let file = io_in_lane(lane, move |proof| easyhub_fsio::File::create(proof, path)).await?;
        Ok(Self { lane, file: Some(file), pending: Vec::new() })
    }

    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() >= WRITE_BATCH { self.flush().await } else { Ok(()) }
    }

    async fn flush(&mut self) -> io::Result<()> {
        use std::io::Write;
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut file = self.file.take().ok_or_else(|| io::Error::other("the file is closed"))?;
        let batch = std::mem::take(&mut self.pending);
        // The handle comes back with the answer, so a failed write leaves it with the caller.
        let (file, written) = in_lane(self.lane, move |_proof| {
            let written = file.write_all(&batch);
            (file, written)
        })
        .await?;
        self.file = Some(file);
        written
    }

    /// Writes what is pending and syncs the file to disk.
    pub async fn finish(mut self) -> io::Result<()> {
        self.flush().await?;
        let file = self.file.take().ok_or_else(|| io::Error::other("the file is closed"))?;
        io_in_lane(self.lane, move |proof| file.sync_all(proof)).await
    }
}
