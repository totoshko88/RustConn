//! Tests for the tracing span-name constants.
//!
//! The `tracing` subscriber is initialised by the application entry point;
//! only the canonical span names are exercised here.

use rustconn_core::span_names;

#[test]
fn span_names_are_defined() {
    assert!(!span_names::SEARCH_EXECUTE.is_empty());
    assert!(!span_names::IMPORT_EXECUTE.is_empty());
    assert!(!span_names::EXPORT_EXECUTE.is_empty());
}

#[test]
fn span_names_follow_naming_convention() {
    // Verify span names follow the "category.operation" convention
    assert!(span_names::SEARCH_EXECUTE.contains('.'));
    assert!(span_names::IMPORT_EXECUTE.contains('.'));
    assert!(span_names::EXPORT_EXECUTE.contains('.'));
}
