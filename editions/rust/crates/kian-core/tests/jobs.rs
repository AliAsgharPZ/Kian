//! Slice 10 vectors: background jobs. Deterministic channels/barriers
//! and small delays; every queue is closed or drained before asserting.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use kian_core::{
    builtin_registry, error_status, App, AppConfig, ErrorCode, JobOptions, JobQueue, JobState,
    KianError, Value, BUILTIN_CAPABILITIES,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn recv<T>(rx: &mpsc::Receiver<T>) -> T {
    rx.recv_timeout(TIMEOUT).expect("signal within timeout")
}

/// A handler gate: signals `started`, then blocks until released.
struct Gate {
    started: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

fn gate() -> (Gate, Arc<Mutex<mpsc::Receiver<()>>>, mpsc::Sender<()>) {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    (
        Gate {
            started: started_rx,
            release: release_tx,
        },
        Arc::new(Mutex::new(release_rx)),
        started_tx,
    )
}

fn wait_for(queue: &JobQueue, id: &str, pred: impl Fn(&kian_core::JobStatus) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = queue.status(id).expect("status");
        if pred(&status) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting: {status:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn success_and_state_transitions() {
    let queue = JobQueue::new();
    assert_eq!(queue.concurrency(), 1);
    let (gate, release_rx, started_tx) = gate();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_handler = Arc::clone(&seen);
    queue
        .register("block", move |payload, ctx| {
            seen_in_handler
                .lock()
                .unwrap()
                .push((payload, ctx.id().to_string(), ctx.attempt()));
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Ok(Value::Null)
        })
        .unwrap();
    queue
        .register("noop", |_, _| Ok(Value::Bool(true)))
        .unwrap();

    let first = queue
        .enqueue("block", Value::from("payload"), JobOptions::default())
        .unwrap();
    assert_eq!(first, "job-1");
    recv(&gate.started);
    let running = queue.status(&first).unwrap();
    assert_eq!(running.state, JobState::Running);
    assert_eq!(running.state.as_str(), "running");
    assert_eq!(running.attempts, 1);
    assert_eq!(running.max_attempts, 1);
    assert_eq!(running.error, None);

    let second = queue
        .enqueue("noop", Value::Null, JobOptions::default())
        .unwrap();
    assert_eq!(second, "job-2");
    assert_eq!(queue.status(&second).unwrap().state, JobState::Queued);

    gate.release.send(()).unwrap();
    let done = queue.wait(&first).unwrap();
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(done.name, "block");
    assert_eq!(queue.wait(&second).unwrap().state, JobState::Succeeded);
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [(Value::from("payload"), "job-1".to_string(), 1)]
    );
    queue.close();
}

#[test]
fn fifo_order_with_concurrency_one() {
    let queue = JobQueue::new();
    let order = Arc::new(Mutex::new(Vec::new()));
    let order_in_handler = Arc::clone(&order);
    queue
        .register("record", move |payload, _| {
            if let Value::Number(n) = payload {
                order_in_handler.lock().unwrap().push(n as i64);
            }
            Ok(Value::Null)
        })
        .unwrap();
    for n in 0..5 {
        queue
            .enqueue("record", Value::Number(f64::from(n)), JobOptions::default())
            .unwrap();
    }
    queue.drain();
    assert_eq!(order.lock().unwrap().as_slice(), [0, 1, 2, 3, 4]);
    queue.close();
}

#[test]
fn concurrency_two_runs_in_parallel() {
    let queue = JobQueue::with_concurrency(2).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    queue
        .register("block", move |_, _| {
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Ok(Value::Null)
        })
        .unwrap();
    let a = queue
        .enqueue("block", Value::Null, JobOptions::default())
        .unwrap();
    let b = queue
        .enqueue("block", Value::Null, JobOptions::default())
        .unwrap();
    // Both must start before either is released: real parallelism.
    recv(&started_rx);
    recv(&started_rx);
    assert_eq!(queue.status(&a).unwrap().state, JobState::Running);
    assert_eq!(queue.status(&b).unwrap().state, JobState::Running);
    release_tx.send(()).unwrap();
    release_tx.send(()).unwrap();
    queue.drain();
    assert_eq!(queue.status(&a).unwrap().state, JobState::Succeeded);
    assert_eq!(queue.status(&b).unwrap().state, JobState::Succeeded);
    queue.close();
}

#[test]
fn retry_succeeds_on_third_attempt() {
    let queue = JobQueue::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in_handler = Arc::clone(&calls);
    queue
        .register("flaky", move |_, ctx| {
            calls_in_handler.fetch_add(1, Ordering::SeqCst);
            if ctx.attempt() < 3 {
                Err(KianError::new(ErrorCode::HandlerError, "not yet"))
            } else {
                Ok(Value::Null)
            }
        })
        .unwrap();
    let id = queue
        .enqueue(
            "flaky",
            Value::Null,
            JobOptions::default()
                .with_max_attempts(3)
                .with_retry_delay(Duration::from_millis(5)),
        )
        .unwrap();
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Succeeded);
    assert_eq!(done.attempts, 3);
    assert_eq!(done.error, None);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    queue.close();
}

#[test]
fn exhausted_retries_fail_with_handler_error() {
    let queue = JobQueue::new();
    queue
        .register("always-fails", |_, _| {
            Err(KianError::new(ErrorCode::HandlerError, "boom"))
        })
        .unwrap();
    let id = queue
        .enqueue(
            "always-fails",
            Value::Null,
            JobOptions::default()
                .with_max_attempts(2)
                .with_retry_delay(Duration::from_millis(5)),
        )
        .unwrap();
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Failed);
    assert_eq!(done.state.as_str(), "failed");
    assert_eq!(done.attempts, 2);
    assert_eq!(
        done.error,
        Some((ErrorCode::HandlerError, "boom".to_string()))
    );
    queue.close();
}

