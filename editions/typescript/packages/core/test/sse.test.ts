import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  encodeSseComment,
  encodeSseEvent,
  errorStatus,
  KianError,
  parseSse,
  SseHub,
} from "../src/index.ts";

function errOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

test("sse encode: exact strings, field order, multi-line, empty", () => {
  assert.equal(encodeSseEvent({ data: "hello" }), "data: hello\n\n");
  assert.equal(encodeSseEvent({ data: "" }), "data: \n\n");
  assert.equal(
    encodeSseEvent({ data: "a\nb\r\nc\rd" }),
    "data: a\ndata: b\ndata: c\ndata: d\n\n",
  );
  assert.equal(
    encodeSseEvent({ data: "x", event: "ping", id: "42", retryMs: 3000 }),
    "event: ping\nid: 42\nretry: 3000\ndata: x\n\n",
  );
  assert.equal(encodeSseEvent({ data: "x", id: "" }), "id: \ndata: x\n\n");
  assert.equal(encodeSseEvent({ data: "x", retryMs: 0 }), "retry: 0\ndata: x\n\n");
  assert.equal(
    encodeSseEvent({ data: "trailing\n" }),
    "data: trailing\ndata: \n\n",
  );
});

test("sse encode: invalid inputs, exact messages", () => {
  const cases: [() => unknown, string][] = [
    [
      () => encodeSseEvent({ data: 42 as unknown as string }),
      "SSE data must be a string.",
    ],
    [
      () => encodeSseEvent({ data: "x", event: "" }),
      "SSE event name must not be empty or contain line breaks or NUL.",
    ],
    [
      () => encodeSseEvent({ data: "x", event: "a\nb" }),
      "SSE event name must not be empty or contain line breaks or NUL.",
    ],
    [
      () => encodeSseEvent({ data: "x", event: "a\0b" }),
      "SSE event name must not be empty or contain line breaks or NUL.",
    ],
    [
      () => encodeSseEvent({ data: "x", id: "a\rb" }),
      "SSE id must not contain line breaks or NUL.",
    ],
    [
      () => encodeSseEvent({ data: "x", id: "a\0b" }),
      "SSE id must not contain line breaks or NUL.",
    ],
    [
      () => encodeSseEvent({ data: "x", retryMs: -1 }),
      "SSE retry must be an integer between 0 and 2147483647.",
    ],
    [
      () => encodeSseEvent({ data: "x", retryMs: 1.5 }),
      "SSE retry must be an integer between 0 and 2147483647.",
    ],
    [
      () => encodeSseEvent({ data: "x", retryMs: 2147483648 }),
      "SSE retry must be an integer between 0 and 2147483647.",
    ],
  ];
  for (const [fn, message] of cases) {
    const err = errOf(fn);
    assert.equal(err.code, "sse.invalid");
    assert.equal(err.message, message);
  }
});

test("sse comment: lines, empty, round-trip ignored by parser", () => {
  assert.equal(encodeSseComment("hi"), ": hi\n\n");
  assert.equal(encodeSseComment(""), ": \n\n");
  assert.equal(encodeSseComment("a\nb\r\nc"), ": a\n: b\n: c\n\n");
  assert.deepEqual(parseSse(encodeSseComment("only a comment")), []);
});

