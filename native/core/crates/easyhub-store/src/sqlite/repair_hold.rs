use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

type Held = (PathBuf, String, std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
static HELD: Mutex<Option<Held>> = Mutex::new(None);

/// The repair of `session` in `data` starts once the returned sender sends (or is dropped); the receiver is told when
/// the repairs got to it and wait there.
pub fn hold(data: &Path, session: &str) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
    let (release, held) = std::sync::mpsc::channel();
    let (arrive, arrived) = std::sync::mpsc::channel();
    *HELD.lock().expect("seam") = Some((data.to_path_buf(), session.to_owned(), arrive, held));
    (release, arrived)
}

pub(super) fn wait_if_held(data: &Path, session: &str) {
    let mut slot = HELD.lock().expect("seam");
    if slot.as_ref().is_some_and(|(at, of, ..)| at == data && of == session) {
        let (_, _, arrive, held) = slot.take().expect("held");
        drop(slot);
        let _ = arrive.send(());
        let _ = held.recv();
    }
}