#[test]
fn cancel_queued_job_never_runs() {
    let queue = JobQueue::new();
    let (gate, release_rx, started_tx) = gate();
    queue
        .register("block", move |_, _| {
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Ok(Value::Null)
        })
        .unwrap();
    let victim_runs = Arc::new(AtomicUsize::new(0));
    let victim_runs_in_handler = Arc::clone(&victim_runs);
    queue
        .register("victim", move |_, _| {
            victim_runs_in_handler.fetch_add(1, Ordering::SeqCst);
            Ok(Value::Null)
        })
        .unwrap();

    let blocker = queue
        .enqueue("block", Value::Null, JobOptions::default())
        .unwrap();
    recv(&gate.started);
    let victim = queue
        .enqueue("victim", Value::Null, JobOptions::default())
        .unwrap();
    assert!(queue.cancel(&victim).unwrap());
    let cancelled = queue.wait(&victim).unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert_eq!(cancelled.state.as_str(), "cancelled");
    assert_eq!(cancelled.attempts, 0);
    assert_eq!(cancelled.error, None);
    assert!(!queue.cancel(&victim).unwrap(), "terminal cancel is false");

    gate.release.send(()).unwrap();
    queue.drain();
    assert_eq!(queue.status(&blocker).unwrap().state, JobState::Succeeded);
    assert_eq!(victim_runs.load(Ordering::SeqCst), 0);
    queue.close();
}

#[test]
fn cancel_running_job_is_cooperative() {
    let queue = JobQueue::new();
    let (started_tx, started_rx) = mpsc::channel();
    queue
        .register("loop", move |_, ctx| {
            started_tx.send(()).unwrap();
            while !ctx.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Value::Null)
        })
        .unwrap();
    let id = queue
        .enqueue("loop", Value::Null, JobOptions::default())
        .unwrap();
    recv(&started_rx);
    assert!(queue.cancel(&id).unwrap());
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert_eq!(done.attempts, 1);
    assert_eq!(done.error, None);

    // Cancellation also wins when the handler then returns Err, and no
    // retry happens even with attempts left.
    let (started_tx, started_rx) = mpsc::channel();
    queue
        .register("loop-err", move |_, ctx| {
            started_tx.send(()).unwrap();
            while !ctx.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(KianError::new(ErrorCode::HandlerError, "stopped"))
        })
        .unwrap();
    let id = queue
        .enqueue(
            "loop-err",
            Value::Null,
            JobOptions::default().with_max_attempts(3),
        )
        .unwrap();
    recv(&started_rx);
    assert!(queue.cancel(&id).unwrap());
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert_eq!(done.attempts, 1);
    queue.close();
}

