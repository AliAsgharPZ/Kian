import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import test from "node:test";
import {
  authMiddleware,
  BUILTIN_CAPABILITIES,
  currentRoles,
  currentSubject,
  errorStatus,
  hashPassword,
  KianError,
  passwordNeedsRehash,
  requireRoles,
  SessionStore,
  signToken,
  verifyPassword,
  verifyToken,
  type KianRequest,
} from "../src/index.ts";

const SECRET = "k".repeat(32);
const NOW = 1_700_000_000;
const PASSWORD_VECTOR =
  "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4";
const TOKEN_VECTOR =
  "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOlsiYWRtaW4iLCJlZGl0b3IiXSwiaXNzIjoia2lhbiIsImF1ZCI6ImFwaSIsImlhdCI6MTcwMDAwMDAwMCwiZXhwIjoxNzAwMDAzNjAwLCJ0ZW5hbnQiOiJhY21lIn0.mi_r0KlnkmSjN78hk3L25zuF8JToL_r_NMnC06-sIt0";

function codeOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

async function rejectsWith(
  value: unknown,
  code: string,
  message?: string,
): Promise<KianError> {
  try {
    await value;
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    assert.equal(err.code, code);
    if (message !== undefined) assert.equal(err.message, message);
    return err;
  }
  assert.fail("expected rejection");
}

/** Sign an arbitrary payload JSON, bypassing signToken validation. */
function craftToken(
  payloadJson: string,
  headerJson = '{"alg":"HS256","typ":"KIAN"}',
  secret: string = SECRET,
): string {
  const header = Buffer.from(headerJson, "utf8").toString("base64url");
  const payload = Buffer.from(payloadJson, "utf8").toString("base64url");
  const signature = createHmac("sha256", secret)
    .update(`${header}.${payload}`, "ascii")
    .digest()
    .toString("base64url");
  return `${header}.${payload}.${signature}`;
}

function makeRequest(
  headers: Record<string, string> = {},
  context: Record<string, string> = Object.create(null),
): KianRequest {
  return {
    method: "GET",
    path: "/",
    headers,
    params: {},
    requestId: "req_test",
    context,
  };
}

const okNext = async () => ({ status: 200, headers: {}, body: "ok" });

/* Password hashing */

test("password deterministic vector verifies", () => {
  const salt = Uint8Array.from({ length: 16 }, (_, i) => i);
  const encoded = hashPassword("correct horse battery staple", {
    iterations: 1000,
    salt,
  });
  assert.equal(encoded, PASSWORD_VECTOR);
  assert.equal(verifyPassword("correct horse battery staple", encoded), true);
  assert.equal(verifyPassword("correct horse battery staple!", encoded), false);
  assert.equal(verifyPassword("", encoded), false);
  assert.equal(verifyPassword("x".repeat(1025), encoded), false);
});

test("malformed password encodings never verify and need rehash", () => {
  const parts = PASSWORD_VECTOR.split("$");
  const withPart = (index: number, value: string): string =>
    parts.map((part, i) => (i === index ? value : part)).join("$");
  const malformed = [
    "",
    "not-a-hash",
    withPart(0, "kian-pbkdf2-sha512"),
    withPart(1, "v2"),
    withPart(2, "0"),
    withPart(2, "2000001"),
    withPart(2, "01000"),
    withPart(2, "abc"),
    withPart(2, "-5"),
    withPart(2, "1e3"),
    withPart(3, `${parts[3]}==`),
    withPart(3, "AAECAw"), // 4-byte salt, too short
    withPart(3, `${(parts[3] as string).slice(0, -1)}x`), // non-canonical
    withPart(4, (parts[4] as string).slice(0, -1)), // 31-byte hash
    withPart(4, `+${(parts[4] as string).slice(1)}`),
    `${PASSWORD_VECTOR}$extra`,
    parts.slice(0, 4).join("$"),
  ];
  assert.ok(malformed.length >= 10);
  for (const encoded of malformed) {
    assert.equal(
      verifyPassword("correct horse battery staple", encoded),
      false,
      encoded,
    );
    assert.equal(passwordNeedsRehash(encoded, 1000), true, encoded);
  }
  assert.equal(verifyPassword("pw", undefined as unknown as string), false);
});

