//! Slice 10: background jobs. A cloneable in-process queue handle with a
//! fixed pool of worker threads, FIFO dispatch, delayed jobs, bounded
//! retries, cooperative cancellation and panic isolation. Observable
//! behavior is identical in the TypeScript edition; no code is shared.
//! Payloads and results are the kernel [`Value`]; zero external crates.

use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use crate::error::{ErrorCode, KianError, Result};
use crate::schema::Value;

/// Handler invoked on a worker thread once per attempt. Returning `Err`
/// retries while attempts remain; panicking is caught and treated as a
/// `job.failed` failure, never as worker death.
pub type JobHandler = Arc<dyn Fn(Value, JobContext) -> Result<Value> + Send + Sync + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Succeeded => "succeeded",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobState::Succeeded | JobState::Failed | JobState::Cancelled
        )
    }
}

/// Point-in-time view of one job. `error` is present only when the
/// state is `failed`: the handler's own error code when it returned
/// `Err`, or `job.failed` for a panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStatus {
    pub id: String,
    pub name: String,
    pub state: JobState,
    pub attempts: u32,
    pub max_attempts: u32,
    pub error: Option<(ErrorCode, String)>,
}

/// Per-enqueue options. Defaults: auto id (`job-1`, `job-2`, ...),
/// one attempt, no retry delay, no initial delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOptions {
    pub id: Option<String>,
    pub max_attempts: u32,
    pub retry_delay: Duration,
    pub delay: Duration,
}

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            id: None,
            max_attempts: 1,
            retry_delay: Duration::ZERO,
            delay: Duration::ZERO,
        }
    }
}

impl JobOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = max_attempts;
        self
    }

    pub fn with_retry_delay(mut self, retry_delay: Duration) -> Self {
        self.retry_delay = retry_delay;
        self
    }

    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// What a handler sees about its own execution. Cancellation is
/// cooperative: a running job is only flagged, and its terminal state
/// becomes `cancelled` after the handler returns or errors, whatever
/// it returned. Poll [`JobContext::is_cancelled`] to stop early.
#[derive(Debug, Clone)]
pub struct JobContext {
    id: String,
    name: String,
    attempt: u32,
    cancel_flag: Arc<AtomicBool>,
}

impl JobContext {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// 1-based execution count of this attempt.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::SeqCst)
    }
}

struct JobRecord {
    id: String,
    name: String,
    payload: Value,
    state: JobState,
    attempts: u32,
    max_attempts: u32,
    retry_delay: Duration,
    ready_at: Instant,
    /// Tie-breaker for equal ready times (enqueue/retry order).
    order: u64,
    cancel_flag: Arc<AtomicBool>,
    error: Option<(ErrorCode, String)>,
}

impl JobRecord {
    fn status(&self) -> JobStatus {
        JobStatus {
            id: self.id.clone(),
            name: self.name.clone(),
            state: self.state,
            attempts: self.attempts,
            max_attempts: self.max_attempts,
            error: if self.state == JobState::Failed {
                self.error.clone()
            } else {
                None
            },
        }
    }

    fn mark_cancelled(&mut self) {
        self.state = JobState::Cancelled;
        self.error = None;
    }
}

struct State {
    handlers: HashMap<String, JobHandler>,
    jobs: HashMap<String, JobRecord>,
    /// Ids waiting to run (queued, delayed or retry-waiting), FIFO.
    queue: VecDeque<String>,
    next_auto_id: u64,
    next_order: u64,
    closed: bool,
    close_done: bool,
    workers: Vec<JoinHandle<()>>,
    worker_ids: Vec<ThreadId>,
}

struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    concurrency: usize,
    handles: AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Upper bound on worker threads. Beyond this the pool cannot be
/// started in practice, so `with_concurrency` reports `job.failed`
/// instead of attempting (or pre-allocating for) an absurd pool.
const MAX_WORKERS: usize = 1024;

