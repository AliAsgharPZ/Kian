//! Link against the system libsqlite3 (a host facility, documented in the
//! README). Some systems ship only the versioned runtime library
//! (`libsqlite3.so.0`, no `-dev` symlink), which `-lsqlite3` cannot find;
//! in that case create the unversioned symlink inside OUT_DIR and point
//! the linker there. No crates are used.

use std::env;
use std::path::{Path, PathBuf};

const SEARCH_DIRS: &[&str] = &[
    "/usr/lib/x86_64-linux-gnu",
    "/lib/x86_64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/lib/aarch64-linux-gnu",
    "/usr/lib64",
    "/lib64",
    "/usr/lib",
    "/lib",
    "/usr/local/lib",
    "/opt/homebrew/lib",
    "/usr/local/opt/sqlite/lib",
];

fn main() {
    println!("cargo:rerun-if-env-changed=KIAN_SQLITE3_LIB_DIR");
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = env::var("KIAN_SQLITE3_LIB_DIR") {
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    }
    dirs.extend(SEARCH_DIRS.iter().map(PathBuf::from));

    // A directly linkable library (dev symlink / dylib) wins.
    for dir in &dirs {
        for name in ["libsqlite3.so", "libsqlite3.dylib"] {
            if dir.join(name).exists() {
                println!("cargo:rustc-link-search=native={}", dir.display());
                return;
            }
        }
    }
    // Versioned runtime library only: shim the symlink in OUT_DIR.
    for dir in &dirs {
        let versioned = dir.join("libsqlite3.so.0");
        if versioned.exists() {
            let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by cargo"));
            let link = out_dir.join("libsqlite3.so");
            let _ = std::fs::remove_file(&link);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&versioned, &link)
                .expect("create libsqlite3.so symlink in OUT_DIR");
            println!("cargo:rustc-link-search=native={}", out_dir.display());
            return;
        }
    }
    // Nothing found in the usual places: fall through and let the linker
    // try its default search path (and report clearly if it cannot).
    let _ = Path::new("");
}