test("passwordNeedsRehash compares against the target", () => {
  assert.equal(passwordNeedsRehash(PASSWORD_VECTOR, 999), false);
  assert.equal(passwordNeedsRehash(PASSWORD_VECTOR, 1000), false);
  assert.equal(passwordNeedsRehash(PASSWORD_VECTOR, 1001), true);
  assert.equal(passwordNeedsRehash(PASSWORD_VECTOR), true); // default 600k
  for (const target of [0, -1, 2_000_001, 1.5]) {
    const err = codeOf(() => passwordNeedsRehash(PASSWORD_VECTOR, target));
    assert.equal(err.code, "auth.invalid");
    assert.deepEqual(err.details, { key: "iterations" });
  }
});

test("hash defaults shape and random salts differ", () => {
  const encoded = hashPassword("hunter2");
  const parts = encoded.split("$");
  assert.equal(parts.length, 5);
  assert.equal(parts[0], "kian-pbkdf2-sha256");
  assert.equal(parts[1], "v1");
  assert.equal(parts[2], "600000");
  assert.equal(Buffer.from(parts[3] as string, "base64url").length, 16);
  assert.equal(Buffer.from(parts[4] as string, "base64url").length, 32);
  assert.equal(verifyPassword("hunter2", encoded), true);

  const a = hashPassword("hunter2", { iterations: 1000 });
  const b = hashPassword("hunter2", { iterations: 1000 });
  assert.notEqual(a, b);
  assert.equal(verifyPassword("hunter2", a), true);
  assert.equal(verifyPassword("hunter2", b), true);
});

test("hashPassword validation reports the offending key", () => {
  const cases: Array<[() => unknown, string]> = [
    [() => hashPassword(""), "password"],
    [() => hashPassword("x".repeat(1025)), "password"],
    [() => hashPassword("pw", { iterations: 0 }), "iterations"],
    [() => hashPassword("pw", { iterations: 2_000_001 }), "iterations"],
    [() => hashPassword("pw", { salt: new Uint8Array(7) }), "salt"],
    [() => hashPassword("pw", { salt: new Uint8Array(65) }), "salt"],
  ];
  for (const [fn, key] of cases) {
    const err = codeOf(fn);
    assert.equal(err.code, "auth.invalid");
    assert.deepEqual(err.details, { key });
    assert.match(err.message, new RegExp(`^Invalid auth: "${key}" must be .+\\.$`));
    assert.ok(err.remediation?.startsWith(`Set "${key}" to `));
  }
});

/* Signed tokens */

test("token deterministic vector matches exactly", () => {
  const token = signToken(SECRET, {
    subject: "user-42",
    roles: ["admin", "editor"],
    claims: { tenant: "acme" },
    issuer: "kian",
    audience: "api",
    nowSec: NOW,
    expiresInSec: 3600,
  });
  assert.equal(token, TOKEN_VECTOR);
  const payload = Buffer.from(
    (token.split(".")[1] as string),
    "base64url",
  ).toString("utf8");
  assert.equal(
    payload,
    '{"sub":"user-42","roles":["admin","editor"],"iss":"kian","aud":"api","iat":1700000000,"exp":1700003600,"tenant":"acme"}',
  );
});

test("token round-trip with defaults and sorted claims", () => {
  const token = signToken(Buffer.from(SECRET), {
    subject: "user-7",
    claims: { zeta: "z", alpha: "a" },
    nowSec: NOW,
  });
  const payload = Buffer.from(
    token.split(".")[1] as string,
    "base64url",
  ).toString("utf8");
  assert.equal(
    payload,
    `{"sub":"user-7","roles":[],"iat":${NOW},"exp":${NOW + 3600},"alpha":"a","zeta":"z"}`,
  );
  const claims = verifyToken(token, SECRET, { nowSec: NOW + 10 });
  assert.deepEqual(claims, {
    subject: "user-7",
    roles: [],
    issuedAt: NOW,
    expiresAt: NOW + 3600,
    claims: { alpha: "a", zeta: "z" },
  });
  assert.ok(!("issuer" in claims));
  assert.ok(!("notBefore" in claims));
});

