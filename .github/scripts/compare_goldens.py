import hashlib, re, sys
pairs = [
    ("openapi", "editions/rust/crates/kian-core/tests/openapi.rs",
     "editions/typescript/packages/core/test/openapi.test.ts"),
    ("cors", "editions/rust/crates/kian-core/tests/cors.rs",
     "editions/typescript/packages/core/test/cors.test.ts"),
    ("etag", "editions/rust/crates/kian-core/tests/etag.rs",
     "editions/typescript/packages/core/test/etag.test.ts"),
    ("security-headers", "editions/rust/crates/kian-core/tests/security_headers.rs",
     "editions/typescript/packages/core/test/security-headers.test.ts"),
]
fail = 0
for name, rs_path, ts_path in pairs:
    rs = open(rs_path, encoding="utf-8").read()
    ts = open(ts_path, encoding="utf-8").read()
    m_rs = re.search(r'const GOLDEN: &str = r#"(.*?)"#;', rs, re.S)
    m_ts = re.search(r"const GOLDEN = `(.*?)`;", ts, re.S)
    if not m_rs or not m_ts:
        print(f"{name}: GOLDEN not found rs={bool(m_rs)} ts={bool(m_ts)}")
        fail += 1
        continue
    b_rs = m_rs.group(1).encode()
    # TS template literal: resolve backslash escapes to the actual string value
    b_ts = re.sub(r"\\(.)", r"\1", m_ts.group(1), flags=re.S).encode()
    equal = b_rs == b_ts
    print(f"{name}: rust {len(b_rs)} bytes sha256={hashlib.sha256(b_rs).hexdigest()} "
          f"ts {len(b_ts)} bytes sha256={hashlib.sha256(b_ts).hexdigest()} equal={equal}")
    if not equal:
        fail += 1
print(f"compared {len(pairs)} goldens, mismatches {fail}")
sys.exit(1 if fail else 0)
