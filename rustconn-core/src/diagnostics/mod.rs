//! Connection diagnostics: why a connection will not work, step by step.
//!
//! A run goes through Configuration, Required components, Credentials, Local
//! checks and Route checks, and ends in a verdict. It never stops at the first
//! failure, because the person wants everything that is wrong, and it never
//! changes anything: no connection, no `known_hosts`, no vault, no setting.
//! It does not read a password either; the credential step asks whether an
//! entry exists, not what it holds.
//!
//! - [`model`]: the data, with no finished sentences and no type for a secret.
//! - [`mod@env`]: what a run looks at on the system, as a trait, so classification
//!   is tested with a fake.
//! - [`classify`]: from what the system said to a status and a next step.
//! - [`runner`]: the five steps, cancel and time limits.
//! - [`sanitize`] and [`text`]: the report, safe to paste by default.
//! - [`system`]: the real environment, reads only.
//!
//! The route step stands on [`crate::testing`]: [`crate::testing::plan_probe`]
//! decides how the target is reached, and the `ssh -W` probe through jump hosts
//! is the one the connection test already runs.

pub mod classify;
pub mod env;
pub mod model;
pub mod runner;
pub mod sanitize;
pub mod system;
pub mod text;

pub use env::{DiagnosticsEnv, VaultState};
pub use model::{
    Check, CheckId, CheckStatus, DiagnosticsEvent, DiagnosticsReport, Finding, FindingCode,
    RecommendedAction, SkipReason, StepId, StepResult, aggregate,
};
pub use runner::{DiagnosticsOptions, DiagnosticsRequest, run};
pub use sanitize::Identity;
pub use system::SystemEnv;
pub use text::render;

#[cfg(test)]
mod tests;
