use std::cell::RefCell;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stage {
    BeforeRename,
    Renamed,
}

type Hook = Box<dyn FnMut(Stage, &Path, &Path)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = RefCell::new(None);
}

/// Runs `hook(stage, target, tmp)` at every barrier on this thread until the guard drops.
pub(super) fn set(hook: impl FnMut(Stage, &Path, &Path) + 'static) -> Guard {
    HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    Guard
}

pub(super) struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        HOOK.with(|slot| *slot.borrow_mut() = None);
    }
}

pub(super) fn reach(stage: Stage, target: &Path, tmp: &Path) {
    let taken = HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(mut hook) = taken {
        hook(stage, target, tmp);
        HOOK.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = Some(hook);
            }
        });
    }
}
