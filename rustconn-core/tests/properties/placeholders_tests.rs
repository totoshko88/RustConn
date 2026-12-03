//! Property tests for `{}` placeholder filling.
//!
//! Arguments come from outside: names in imported files, regex patterns, macro
//! commands such as `find … -exec rm {} \;`. Whatever they contain, each one
//! must land in its own placeholder, in order and unchanged.

use proptest::prelude::*;
use rustconn_core::placeholders::fill;

/// Text built from braces and ordinary characters, so `{}`, `{` and `}` occur
/// often.
fn arb_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just("{}"),
            Just("{"),
            Just("}"),
            Just("a"),
            Just(" "),
            Just("“"),
            Just("é")
        ],
        0..6,
    )
    .prop_map(|pieces| pieces.concat())
}

/// Literal template text between two placeholders: anything but `{}`.
fn arb_literal() -> impl Strategy<Value = String> {
    arb_text().prop_filter("a literal holds no placeholder", |s| !s.contains("{}"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The result is the template's literal text with each placeholder replaced
    /// by its argument, in order. Surplus arguments are dropped and placeholders
    /// with no argument stay `{}`.
    #[test]
    fn every_argument_fills_its_own_placeholder(
        literals in proptest::collection::vec(arb_literal(), 1..5),
        args in proptest::collection::vec(arb_text(), 0..6),
    ) {
        let template = literals.join("{}");
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();

        let mut expected = literals[0].clone();
        for (index, literal) in literals.iter().enumerate().skip(1) {
            expected.push_str(args.get(index - 1).map_or("{}", String::as_str));
            expected.push_str(literal);
        }

        prop_assert_eq!(fill(&template, &refs), expected);
    }
}