test("tampered payload, signature and header alg are rejected", () => {
  const [header, payload, signature] = TOKEN_VECTOR.split(".") as [
    string,
    string,
    string,
  ];
  const otherPayload = Buffer.from(
    '{"sub":"user-43","roles":["admin"],"iss":"kian","aud":"api","iat":1700000000,"exp":1700003600}',
    "utf8",
  ).toString("base64url");
  const flippedSignature = `${signature.startsWith("A") ? "B" : "A"}${signature.slice(1)}`;
  const cases = [
    `${header}.${otherPayload}.${signature}`,
    `${header}.${payload}.${flippedSignature}`,
    // Correctly signed, but the header is not the exact KIAN header.
    craftToken(
      '{"sub":"user-42","roles":[],"iat":1700000000,"exp":1700003600}',
      '{"alg":"none","typ":"KIAN"}',
    ),
    craftToken(
      '{"sub":"user-42","roles":[],"iat":1700000000,"exp":1700003600}',
      '{"typ":"KIAN","alg":"HS256"}',
    ),
    `${header}.${payload}`, // missing segment
    `${header}.${payload}.${signature}.extra`,
    `${header}.${payload}.${signature}=`, // padding
    ` ${TOKEN_VECTOR}`,
    "x".repeat(8193),
    "",
  ];
  for (const token of cases) {
    const err = codeOf(() => verifyToken(token, SECRET, { nowSec: NOW }));
    assert.equal(err.code, "auth.unauthenticated", token);
    assert.equal(err.message, "Invalid token.");
    assert.deepEqual(err.details, {});
  }
});

test("expiry boundary and clock skew", () => {
  const token = signToken(SECRET, {
    subject: "u",
    nowSec: NOW,
    expiresInSec: 60,
  });
  assert.equal(verifyToken(token, SECRET, { nowSec: NOW + 59 }).subject, "u");
  const err = codeOf(() => verifyToken(token, SECRET, { nowSec: NOW + 60 }));
  assert.equal(err.code, "auth.expired");
  assert.equal(err.message, "Token expired.");
  // Skew extends validity to exp + skew (exclusive).
  assert.equal(
    verifyToken(token, SECRET, { nowSec: NOW + 89, clockSkewSec: 30 }).subject,
    "u",
  );
  assert.equal(
    codeOf(() =>
      verifyToken(token, SECRET, { nowSec: NOW + 90, clockSkewSec: 30 }),
    ).code,
    "auth.expired",
  );
});

test("not-before and issued-in-future checks", () => {
  const token = signToken(SECRET, {
    subject: "u",
    nowSec: NOW,
    notBeforeSec: NOW + 100,
    expiresInSec: 3600,
  });
  const err = codeOf(() => verifyToken(token, SECRET, { nowSec: NOW + 99 }));
  assert.equal(err.code, "auth.unauthenticated");
  assert.equal(err.message, "Token not yet valid.");
  assert.equal(verifyToken(token, SECRET, { nowSec: NOW + 100 }).notBefore, NOW + 100);
  assert.equal(
    verifyToken(token, SECRET, { nowSec: NOW + 90, clockSkewSec: 10 }).subject,
    "u",
  );

  const future = signToken(SECRET, { subject: "u", nowSec: NOW + 100 });
  const futureErr = codeOf(() => verifyToken(future, SECRET, { nowSec: NOW }));
  assert.equal(futureErr.code, "auth.unauthenticated");
  assert.equal(futureErr.message, "Token issued in the future.");
  assert.equal(
    verifyToken(future, SECRET, { nowSec: NOW, clockSkewSec: 100 }).subject,
    "u",
  );
});

