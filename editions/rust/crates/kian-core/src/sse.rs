//! Slice 17: Server-Sent Events encoding, parsing and an in-memory
//! hub with replay. Observable behavior matches the TypeScript
//! edition; zero external dependencies. Subscribers receive encoded
//! event strings over a `std::sync::mpsc` channel.

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};

use crate::error::{ErrorCode, KianError, Result};

fn invalid(message: &str) -> KianError {
    KianError::new(ErrorCode::SseInvalid, message)
}

/// Split like the TypeScript edition's `/\r\n|\r|\n/` split: a
/// trailing line break yields a trailing empty line, and empty input
/// yields one empty line.
fn split_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

/// Input for [`encode_sse_event`] and [`SseHub::publish`]. Numeric
/// fields are `i64` so out-of-range input is a structured error, not
/// unrepresentable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseEventInput {
    pub data: String,
    pub event: Option<String>,
    pub id: Option<String>,
    pub retry_ms: Option<i64>,
}

impl SseEventInput {
    pub fn new(data: impl Into<String>) -> Self {
        Self {
            data: data.into(),
            ..Self::default()
        }
    }
}

/// One parsed event. `id` is the stream's last-event-id at dispatch
/// time (it persists across events); `retry_ms` never persists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub data: String,
    pub event: String,
    pub id: Option<String>,
    pub retry_ms: Option<u64>,
}

/// Encode one event: `event:`, `id:`, `retry:` fields in that order,
/// then one `data:` line per data line, then a blank line. Every
/// field line is `name: value` with exactly one space.
pub fn encode_sse_event(input: &SseEventInput) -> Result<String> {
    if let Some(event) = &input.event {
        if event.is_empty() || event.contains(['\r', '\n', '\0']) {
            return Err(invalid(
                "SSE event name must not be empty or contain line breaks or NUL.",
            ));
        }
    }
    if let Some(id) = &input.id {
        if id.contains(['\r', '\n', '\0']) {
            return Err(invalid("SSE id must not contain line breaks or NUL."));
        }
    }
    if let Some(retry_ms) = input.retry_ms {
        if !(0..=2_147_483_647).contains(&retry_ms) {
            return Err(invalid(
                "SSE retry must be an integer between 0 and 2147483647.",
            ));
        }
    }
    let mut out = String::new();
    if let Some(event) = &input.event {
        out.push_str("event: ");
        out.push_str(event);
        out.push('\n');
    }
    if let Some(id) = &input.id {
        out.push_str("id: ");
        out.push_str(id);
        out.push('\n');
    }
    if let Some(retry_ms) = input.retry_ms {
        out.push_str(&format!("retry: {retry_ms}\n"));
    }
    for line in split_lines(&input.data) {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    Ok(out)
}

/// Encode a comment block: one `: <line>` per line of `text`, then a
/// blank line. Empty text encodes as `": \n\n"`.
pub fn encode_sse_comment(text: &str) -> String {
    let mut out = String::new();
    for line in split_lines(text) {
        out.push_str(": ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Lines that end with a line break. A trailing unterminated line is
/// an incomplete block and is discarded, so it never appears here.
fn terminated_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines
}

/// Parse an SSE stream. A leading U+FEFF is stripped, comment lines
/// and unknown fields are ignored, a blank line dispatches (only when
/// at least one data line was seen), and a trailing incomplete block
/// is discarded. The `id` persists as the last-event-id across
/// events; `retry` applies to the event it appears in only.
pub fn parse_sse(input: &str) -> Vec<SseEvent> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut events = Vec::new();
    let mut data_lines: Vec<&str> = Vec::new();
    let mut event_name: Option<&str> = None;
    let mut retry_ms: Option<u64> = None;
    let mut last_id: Option<String> = None;
    for line in terminated_lines(input) {
        if line.is_empty() {
            if !data_lines.is_empty() {
                events.push(SseEvent {
                    data: data_lines.join("\n"),
                    event: event_name
                        .filter(|name| !name.is_empty())
                        .unwrap_or("message")
                        .to_string(),
                    id: last_id.clone(),
                    retry_ms,
                });
            }
            data_lines.clear();
            event_name = None;
            retry_ms = None;
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => data_lines.push(value),
            "event" => event_name = Some(value),
            "id" => {
                if !value.contains('\0') {
                    last_id = Some(value.to_string());
                }
            }
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                // Saturating: an absurd digit count caps instead
                // of overflowing.
                let mut parsed: u64 = 0;
                for digit in value.bytes() {
                    parsed = parsed
                        .saturating_mul(10)
                        .saturating_add(u64::from(digit - b'0'));
                }
                retry_ms = Some(parsed);
            }
            _ => {}
        }
    }
    events
}

/// Hub options. `replay_limit` is `i64` so out-of-range input is a
/// structured error; 0 disables buffering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseHubOptions {
    pub replay_limit: i64,
}

