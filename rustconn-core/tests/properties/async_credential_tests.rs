//! Property-based tests for `CancellationToken`

use proptest::prelude::*;
use rustconn_core::CancellationToken;

// ========== Unit Tests for CancellationToken ==========

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// Property: CancellationToken clone shares state
    ///
    /// For any cancellation token, cloning it should share the cancellation state.
    #[test]
    fn cancellation_token_clone_shares_state(_seed in any::<u64>()) {
        let token1 = CancellationToken::new();
        let token2 = token1.clone();

        // Initially not cancelled
        prop_assert!(!token1.is_cancelled());
        prop_assert!(!token2.is_cancelled());

        // Cancel through token1
        token1.cancel();

        // Both should be cancelled
        prop_assert!(token1.is_cancelled());
        prop_assert!(token2.is_cancelled());
    }

    /// Property: CancellationToken reset clears state
    ///
    /// For any cancelled token, reset should clear the cancellation state.
    #[test]
    fn cancellation_token_reset_clears_state(_seed in any::<u64>()) {
        let token = CancellationToken::new();

        // Cancel and verify
        token.cancel();
        prop_assert!(token.is_cancelled());

        // Reset and verify
        token.reset();
        prop_assert!(!token.is_cancelled());
    }

    /// Property: Multiple cancellations are idempotent
    ///
    /// Calling cancel() multiple times should have the same effect as calling it once.
    #[test]
    fn multiple_cancellations_are_idempotent(num_cancels in 1usize..10) {
        let token = CancellationToken::new();

        for _ in 0..num_cancels {
            token.cancel();
        }

        prop_assert!(token.is_cancelled());
    }
}