test("issuer and audience expectations", () => {
  const token = signToken(SECRET, {
    subject: "u",
    issuer: "kian",
    audience: "api",
    nowSec: NOW,
  });
  assert.equal(
    verifyToken(token, SECRET, { nowSec: NOW, issuer: "kian", audience: "api" })
      .issuer,
    "kian",
  );
  const issuerErr = codeOf(() =>
    verifyToken(token, SECRET, { nowSec: NOW, issuer: "other" }),
  );
  assert.equal(issuerErr.code, "auth.unauthenticated");
  assert.equal(issuerErr.message, "Invalid token issuer.");
  const audienceErr = codeOf(() =>
    verifyToken(token, SECRET, { nowSec: NOW, audience: "other" }),
  );
  assert.equal(audienceErr.message, "Invalid token audience.");

  const bare = signToken(SECRET, { subject: "u", nowSec: NOW });
  assert.equal(
    codeOf(() => verifyToken(bare, SECRET, { nowSec: NOW, issuer: "kian" }))
      .message,
    "Invalid token issuer.",
  );
  assert.equal(
    codeOf(() => verifyToken(bare, SECRET, { nowSec: NOW, audience: "api" }))
      .message,
    "Invalid token audience.",
  );
});

test("payload shape defects are Invalid token", () => {
  const payloads = [
    '{"sub":"u","sub":"v","roles":[],"iat":100,"exp":200}', // duplicate key
    '{"roles":[],"iat":100,"exp":200}', // missing sub
    '{"sub":"u","iat":100,"exp":200}', // missing roles
    '{"sub":"u","roles":[],"exp":200}', // missing iat
    '{"sub":"u","roles":[],"iat":100}', // missing exp
    '{"sub":"u","roles":[],"iat":200,"exp":200}', // exp <= iat
    '{"sub":"u","roles":["admin","admin"],"iat":100,"exp":200}',
    '{"sub":"u","roles":["Admin"],"iat":100,"exp":200}',
    '{"sub":"u","roles":"admin","iat":100,"exp":200}',
    '{"sub":"","roles":[],"iat":100,"exp":200}',
    '{"sub":"u","roles":[],"iat":1e2,"exp":200}',
    '{"sub":"u","roles":[],"iat":-1,"exp":200}',
    '{"sub":"u","roles":[],"iat":100,"exp":9007199254740992}',
    '{"sub":"u","roles":[],"iat":100,"exp":200,"Bad":1}',
    '{"sub":"u","roles":[],"iat":100,"exp":200,"tenant":42}',
    '{"sub":"u","roles":[],"iat":100,"exp":200,"tenant":"a\\u0001b"}',
    '{"sub":"\\ud800","roles":[],"iat":100,"exp":200}', // lone surrogate
    '["sub","u"]',
    '{"sub":"u","roles":[],"iat":100,"exp":200} trailing',
    "not json",
  ];
  for (const payload of payloads) {
    const err = codeOf(() =>
      verifyToken(craftToken(payload), SECRET, { nowSec: 150 }),
    );
    assert.equal(err.code, "auth.unauthenticated", payload);
    assert.equal(err.message, "Invalid token.", payload);
  }
});

