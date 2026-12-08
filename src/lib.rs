//! Minimal shared surface for out-of-crate consumers (integration tests in
//! `tests/` and the `xtask` harness) that stage fixture files for the `ak`
//! binary. Intentionally dependency-free so these consumers stay cheap to
//! build.

/// The project declaration file `ak compose up` / `ak dev` read. Its name is
/// fixed so the discovery rule is one fact in one place (the CLI passes the
/// file's CONTENT to the daemon — a tcp:// client and the daemon may live on
/// different machines).
pub const DECLARATION_FILE: &str = "appkeeper.toml";