/// Instant `delay` from now, saturating to a far future (one year)
/// when the delay overflows `Instant` — a huge delay must never wrap
/// around to "due now" (Kiwi review, slice 10).
fn ready_instant(delay: Duration) -> Instant {
    Instant::now()
        .checked_add(delay)
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(365 * 24 * 3600))
}

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::JobInvalid,
        format!("Invalid job: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn not_found(what: &str) -> KianError {
    KianError::new(
        ErrorCode::JobNotFound,
        format!("Job \"{what}\" was not found."),
    )
    .with_detail("job", what)
}

fn closed_error() -> KianError {
    KianError::new(ErrorCode::JobClosed, "Job queue is closed.")
        .with_remediation("Create a new JobQueue; a closed queue accepts no new work.")
}

impl Inner {
    /// Begin closing: reject new work, cancel everything still queued
    /// (delayed and retry-waiting included), let running jobs finish.
    /// Idempotent; does not join workers.
    fn initiate_close(&self) {
        let mut state = lock(&self.state);
        if state.closed {
            return;
        }
        state.closed = true;
        let queued: Vec<String> = state.queue.drain(..).collect();
        for id in queued {
            if let Some(record) = state.jobs.get_mut(&id) {
                if record.state == JobState::Queued {
                    record.mark_cancelled();
                }
            }
        }
        self.changed.notify_all();
    }

    fn is_worker_thread(&self, state: &State) -> bool {
        state.worker_ids.contains(&thread::current().id())
    }
}

/// Cloneable handle to a background job queue. All clones share one
/// queue and one worker pool (`concurrency` threads, FIFO dispatch).
///
/// Dropping the last handle closes the queue (queued jobs are
/// cancelled, running jobs finish, workers exit) without blocking.
/// [`JobQueue::close`] does the same and blocks until running jobs
/// are done and the workers have joined.
///
/// Caveat: a handler that captures a `JobQueue` clone (the natural
/// pattern for enqueueing follow-ups) keeps a handle alive inside
/// the queue itself, so dropping every external handle never
/// triggers drop-to-close and the workers idle until `close()` is
/// called from somewhere. Capture a [`WeakJobQueue`] instead
/// ([`JobQueue::downgrade`]) to avoid the cycle.
pub struct JobQueue {
    inner: Arc<Inner>,
}

impl Clone for JobQueue {
    fn clone(&self) -> Self {
        self.inner.handles.fetch_add(1, Ordering::SeqCst);
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl Drop for JobQueue {
    fn drop(&mut self) {
        if self.inner.handles.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.inner.initiate_close();
        }
    }
}

/// Weak handle to a [`JobQueue`]: does not keep the queue alive, so
/// a handler capturing one does not defeat drop-to-close. Upgrade
/// inside the handler to enqueue follow-ups; after the last strong
/// handle is dropped the queue is closed (or gone) and upgrade
/// returns `None` or a handle to the closed queue.
#[derive(Clone)]
pub struct WeakJobQueue {
    inner: Weak<Inner>,
}

impl WeakJobQueue {
    pub fn upgrade(&self) -> Option<JobQueue> {
        let inner = self.inner.upgrade()?;
        inner.handles.fetch_add(1, Ordering::SeqCst);
        Some(JobQueue { inner })
    }
}

impl std::fmt::Debug for WeakJobQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WeakJobQueue")
            .field("alive", &self.inner.strong_count().gt(&0))
            .finish()
    }
}