test("sign validation: secret, subject, roles, claims, times", () => {
  const cases: Array<[() => unknown, string]> = [
    [() => signToken("short", { subject: "u" }), "secret"],
    [() => signToken("k".repeat(1025), { subject: "u" }), "secret"],
    [() => signToken(SECRET, { subject: "" }), "subject"],
    [() => signToken(SECRET, { subject: "a\u0001b" }), "subject"],
    [() => signToken(SECRET, { subject: "x".repeat(257) }), "subject"],
    [() => signToken(SECRET, { subject: "u", roles: ["Admin"] }), "roles"],
    [() => signToken(SECRET, { subject: "u", roles: ["a", "a"] }), "roles"],
    [() => signToken(SECRET, { subject: "u", claims: { sub: "x" } }), "claims"],
    [() => signToken(SECRET, { subject: "u", claims: { exp: "x" } }), "claims"],
    [() => signToken(SECRET, { subject: "u", claims: { Bad: "x" } }), "claims"],
    [
      () => signToken(SECRET, { subject: "u", claims: { ok: "x".repeat(1025) } }),
      "claims",
    ],
    [() => signToken(SECRET, { subject: "u", issuer: "" }), "issuer"],
    [() => signToken(SECRET, { subject: "u", audience: "" }), "audience"],
    [() => signToken(SECRET, { subject: "u", expiresInSec: 0 }), "expiresInSec"],
    [
      () => signToken(SECRET, { subject: "u", expiresInSec: 31_536_001 }),
      "expiresInSec",
    ],
    [() => signToken(SECRET, { subject: "u", nowSec: -1 }), "nowSec"],
    [() => signToken(SECRET, { subject: "u", notBeforeSec: -1 }), "notBeforeSec"],
  ];
  for (const [fn, key] of cases) {
    const err = codeOf(fn);
    assert.equal(err.code, "auth.invalid", key);
    assert.deepEqual(err.details, { key });
  }
});

test("verify validates the secret before the token", () => {
  const err = codeOf(() => verifyToken("garbage", "short"));
  assert.equal(err.code, "auth.invalid");
  assert.deepEqual(err.details, { key: "secret" });
  const skewErr = codeOf(() =>
    verifyToken(TOKEN_VECTOR, SECRET, { nowSec: NOW, clockSkewSec: 3601 }),
  );
  assert.equal(skewErr.code, "auth.invalid");
  assert.deepEqual(skewErr.details, { key: "clockSkewSec" });
});

/* Sessions */

test("session create/get snapshot and id shape", () => {
  const store = new SessionStore();
  const created = store.create("user-42", ["admin"], { nowSec: NOW });
  assert.match(created.id, /^ses_[0-9a-f]{64}$/);
  assert.deepEqual(created, {
    id: created.id,
    subject: "user-42",
    roles: ["admin"],
    createdAt: NOW,
    expiresAt: NOW + 86_400,
    lastSeenAt: NOW,
  });
  assert.deepEqual(store.get(created.id, { nowSec: NOW + 10 }), created);
  assert.equal(store.count(NOW + 10), 1);
});

test("session touch slides expiry up to the absolute cap", () => {
  const store = new SessionStore({ ttlSec: 100, absoluteTtlSec: 250 });
  const created = store.create("u", [], { nowSec: 1000 });
  const touched = store.get(created.id, { nowSec: 1090, touch: true });
  assert.equal(touched?.expiresAt, 1190);
  assert.equal(touched?.lastSeenAt, 1090);
  const capped = store.get(created.id, { nowSec: 1180, touch: true });
  assert.equal(capped?.expiresAt, 1250); // createdAt + absoluteTtlSec
  assert.equal(store.get(created.id, { nowSec: 1249 })?.id, created.id);
  assert.equal(store.get(created.id, { nowSec: 1250 }), null);
});

test("session expiry, malformed and unknown ids", () => {
  const store = new SessionStore({ ttlSec: 10, absoluteTtlSec: 100 });
  const created = store.create("u", [], { nowSec: 0 });
  assert.equal(store.get(created.id, { nowSec: 9 })?.id, created.id);
  assert.equal(store.get(created.id, { nowSec: 10 }), null);
  // Expired entry was removed by get.
  assert.equal(store.revoke(created.id), false);
  assert.equal(store.get("ses_nothex", { nowSec: 0 }), null);
  assert.equal(store.get(`ses_${"0".repeat(64)}`, { nowSec: 0 }), null);
  assert.equal(store.get("", { nowSec: 0 }), null);
  assert.equal(store.revoke("garbage"), false);
});