test("sse parse: basic, defaults, multi-line data, empty data", () => {
  assert.deepEqual(parseSse("data: hello\n\n"), [
    { data: "hello", event: "message", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("event: ping\ndata: a\ndata: b\n\n"), [
    { data: "a\nb", event: "ping", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("data:\n\n"), [
    { data: "", event: "message", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("data\n\n"), [
    { data: "", event: "message", id: null, retryMs: null },
  ]);
  // Exactly one leading space is stripped from the value.
  assert.deepEqual(parseSse("data:  spaced\ndata:no-space\n\n"), [
    { data: " spaced\nno-space", event: "message", id: null, retryMs: null },
  ]);
});

test("sse parse: comments, unknown fields, BOM, CRLF and CR endings", () => {
  assert.deepEqual(
    parseSse(": comment\nfoo: bar\ndata: x\nunknown\n\n"),
    [{ data: "x", event: "message", id: null, retryMs: null }],
  );
  assert.deepEqual(parseSse("\uFEFFdata: bom\n\n"), [
    { data: "bom", event: "message", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("data: crlf\r\n\r\ndata: cr\r\r"), [
    { data: "crlf", event: "message", id: null, retryMs: null },
    { data: "cr", event: "message", id: null, retryMs: null },
  ]);
});

test("sse parse: id persists, retry does not, no-data block updates id", () => {
  assert.deepEqual(
    parseSse(
      "id: 7\nretry: 250\ndata: one\n\n" +
        "data: two\n\n" +
        "id: 9\nretry: 100\n\n" +
        "data: three\n\n",
    ),
    [
      { data: "one", event: "message", id: "7", retryMs: 250 },
      { data: "two", event: "message", id: "7", retryMs: null },
      { data: "three", event: "message", id: "9", retryMs: null },
    ],
  );
  // An id containing NUL is ignored; a non-digit retry is ignored.
  assert.deepEqual(parseSse("id: a\0b\nretry: 12x\ndata: x\n\n"), [
    { data: "x", event: "message", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("retry: 007\ndata: x\n\n"), [
    { data: "x", event: "message", id: null, retryMs: 7 },
  ]);
});

test("sse parse: incomplete tail discarded, event resets per block", () => {
  assert.deepEqual(parseSse("data: kept\n\ndata: dropped"), [
    { data: "kept", event: "message", id: null, retryMs: null },
  ]);
  assert.deepEqual(parseSse("data: no blank line\n"), []);
  assert.deepEqual(parseSse(""), []);
  assert.deepEqual(parseSse("event: ping\n\ndata: x\n\n"), [
    { data: "x", event: "message", id: null, retryMs: null },
  ]);
});

test("sse hub: seq, encoding, delivery, supplied id ignored", () => {
  const hub = new SseHub();
  const received: string[] = [];
  const unsubscribe = hub.subscribe((encoded) => received.push(encoded));
  assert.equal(hub.subscriberCount, 1);
  assert.equal(hub.publish({ data: "one" }), 1);
  assert.equal(hub.publish({ data: "two", event: "ping", id: "ignored" }), 2);
  assert.deepEqual(received, [
    "id: 1\ndata: one\n\n",
    "event: ping\nid: 2\ndata: two\n\n",
  ]);
  assert.equal(hub.bufferedCount, 2);
  unsubscribe();
  unsubscribe();
  assert.equal(hub.subscriberCount, 0);
  assert.equal(hub.publish({ data: "three" }), 3);
  assert.equal(received.length, 2);
});

test("sse hub: replay from lastEventId, eviction, zero limit", () => {
  const hub = new SseHub({ replayLimit: 2 });
  hub.publish({ data: "a" });
  hub.publish({ data: "b" });
  hub.publish({ data: "c" });
  assert.equal(hub.bufferedCount, 2);
  const replayed: string[] = [];
  hub.subscribe((encoded) => replayed.push(encoded), { lastEventId: 1 });
  assert.deepEqual(replayed, ["id: 2\ndata: b\n\n", "id: 3\ndata: c\n\n"]);
  const none: string[] = [];
  hub.subscribe((encoded) => none.push(encoded), { lastEventId: 3 });
  assert.deepEqual(none, []);
  const liveOnly: string[] = [];
  hub.subscribe((encoded) => liveOnly.push(encoded));
  assert.deepEqual(liveOnly, []);

  const noBuffer = new SseHub({ replayLimit: 0 });
  noBuffer.publish({ data: "x" });
  assert.equal(noBuffer.bufferedCount, 0);
});

test("sse hub: listener isolation and failed publish consumes no seq", () => {
  const hub = new SseHub();
  const received: string[] = [];
  hub.subscribe(() => {
    throw new Error("bad listener");
  });
  hub.subscribe((encoded) => received.push(encoded));
  assert.equal(hub.publish({ data: "ok" }), 1);
  assert.deepEqual(received, ["id: 1\ndata: ok\n\n"]);
  const err = errOf(() => hub.publish({ data: "x", event: "" }));
  assert.equal(err.code, "sse.invalid");
  assert.equal(hub.publish({ data: "next" }), 2);
});

test("sse hub: validation and close", () => {
  for (const replayLimit of [-1, 1.5, 100001]) {
    const err = errOf(() => new SseHub({ replayLimit }));
    assert.equal(err.code, "sse.invalid");
    assert.equal(
      err.message,
      "SSE replayLimit must be an integer between 0 and 100000.",
    );
  }
  const hub = new SseHub();
  for (const lastEventId of [-1, 0.5]) {
    const err = errOf(() => hub.subscribe(() => {}, { lastEventId }));
    assert.equal(err.code, "sse.invalid");
    assert.equal(
      err.message,
      "SSE lastEventId must be an integer greater than or equal to 0.",
    );
  }
  hub.publish({ data: "x" });
  hub.subscribe(() => {});
  hub.close();
  hub.close();
  assert.equal(hub.subscriberCount, 0);
  assert.equal(hub.bufferedCount, 0);
  assert.equal(errOf(() => hub.publish({ data: "y" })).message, "SSE hub is closed.");
  assert.equal(errOf(() => hub.subscribe(() => {})).message, "SSE hub is closed.");
});

test("slice 17 capability appended and error status", () => {
  assert.deepEqual(BUILTIN_CAPABILITIES.slice(-6), [
    "realtime.sse",
    "http.client",
    "http.static",
    "i18n.translator",
    "config.file",
    "cli.parser",
  ]);
  assert.equal(BUILTIN_CAPABILITIES.length, 20);
  assert.equal(errorStatus("sse.invalid"), 400);
});
