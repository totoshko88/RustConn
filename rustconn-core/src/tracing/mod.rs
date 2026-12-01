//! Structured-logging helpers for `RustConn`.
//!
//! Provides the canonical span names used by the search, import and export
//! operations so log spans are named consistently. The `tracing` subscriber
//! itself is initialised by the application entry point via `tracing_subscriber`
//! (see `rustconn/src/main.rs`).

pub mod perf;

/// Standard span names for `RustConn` operations
pub mod span_names {
    /// Search execution span
    pub const SEARCH_EXECUTE: &str = "search.execute";
    /// Import operation span
    pub const IMPORT_EXECUTE: &str = "import.execute";
    /// Export operation span
    pub const EXPORT_EXECUTE: &str = "export.execute";
}