test("session revoke, revokeAll, prune and count", () => {
  const store = new SessionStore({ ttlSec: 10, absoluteTtlSec: 100 });
  const a1 = store.create("alice", [], { nowSec: 0 });
  store.create("alice", [], { nowSec: 0 });
  const bob = store.create("bob", [], { nowSec: 5 });
  assert.equal(store.count(6), 3);
  assert.equal(store.revoke(a1.id), true);
  assert.equal(store.revoke(a1.id), false);
  // Alice's remaining session is expired at 20 but still stored.
  assert.equal(store.revokeAll("alice"), 1);
  assert.equal(store.revokeAll("alice"), 0);
  assert.equal(store.prune(20), 1); // bob expired at 15
  assert.equal(store.count(20), 0);
  assert.equal(store.get(bob.id, { nowSec: 20 }), null);
});

test("session snapshots are copies", () => {
  const store = new SessionStore();
  const roles = ["admin"];
  const created = store.create("u", roles, { nowSec: NOW });
  roles.push("editor");
  created.roles.push("editor");
  const fetched = store.get(created.id, { nowSec: NOW });
  assert.deepEqual(fetched?.roles, ["admin"]);
  fetched?.roles.push("editor");
  assert.deepEqual(store.get(created.id, { nowSec: NOW })?.roles, ["admin"]);
});

test("session store validation", () => {
  const cases: Array<[() => unknown, string]> = [
    [() => new SessionStore({ ttlSec: 0 }), "ttlSec"],
    [() => new SessionStore({ ttlSec: 31_536_001 }), "ttlSec"],
    [() => new SessionStore({ absoluteTtlSec: 0 }), "absoluteTtlSec"],
    [
      () => new SessionStore({ ttlSec: 100, absoluteTtlSec: 99 }),
      "absoluteTtlSec",
    ],
    [() => new SessionStore().create(""), "subject"],
    [() => new SessionStore().create("u", ["Bad"]), "roles"],
    [() => new SessionStore().create("u", ["a", "a"]), "roles"],
  ];
  for (const [fn, key] of cases) {
    const err = codeOf(fn);
    assert.equal(err.code, "auth.invalid", key);
    assert.deepEqual(err.details, { key });
  }
});

/* Middleware + role guard */

test("authMiddleware accepts a valid Bearer token and sets context", async () => {
  const middleware = authMiddleware({ secret: SECRET, nowSec: NOW });
  const req = makeRequest({ Authorization: `Bearer ${TOKEN_VECTOR}` });
  const response = await middleware(req, okNext);
  assert.equal(response.status, 200);
  assert.equal(req.context["auth.subject"], "user-42");
  assert.equal(req.context["auth.roles"], "admin,editor");
  assert.equal(req.context["auth.expires_at"], String(NOW + 3600));
  assert.equal(currentSubject(req), "user-42");
  assert.deepEqual(currentRoles(req), ["admin", "editor"]);

  // Scheme and header name are case-insensitive.
  const lower = makeRequest({ authorization: `bearer ${TOKEN_VECTOR}` });
  assert.equal((await middleware(lower, okNext)).status, 200);
});

test("authMiddleware missing or malformed header", async () => {
  const middleware = authMiddleware({ secret: SECRET, nowSec: NOW });
  const headers: Array<Record<string, string>> = [
    {},
    { authorization: "" },
    { authorization: "Bearer" },
    { authorization: "Bearer " },
    { authorization: `Bearer  ${TOKEN_VECTOR}` },
    { authorization: `Bearer ${TOKEN_VECTOR} extra` },
    { authorization: `Basic ${TOKEN_VECTOR}` },
    { authorization: TOKEN_VECTOR },
  ];
  for (const header of headers) {
    const err = await rejectsWith(
      middleware(makeRequest(header), okNext),
      "auth.unauthenticated",
      "Authentication required.",
    );
    assert.deepEqual(err.details, { scheme: "Bearer" });
  }
});