#[test]
fn cancel_retry_waiting_job() {
    let queue = JobQueue::new();
    queue
        .register("fails", |_, _| {
            Err(KianError::new(ErrorCode::HandlerError, "boom"))
        })
        .unwrap();
    let id = queue
        .enqueue(
            "fails",
            Value::Null,
            JobOptions::default()
                .with_max_attempts(5)
                .with_retry_delay(Duration::from_secs(30)),
        )
        .unwrap();
    wait_for(&queue, &id, |s| {
        s.state == JobState::Queued && s.attempts == 1
    });
    assert!(queue.cancel(&id).unwrap());
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert_eq!(done.attempts, 1);
    queue.close();
}

#[test]
fn delayed_job_respects_delay() {
    let queue = JobQueue::new();
    let ran = Arc::new(AtomicBool::new(false));
    let ran_in_handler = Arc::clone(&ran);
    queue
        .register("later", move |_, _| {
            ran_in_handler.store(true, Ordering::SeqCst);
            Ok(Value::Null)
        })
        .unwrap();
    let started = Instant::now();
    let id = queue
        .enqueue(
            "later",
            Value::Null,
            JobOptions::default().with_delay(Duration::from_millis(150)),
        )
        .unwrap();
    assert_eq!(queue.status(&id).unwrap().state, JobState::Queued);
    std::thread::sleep(Duration::from_millis(40));
    assert!(!ran.load(Ordering::SeqCst), "ran before its delay");
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Succeeded);
    assert!(started.elapsed() >= Duration::from_millis(140));
    queue.close();
}

#[test]
fn duplicate_register_and_id() {
    let queue = JobQueue::new();
    queue.register("work", |_, _| Ok(Value::Null)).unwrap();
    let err = queue.register("work", |_, _| Ok(Value::Null)).unwrap_err();
    assert_eq!(err.code, ErrorCode::JobDuplicate);
    assert_eq!(err.code.as_str(), "job.duplicate");
    assert_eq!(err.detail("job"), Some("work"));

    let explicit = queue
        .enqueue("work", Value::Null, JobOptions::default().with_id("job-1"))
        .unwrap();
    assert_eq!(explicit, "job-1");
    // Auto ids skip ids already taken explicitly.
    let auto = queue
        .enqueue("work", Value::Null, JobOptions::default())
        .unwrap();
    assert_eq!(auto, "job-2");
    let err = queue
        .enqueue("work", Value::Null, JobOptions::default().with_id("job-1"))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobDuplicate);
    assert_eq!(err.detail("job"), Some("job-1"));

    queue.drain();
    // Ids stay taken after the job is terminal.
    let err = queue
        .enqueue("work", Value::Null, JobOptions::default().with_id("job-1"))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobDuplicate);
    queue.close();
}

#[test]
fn unknown_job_errors() {
    let queue = JobQueue::new();
    let err = queue
        .enqueue("missing", Value::Null, JobOptions::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobNotFound);
    assert_eq!(err.code.as_str(), "job.not_found");
    assert_eq!(err.detail("job"), Some("missing"));

    for err in [
        queue.status("nope").unwrap_err(),
        queue.wait("nope").unwrap_err(),
    ] {
        assert_eq!(err.code, ErrorCode::JobNotFound);
        assert_eq!(err.detail("job"), Some("nope"));
    }
    let err = queue.cancel("nope").unwrap_err();
    assert_eq!(err.code, ErrorCode::JobNotFound);
    assert_eq!(err.detail("job"), Some("nope"));
    queue.close();
}

