//! Client submission receipts and their in-flight joins.

use super::*;

/// A send admitted and not yet answered, shared with the task that hears its answer: the retries that joined it, then the
/// answer they and later retries get. `Settled(None)`: it failed or got no answer, so a later send is a new attempt.
pub(super) enum PendingSubmission {
    Waiting(Vec<Waiter>),
    Settled(Option<Value>),
}

/// The receipts of the thread's client submissions (`clientSubmissionId`), by id: the answer each committed acceptance got
/// (`{kind:"started", turnId}` or `{kind:"queued", queuedId}`). Its authority is the first committed acceptance record,
/// which the store indexes; this is what the actor has seen of it, and the sends admitted but not yet answered.
#[derive(Default)]
pub(super) struct Submissions {
    pub(super) order: std::collections::VecDeque<String>,
    pub(super) answers: std::collections::HashMap<String, Value>,
    /// The admitted sends whose answer is not known yet (their records are not durable): a retry joins one and hears what it
    /// hears, success or failure, never a speculative success.
    pub(super) pending: std::collections::HashMap<String, Arc<std::sync::Mutex<PendingSubmission>>>,
}

/// The trimmed `clientSubmissionId` of a start, if it names one.
pub(super) fn submission_id(input: &TurnInput) -> Option<&str> {
    input.options.as_ref().and_then(|options| options.client_submission_id.as_deref()).map(easyhub_js::js_trim).filter(|id| !id.is_empty())
}

impl Submissions {
    /// A committed receipt: the answer every later send of `id` gets. The first one stays.
    pub(super) fn remember(&mut self, id: &str, answer: Value) {
        if self.answers.contains_key(id) {
            return;
        }
        self.answers.insert(id.to_owned(), answer);
        self.order.push_back(id.to_owned());
        while self.order.len() > SUBMISSION_MEMORY {
            if let Some(oldest) = self.order.pop_front() {
                self.answers.remove(&oldest);
            }
        }
    }

    /// A retry of a send still waiting for its answer joins it, or hears the answer it got. Gives the waiter back when no
    /// send of `id` is pending or the pending one failed (the retry is a new attempt).
    /// `joined` makes the waiter that takes part.
    pub(super) fn join(&mut self, id: &str, waiter: Waiter, joined: impl FnOnce(Waiter) -> Waiter) -> Option<Waiter> {
        let Some(pending) = self.pending.get(id) else { return Some(waiter) };
        let mut pending = pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *pending {
            PendingSubmission::Waiting(waiters) => {
                waiters.push(joined(waiter));
                None
            }
            PendingSubmission::Settled(Some(answer)) => {
                let _ = joined(waiter).send(Ok(Reply::Value(answer.clone())));
                None
            }
            PendingSubmission::Settled(None) => Some(waiter),
        }
    }

    /// Admits a send of `id`: the waiter its plan answers, which hands the answer to the original sender and every retry that
    /// joined meanwhile, then tells the actor (`JobDone::SubmissionSettled`), which keeps a success as the receipt.
    pub(super) fn admit(&mut self, id: &str, original: Waiter, jobs: mpsc::WeakUnboundedSender<JobDone>) -> Waiter {
        let shared = Arc::new(std::sync::Mutex::new(PendingSubmission::Waiting(Vec::new())));
        self.pending.insert(id.to_owned(), shared.clone());
        let (wrapped, answered) = oneshot::channel::<Result<Reply, CoreError>>();
        let id = id.to_owned();
        tokio::spawn(async move {
            let answer = answered.await.ok();
            let value = match &answer {
                Some(Ok(Reply::Value(value))) => Some(value.clone()),
                _ => None,
            };
            let joined =
                match std::mem::replace(&mut *shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner), PendingSubmission::Settled(value.clone())) {
                    PendingSubmission::Waiting(joined) => joined,
                    PendingSubmission::Settled(_) => Vec::new(),
                };
            for waiter in joined {
                let copy = match &answer {
                    Some(Ok(Reply::Value(value))) => Ok(Reply::Value(value.clone())),
                    Some(Err(error)) => Err(error.clone()),
                    // An answer of another kind, or none: the retry hears the drop, as the original does.
                    _ => continue,
                };
                let _ = waiter.send(copy);
            }
            if let Some(answer) = answer {
                let _ = original.send(answer);
            }
            if let Some(jobs) = jobs.upgrade() {
                let _ = jobs.send(JobDone::SubmissionSettled { id, answer: value });
            }
        });
        wrapped
    }

    /// The answer of a pending send is in: it is no longer pending, and a success is its receipt.
    pub(super) fn settled(&mut self, id: &str, answer: Option<Value>) {
        self.pending.remove(id);
        if let Some(answer) = answer {
            self.remember(id, answer);
        }
    }
}
