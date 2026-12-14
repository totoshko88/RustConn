//! Small transfer helpers that do not belong to a single protocol.
//!
//! Currently the read-only TFTP server used to pull configuration dumps from
//! network devices over a serial console.

pub mod priv_bind;
pub mod tftp;