impl Default for SseHubOptions {
    fn default() -> Self {
        Self { replay_limit: 100 }
    }
}

impl SseHubOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

struct HubState {
    seq: u64,
    buffer: VecDeque<(u64, String)>,
    subscribers: Vec<(u64, Sender<String>)>,
    next_subscriber_id: u64,
    closed: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// In-memory SSE hub: publishes get sequence ids starting at 1, the
/// encoded events are buffered for replay (oldest evicted beyond the
/// replay limit) and delivered to every subscriber's channel.
/// Interior mutability: an `Arc<SseHub>` can be shared across
/// threads.
pub struct SseHub {
    replay_limit: usize,
    state: Mutex<HubState>,
}

impl std::fmt::Debug for SseHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SseHub")
            .field("replay_limit", &self.replay_limit)
            .finish_non_exhaustive()
    }
}

impl SseHub {
    pub fn new(options: SseHubOptions) -> Result<Self> {
        if !(0..=100_000).contains(&options.replay_limit) {
            return Err(invalid(
                "SSE replayLimit must be an integer between 0 and 100000.",
            ));
        }
        Ok(Self {
            replay_limit: options.replay_limit as usize,
            state: Mutex::new(HubState {
                seq: 0,
                buffer: VecDeque::new(),
                subscribers: Vec::new(),
                next_subscriber_id: 1,
                closed: false,
            }),
        })
    }

    /// Publish one event and return its sequence number. The hub id
    /// (`seq` as a string) wins over any id in `input`. Validation
    /// happens before the sequence is assigned, so a failed publish
    /// consumes no sequence number. Subscribers whose receiver was
    /// dropped are pruned.
    pub fn publish(&self, input: &SseEventInput) -> Result<u64> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(invalid("SSE hub is closed."));
        }
        // Validate (and discard) before assigning a sequence number;
        // the real encode below only swaps in the hub id, which is
        // always valid.
        encode_sse_event(input)?;
        let seq = state.seq + 1;
        let encoded = encode_sse_event(&SseEventInput {
            id: Some(seq.to_string()),
            ..input.clone()
        })?;
        state.seq = seq;
        if self.replay_limit > 0 {
            state.buffer.push_back((seq, encoded.clone()));
            while state.buffer.len() > self.replay_limit {
                state.buffer.pop_front();
            }
        }
        state
            .subscribers
            .retain(|(_, sender)| sender.send(encoded.clone()).is_ok());
        Ok(seq)
    }

    /// Subscribe for live events. When `last_event_id` is given,
    /// buffered events with a greater sequence are enqueued on the
    /// returned receiver before this returns, in order; `None` means
    /// live events only (pass `Some(0)` to replay the whole buffer).
    /// Returns the subscription id for [`SseHub::unsubscribe`].
    pub fn subscribe(&self, last_event_id: Option<u64>) -> Result<(u64, Receiver<String>)> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(invalid("SSE hub is closed."));
        }
        let (sender, receiver) = channel();
        if let Some(last) = last_event_id {
            for (seq, encoded) in &state.buffer {
                if *seq > last {
                    // The receiver is fresh and unbounded; send
                    // cannot fail here.
                    let _ = sender.send(encoded.clone());
                }
            }
        }
        let id = state.next_subscriber_id;
        state.next_subscriber_id += 1;
        state.subscribers.push((id, sender));
        Ok((id, receiver))
    }

    /// Remove a subscriber; `false` when the id is unknown.
    pub fn unsubscribe(&self, id: u64) -> bool {
        let mut state = lock(&self.state);
        let before = state.subscribers.len();
        state.subscribers.retain(|(seen, _)| *seen != id);
        state.subscribers.len() != before
    }

    pub fn subscriber_count(&self) -> usize {
        lock(&self.state).subscribers.len()
    }

    pub fn buffered_count(&self) -> usize {
        lock(&self.state).buffer.len()
    }

    /// Idempotent: clears subscribers and buffer. Publishing or
    /// subscribing afterwards is `sse.invalid`.
    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        state.subscribers.clear();
        state.buffer.clear();
    }
}