#[test]
fn invalid_options_and_error_mapping() {
    let err = JobQueue::with_concurrency(0).unwrap_err();
    assert_eq!(err.code, ErrorCode::JobInvalid);
    assert_eq!(err.code.as_str(), "job.invalid");
    assert_eq!(err.detail("key"), Some("concurrency"));

    let queue = JobQueue::new();
    let err = queue.register("", |_, _| Ok(Value::Null)).unwrap_err();
    assert_eq!(err.code, ErrorCode::JobInvalid);
    assert_eq!(err.detail("key"), Some("name"));

    queue.register("work", |_, _| Ok(Value::Null)).unwrap();
    let err = queue
        .enqueue("work", Value::Null, JobOptions::default().with_id(""))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobInvalid);
    assert_eq!(err.detail("key"), Some("id"));

    let err = queue
        .enqueue(
            "work",
            Value::Null,
            JobOptions::default().with_max_attempts(0),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobInvalid);
    assert_eq!(err.detail("key"), Some("maxAttempts"));
    queue.close();

    for (code, text, status) in [
        (ErrorCode::JobInvalid, "job.invalid", 400),
        (ErrorCode::JobNotFound, "job.not_found", 404),
        (ErrorCode::JobDuplicate, "job.duplicate", 409),
        (ErrorCode::JobCancelled, "job.cancelled", 409),
        (ErrorCode::JobFailed, "job.failed", 500),
        (ErrorCode::JobClosed, "job.closed", 503),
    ] {
        assert_eq!(code.as_str(), text);
        assert_eq!(error_status(code), status);
    }
}

#[test]
fn close_rejects_new_work_and_cancels_queued() {
    let queue = JobQueue::new();
    let (gate, release_rx, started_tx) = gate();
    queue
        .register("block", move |_, _| {
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Ok(Value::Null)
        })
        .unwrap();
    queue.register("victim", |_, _| Ok(Value::Null)).unwrap();
    let blocker = queue
        .enqueue("block", Value::Null, JobOptions::default())
        .unwrap();
    recv(&gate.started);
    let victim = queue
        .enqueue("victim", Value::Null, JobOptions::default())
        .unwrap();

    let closer_queue = queue.clone();
    let closer = std::thread::spawn(move || closer_queue.close());
    wait_for(&queue, &victim, |s| s.state == JobState::Cancelled);
    assert!(queue.is_closed());
    let err = queue
        .enqueue("victim", Value::Null, JobOptions::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobClosed);
    assert_eq!(err.code.as_str(), "job.closed");
    let err = queue.register("late", |_, _| Ok(Value::Null)).unwrap_err();
    assert_eq!(err.code, ErrorCode::JobClosed);
    // The running job is untouched by close.
    assert_eq!(queue.status(&blocker).unwrap().state, JobState::Running);

    gate.release.send(()).unwrap();
    closer.join().unwrap();
    assert_eq!(queue.status(&blocker).unwrap().state, JobState::Succeeded);
    queue.close();
    queue.close();
}

#[test]
fn close_lets_running_finish_without_retry() {
    let queue = JobQueue::new();
    let (gate, release_rx, started_tx) = gate();
    queue
        .register("block-fail", move |_, _| {
            started_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Err(KianError::new(ErrorCode::HandlerError, "boom"))
        })
        .unwrap();
    let id = queue
        .enqueue(
            "block-fail",
            Value::Null,
            JobOptions::default().with_max_attempts(3),
        )
        .unwrap();
    recv(&gate.started);
    let closer_queue = queue.clone();
    let closer = std::thread::spawn(move || closer_queue.close());
    // Give close a chance to initiate before the handler fails.
    let deadline = Instant::now() + TIMEOUT;
    while !queue.is_closed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    gate.release.send(()).unwrap();
    closer.join().unwrap();
    let done = queue.status(&id).unwrap();
    assert_eq!(done.state, JobState::Cancelled);
    assert_eq!(done.attempts, 1);
}

