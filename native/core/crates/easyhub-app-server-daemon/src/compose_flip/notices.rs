use std::sync::Arc;

/// The first-start downloads of the memory runtime as desktop notices (key `memory-runtime:<stage>`, code `memory-runtime-preparing`, param `stage`):
/// raised by the first bytes of a download and removed when it ends, so the desktop shows "setting up" once per download and the first start does not look hung.
pub(super) struct MemoryStartNotices {
    notices: Arc<easyhub_core_domains::notify::desktop_notice::DesktopNotices>,
}

impl MemoryStartNotices {
    pub(super) const DATABASE: &'static str = "database";
    pub(super) const EMBEDDING: &'static str = "embedding";

    pub(super) fn new(notices: Arc<easyhub_core_domains::notify::desktop_notice::DesktopNotices>) -> Arc<Self> {
        Arc::new(Self { notices })
    }

    pub(super) fn key(stage: &str) -> String {
        format!("memory-runtime:{stage}")
    }

    pub(super) fn raise(&self, stage: &'static str) {
        self.notices.raise(&Self::key(stage), "memory-runtime-preparing", &[("stage", stage)]);
    }

    pub(super) fn clear(&self, stage: &'static str) {
        self.notices.clear(&Self::key(stage));
    }

    /// The sink of a download of `stage`: its bytes raise the notice.
    pub(super) fn sink(self: &Arc<Self>, stage: &'static str) -> easyhub_services::model_install::ProgressSink {
        let notices = self.clone();
        Arc::new(move |_progress| notices.raise(stage))
    }

    /// The embedding model's install ends (done, failed or cancelled) when its provider ticks with no install running: the notice goes then.
    pub(super) fn follow_embedding_install(
        self: &Arc<Self>,
        provider: Arc<easyhub_services::memory::embed::provider::EmbeddingProvider>,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        let notices = self.clone();
        let mut ticks = provider.tick().subscribe();
        drop(easyhub_rt::spawn("memory-embedding-install-notice", easyhub_rt::TaskClass::Work, async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => return,
                    changed = ticks.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if !provider.is_installing() {
                            notices.clear(Self::EMBEDDING);
                        }
                    }
                }
            }
        }));
    }
}