impl std::fmt::Debug for JobQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobQueue")
            .field("concurrency", &self.inner.concurrency)
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Default for JobQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl JobQueue {
    /// Queue with one worker thread.
    pub fn new() -> Self {
        Self::with_concurrency(1).expect("concurrency 1 is valid")
    }

    pub fn with_concurrency(concurrency: usize) -> Result<Self> {
        if concurrency == 0 {
            return Err(invalid("concurrency", "a positive integer"));
        }
        if concurrency > MAX_WORKERS {
            return Err(KianError::new(
                ErrorCode::JobFailed,
                format!(
                    "Could not start job worker thread: concurrency {concurrency} exceeds the maximum of {MAX_WORKERS} workers."
                ),
            )
            .with_detail("key", "concurrency"));
        }
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                handlers: HashMap::new(),
                jobs: HashMap::new(),
                queue: VecDeque::new(),
                next_auto_id: 1,
                next_order: 0,
                closed: false,
                close_done: false,
                workers: Vec::new(),
                worker_ids: Vec::new(),
            }),
            changed: Condvar::new(),
            concurrency,
            handles: AtomicUsize::new(1),
        });
        let mut workers = Vec::new();
        let mut worker_ids = Vec::new();
        for index in 0..concurrency {
            let worker_inner = Arc::clone(&inner);
            match thread::Builder::new()
                .name(format!("kian-jobs-{index}"))
                .spawn(move || worker_loop(&worker_inner))
            {
                Ok(handle) => {
                    worker_ids.push(handle.thread().id());
                    workers.push(handle);
                }
                Err(err) => {
                    // Shut the partial pool down before reporting.
                    {
                        let mut state = lock(&inner.state);
                        state.closed = true;
                        inner.changed.notify_all();
                    }
                    for handle in workers {
                        let _ = handle.join();
                    }
                    return Err(KianError::new(
                        ErrorCode::JobFailed,
                        format!("Could not start job worker thread: {err}"),
                    )
                    .with_detail("key", "concurrency"));
                }
            }
        }
        {
            let mut state = lock(&inner.state);
            state.workers = workers;
            state.worker_ids = worker_ids;
        }
        Ok(Self { inner })
    }

    pub fn concurrency(&self) -> usize {
        self.inner.concurrency
    }

    /// Weak handle that does not keep the queue alive; capture this
    /// in handlers instead of a `JobQueue` clone so drop-to-close
    /// still works.
    pub fn downgrade(&self) -> WeakJobQueue {
        WeakJobQueue {
            inner: Arc::downgrade(&self.inner),
        }
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.inner.state).closed
    }

    /// Register a handler under `name`. Empty names are `job.invalid`,
    /// re-registering is `job.duplicate`, after close `job.closed`.
    pub fn register<F>(&self, name: &str, handler: F) -> Result<()>
    where
        F: Fn(Value, JobContext) -> Result<Value> + Send + Sync + 'static,
    {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(closed_error());
        }
        if name.is_empty() {
            return Err(invalid("name", "a non-empty string"));
        }
        if state.handlers.contains_key(name) {
            return Err(KianError::new(
                ErrorCode::JobDuplicate,
                format!("Job \"{name}\" is already registered."),
            )
            .with_remediation(format!("Register \"{name}\" only once."))
            .with_detail("job", name));
        }
        state.handlers.insert(name.to_string(), Arc::new(handler));
        Ok(())
    }

    /// Enqueue one execution of a registered handler; returns the job
    /// id (explicit, or auto `job-1`, `job-2`, ... skipping ids already
    /// taken). Ids stay taken for the queue's lifetime, including after
    /// the job reaches a terminal state.
    pub fn enqueue(&self, name: &str, payload: Value, options: JobOptions) -> Result<String> {
        let mut state = lock(&self.inner.state);
        if state.closed {
            return Err(closed_error());
        }
        if !state.handlers.contains_key(name) {
            return Err(KianError::new(
                ErrorCode::JobNotFound,
                format!("Job \"{name}\" is not registered."),
            )
            .with_remediation(format!("Register \"{name}\" before enqueueing it."))
            .with_detail("job", name));
        }
        if let Some(id) = &options.id {
            if id.is_empty() {
                return Err(invalid("id", "a non-empty string"));
            }
            if state.jobs.contains_key(id) {
                return Err(KianError::new(
                    ErrorCode::JobDuplicate,
                    format!("Job id \"{id}\" is already in use."),
                )
                .with_remediation("Use a job id that has not been used before.")
                .with_detail("job", id.as_str()));
            }
        }
        if options.max_attempts == 0 {
            return Err(invalid("maxAttempts", "a positive integer"));
        }
        let id = match options.id {
            Some(id) => id,
            None => loop {
                let candidate = format!("job-{}", state.next_auto_id);
                state.next_auto_id += 1;
                if !state.jobs.contains_key(&candidate) {
                    break candidate;
                }
            },
        };
        let ready_at = ready_instant(options.delay);
        let order = state.next_order;
        state.next_order += 1;
        state.jobs.insert(
            id.clone(),
            JobRecord {
                id: id.clone(),
                name: name.to_string(),
                payload,
                state: JobState::Queued,
                attempts: 0,
                max_attempts: options.max_attempts,
                retry_delay: options.retry_delay,
                ready_at,
                order,
                cancel_flag: Arc::new(AtomicBool::new(false)),
                error: None,
            },
        );
        state.queue.push_back(id.clone());
        self.inner.changed.notify_all();
        Ok(id)
    }

    pub fn status(&self, id: &str) -> Result<JobStatus> {
        let state = lock(&self.inner.state);
        state
            .jobs
            .get(id)
            .map(JobRecord::status)
            .ok_or_else(|| not_found(id))
    }

    /// Cancel one job. Queued/delayed/retry-waiting jobs become
    /// `cancelled` at once and never run. A running job is flagged
    /// (see [`JobContext::is_cancelled`]) and becomes `cancelled`
    /// after its handler returns or errors. Returns `false` when the
    /// job was already terminal.
    pub fn cancel(&self, id: &str) -> Result<bool> {
        let mut state = lock(&self.inner.state);
        let Some(record) = state.jobs.get_mut(id) else {
            return Err(not_found(id));
        };
        match record.state {
            JobState::Queued => {
                record.cancel_flag.store(true, Ordering::SeqCst);
                record.mark_cancelled();
                state.queue.retain(|queued| queued != id);
                self.inner.changed.notify_all();
                Ok(true)
            }
            JobState::Running => {
                record.cancel_flag.store(true, Ordering::SeqCst);
                Ok(true)
            }
            JobState::Succeeded | JobState::Failed | JobState::Cancelled => Ok(false),
        }
    }

    /// Block until the job reaches a terminal state, then return its
    /// status (a failed/cancelled job is a status, not an `Err`).
    /// Calling this for a job from inside its own handler deadlocks.
    pub fn wait(&self, id: &str) -> Result<JobStatus> {
        let mut state = lock(&self.inner.state);
        loop {
            let Some(record) = state.jobs.get(id) else {
                return Err(not_found(id));
            };
            if record.state.is_terminal() {
                return Ok(record.status());
            }
            state = self
                .inner
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Block until no job is queued or running. Jobs enqueued by other
    /// threads while draining are waited for too.
    pub fn drain(&self) {
        let mut state = lock(&self.inner.state);
        while state.jobs.values().any(|r| !r.state.is_terminal()) {
            state = self
                .inner
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Close the queue: reject further `register`/`enqueue` with
    /// `job.closed`, cancel queued/delayed/retry-waiting jobs, let
    /// running jobs finish (a failure after close starts no new
    /// attempt and ends `cancelled` while attempts remain), and
    /// block until the workers have joined. Idempotent,
    /// including from several threads at once. Called from inside a
    /// handler it only initiates closing and returns without blocking
    /// (a worker cannot join itself); a later `close` from another
    /// thread performs the join.
    pub fn close(&self) {
        self.inner.initiate_close();
        let workers = {
            let mut state = lock(&self.inner.state);
            if self.inner.is_worker_thread(&state) {
                return;
            }
            if state.workers.is_empty() {
                // Another thread is joining, or joining already finished.
                while !state.close_done {
                    state = self
                        .inner
                        .changed
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                return;
            }
            std::mem::take(&mut state.workers)
        };
        for handle in workers {
            let _ = handle.join();
        }
        let mut state = lock(&self.inner.state);
        state.close_done = true;
        self.inner.changed.notify_all();
    }
}

fn worker_loop(inner: &Arc<Inner>) {
    loop {
        // Pick the earliest-ready due job; delayed jobs do not block
        // later due jobs.
        let (handler, context, payload) = {
            let mut state = lock(&inner.state);
            loop {
                let now = Instant::now();
                // Ready-time FIFO: among due jobs the earliest ready
                // time wins (a delayed job joins behind jobs that
                // were ready before it), enqueue order breaks ties.
                let due = state
                    .queue
                    .iter()
                    .enumerate()
                    .filter_map(|(position, id)| {
                        state
                            .jobs
                            .get(id)
                            .filter(|r| r.state == JobState::Queued && r.ready_at <= now)
                            .map(|r| (position, r.ready_at, r.order))
                    })
                    .min_by_key(|&(_, ready_at, order)| (ready_at, order))
                    .map(|(position, _, _)| position);
                if let Some(position) = due {
                    let id = state.queue.remove(position).expect("position from queue");
                    let handler = {
                        let name = &state.jobs.get(&id).expect("queued job exists").name;
                        Arc::clone(
                            state
                                .handlers
                                .get(name)
                                .expect("handler registered before enqueue"),
                        )
                    };
                    let record = state.jobs.get_mut(&id).expect("queued job exists");
                    record.state = JobState::Running;
                    record.attempts += 1;
                    let context = JobContext {
                        id: record.id.clone(),
                        name: record.name.clone(),
                        attempt: record.attempts,
                        cancel_flag: Arc::clone(&record.cancel_flag),
                    };
                    let payload = record.payload.clone();
                    break (handler, context, payload);
                }
                if state.closed && state.queue.is_empty() {
                    return;
                }
                // Wake when the next delayed job comes due, or on any
                // state change (enqueue/cancel/close notify).
                let next_due = state
                    .queue
                    .iter()
                    .filter_map(|id| state.jobs.get(id))
                    .map(|r| r.ready_at)
                    .min();
                state = match next_due {
                    Some(ready_at) => {
                        let wait = ready_at.saturating_duration_since(Instant::now());
                        inner
                            .changed
                            .wait_timeout(state, wait)
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .0
                    }
                    None => inner
                        .changed
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                };
            }
        };

        let job_id = context.id.clone();
        let outcome = catch_unwind(AssertUnwindSafe(|| handler(payload, context)));
        let result: Result<Value> = match outcome {
            Ok(result) => result,
            Err(panic) => {
                let message = if let Some(text) = panic.downcast_ref::<&str>() {
                    format!("Job handler panicked: {text}")
                } else if let Some(text) = panic.downcast_ref::<String>() {
                    format!("Job handler panicked: {text}")
                } else {
                    "Job handler panicked.".to_string()
                };
                Err(KianError::new(ErrorCode::JobFailed, message))
            }
        };

        let mut state = lock(&inner.state);
        let closed = state.closed;
        let mut requeue = false;
        if let Some(record) = state.jobs.get_mut(&job_id) {
            if record.cancel_flag.load(Ordering::SeqCst) {
                // Cancellation wins over success, failure and retry.
                record.mark_cancelled();
            } else {
                match result {
                    Ok(_) => {
                        record.state = JobState::Succeeded;
                        record.error = None;
                    }
                    Err(err) => {
                        record.error = Some((err.code, err.message));
                        if record.attempts < record.max_attempts && !closed {
                            record.state = JobState::Queued;
                            record.ready_at = ready_instant(record.retry_delay);
                            requeue = true;
                        } else if record.attempts < record.max_attempts {
                            // Closed while running: no new attempt
                            // starts after close.
                            record.mark_cancelled();
                        } else {
                            record.state = JobState::Failed;
                        }
                    }
                }
            }
        }
        if requeue {
            let order = state.next_order;
            state.next_order += 1;
            if let Some(record) = state.jobs.get_mut(&job_id) {
                record.order = order;
            }
            state.queue.push_back(job_id);
        }
        inner.changed.notify_all();
    }
}