#[test]
fn jobs_queue_capability_is_builtin() {
    assert_eq!(BUILTIN_CAPABILITIES.last(), Some(&"jobs.queue"));
    assert!(builtin_registry().has("jobs.queue"));
    let app = App::new(AppConfig::new("x")).unwrap();
    app.require_capability("jobs.queue").unwrap();
}

#[test]
fn panicking_handler_fails_job_not_worker() {
    let queue = JobQueue::new();
    queue
        .register("panic", |_, _| panic!("handler exploded"))
        .unwrap();
    queue.register("fine", |_, _| Ok(Value::Null)).unwrap();
    let id = queue
        .enqueue("panic", Value::Null, JobOptions::default())
        .unwrap();
    let done = queue.wait(&id).unwrap();
    assert_eq!(done.state, JobState::Failed);
    assert_eq!(done.attempts, 1);
    let (code, message) = done.error.expect("panic error recorded");
    assert_eq!(code, ErrorCode::JobFailed);
    assert!(message.contains("handler exploded"), "{message}");

    // The same single worker still runs the next job.
    let next = queue
        .enqueue("fine", Value::Null, JobOptions::default())
        .unwrap();
    assert_eq!(queue.wait(&next).unwrap().state, JobState::Succeeded);
    queue.close();
}

#[test]
fn huge_retry_delay_saturates_instead_of_retrying_immediately() {
    // Kiwi review: Duration::MAX retry_delay must not wrap to due-now.
    let queue = JobQueue::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in_handler = Arc::clone(&calls);
    queue
        .register("flaky", move |_, _| {
            calls_in_handler.fetch_add(1, Ordering::SeqCst);
            Err(KianError::new(ErrorCode::HandlerError, "boom"))
        })
        .unwrap();
    let id = queue
        .enqueue(
            "flaky",
            Value::Null,
            JobOptions::default()
                .with_max_attempts(3)
                .with_retry_delay(Duration::MAX),
        )
        .unwrap();
    wait_for(&queue, &id, |s| {
        s.attempts == 1 && s.state == JobState::Queued
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "no hot retry loop");
    let status = queue.status(&id).unwrap();
    assert_eq!(status.state, JobState::Queued);
    assert_eq!(status.attempts, 1);
    assert!(queue.cancel(&id).unwrap());
    assert_eq!(queue.wait(&id).unwrap().state, JobState::Cancelled);
    queue.close();
}

#[test]
fn huge_concurrency_errors_instead_of_panicking() {
    // Kiwi review: Vec::with_capacity(usize::MAX) panicked; the API
    // must return job.failed naming the concurrency key.
    let err = JobQueue::with_concurrency(usize::MAX).unwrap_err();
    assert_eq!(err.code, ErrorCode::JobFailed);
    assert_eq!(err.detail("key"), Some("concurrency"));
}

#[test]
fn weak_handle_in_handler_does_not_defeat_drop_to_close() {
    // Kiwi review: a handler capturing a strong clone keeps the queue
    // alive forever; capturing WeakJobQueue must let drop-to-close
    // shut the workers down and release the queue.
    let queue = JobQueue::new();
    let weak = queue.downgrade();
    let weak_in_handler = weak.clone();
    queue
        .register("followup", move |_, _| {
            // The follow-up pattern: upgrade only while alive.
            let _alive = weak_in_handler.upgrade();
            Ok(Value::Null)
        })
        .unwrap();
    let id = queue
        .enqueue("followup", Value::Null, JobOptions::default())
        .unwrap();
    assert_eq!(queue.wait(&id).unwrap().state, JobState::Succeeded);
    drop(queue);
    let deadline = Instant::now() + TIMEOUT;
    while weak.upgrade().is_some() {
        assert!(
            Instant::now() < deadline,
            "queue never released after dropping the last strong handle"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
