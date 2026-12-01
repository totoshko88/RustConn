//! Integration tests for cancellation and channel patterns
//!
//! These tests verify the `CancellationToken` and the channel polling pattern
//! used to hand results from a background thread to a GTK idle callback.

use std::time::Duration;

use rustconn_core::CancellationToken;

// ========== CancellationToken Tests ==========

/// Tests that CancellationToken can be shared across threads
#[test]
fn cancellation_token_is_thread_safe() {
    let rt = tokio::runtime::Runtime::new().expect("Failed to create runtime");

    rt.block_on(async {
        let token = CancellationToken::new();
        let token_clone = token.clone();

        // Spawn a task that will cancel the token
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            token_clone.cancel();
        });

        // Wait for cancellation
        handle.await.expect("Task panicked");

        // Original token should be cancelled
        assert!(token.is_cancelled());
    });
}

/// Tests that CancellationToken reset works correctly
#[test]
fn cancellation_token_can_be_reset() {
    let token = CancellationToken::new();

    // Initially not cancelled
    assert!(!token.is_cancelled());

    // Cancel
    token.cancel();
    assert!(token.is_cancelled());

    // Reset
    token.reset();
    assert!(!token.is_cancelled());

    // Can cancel again
    token.cancel();
    assert!(token.is_cancelled());
}

// ========== Channel-Based Pattern Tests ==========

/// Tests the channel-based pattern used in spawn_blocking_with_callback
#[test]
fn channel_pattern_delivers_results() {
    let (tx, rx) = std::sync::mpsc::channel::<String>();

    // Simulate background thread work
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        let _ = tx.send("result".to_string());
    });

    // Poll for result (simulating GTK idle_add pattern)
    let mut result = None;
    for _ in 0..100 {
        match rx.try_recv() {
            Ok(r) => {
                result = Some(r);
                break;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                break;
            }
        }
    }

    assert_eq!(result, Some("result".to_string()));
}

/// Tests that channel disconnection is handled gracefully
#[test]
fn channel_disconnection_is_detected() {
    let (tx, rx) = std::sync::mpsc::channel::<String>();

    // Drop sender without sending
    drop(tx);

    // Should detect disconnection
    match rx.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            // Expected
        }
        _ => panic!("Expected Disconnected error"),
    }
}

/// Tests timeout pattern with channels
#[test]
fn channel_timeout_pattern_works() {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let start = std::time::Instant::now();
    let timeout = Duration::from_millis(100);

    // Spawn a slow task
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        let _ = tx.send("late result".to_string());
    });

    // Poll with timeout
    let mut result = None;
    while start.elapsed() < timeout {
        match rx.try_recv() {
            Ok(r) => {
                result = Some(r);
                break;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                break;
            }
        }
    }

    // Should have timed out (no result)
    assert!(result.is_none());
}