test("authMiddleware propagates token errors unchanged", async () => {
  const expired = signToken(SECRET, {
    subject: "u",
    nowSec: NOW - 7200,
    expiresInSec: 3600,
  });
  const middleware = authMiddleware({ secret: SECRET, nowSec: NOW });
  await rejectsWith(
    middleware(makeRequest({ authorization: `Bearer ${expired}` }), okNext),
    "auth.expired",
    "Token expired.",
  );
  await rejectsWith(
    middleware(makeRequest({ authorization: "Bearer not.a.token" }), okNext),
    "auth.unauthenticated",
    "Invalid token.",
  );
  // Construction-time validation.
  assert.deepEqual(
    codeOf(() => authMiddleware({ secret: "short" })).details,
    { key: "secret" },
  );
  assert.deepEqual(
    codeOf(() => authMiddleware({ secret: SECRET, clockSkewSec: -1 })).details,
    { key: "clockSkewSec" },
  );
});

test("requireRoles unauthenticated, forbidden and allowed", async () => {
  const guard = requireRoles("admin", "owner");
  const anonymous = makeRequest();
  const anonErr = await rejectsWith(
    guard(anonymous, okNext),
    "auth.unauthenticated",
    "Authentication required.",
  );
  assert.deepEqual(anonErr.details, { scheme: "Bearer" });

  const editor = makeRequest(
    {},
    Object.assign(Object.create(null), {
      "auth.subject": "user-1",
      "auth.roles": "editor",
    }),
  );
  const forbidden = await rejectsWith(
    guard(editor, okNext),
    "auth.forbidden",
    "Insufficient role.",
  );
  assert.deepEqual(forbidden.details, { required: "admin,owner" });

  const admin = makeRequest(
    {},
    Object.assign(Object.create(null), {
      "auth.subject": "user-2",
      "auth.roles": "editor,admin",
    }),
  );
  assert.equal((await guard(admin, okNext)).status, 200);
});

test("requireRoles construction validation and helpers", () => {
  for (const fn of [
    () => requireRoles(),
    () => requireRoles("Admin"),
    () => requireRoles("admin", "admin"),
  ]) {
    const err = codeOf(fn);
    assert.equal(err.code, "auth.invalid");
    assert.deepEqual(err.details, { key: "roles" });
  }
  const empty = makeRequest();
  assert.equal(currentSubject(empty), undefined);
  assert.deepEqual(currentRoles(empty), []);
  const noRoles = makeRequest(
    {},
    Object.assign(Object.create(null), {
      "auth.subject": "u",
      "auth.roles": "",
    }),
  );
  assert.equal(currentSubject(noRoles), "u");
  assert.deepEqual(currentRoles(noRoles), []);
});

test("auth capability is last and error statuses map", () => {
  assert.equal(BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.length - 1], "auth.core");
  assert.equal(errorStatus("auth.invalid"), 400);
  assert.equal(errorStatus("auth.unauthenticated"), 401);
  assert.equal(errorStatus("auth.forbidden"), 403);
  assert.equal(errorStatus("auth.expired"), 401);
});

test("parity: non-plain-decimal payload times and overlong sign rejected", () => {
  for (const payload of [
    '{"sub":"u","roles":[],"iat":1e3,"exp":2000}',
    '{"sub":"u","roles":[],"iat":1000.0,"exp":2000}',
  ]) {
    const err = codeOf(() =>
      verifyToken(craftToken(payload), SECRET, { nowSec: 1500 }),
    );
    assert.equal(err.code, "auth.unauthenticated");
    assert.equal(err.message, "Invalid token.");
  }
  const claims: Record<string, string> = {};
  for (let i = 0; i < 10; i++) claims[`c${i}`] = "x".repeat(1024);
  const err = codeOf(() =>
    signToken(SECRET, { subject: "u", claims, nowSec: NOW }),
  );
  assert.equal(err.code, "auth.invalid");
  assert.deepEqual(err.details, { key: "token" });
  assert.equal(err.message, 'Invalid auth: "token" must be at most 8192 characters.');
});
