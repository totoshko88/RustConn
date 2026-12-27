//! Import engine for migrating connections from other tools.
//!
//! This module provides functionality to import connections from various sources:
//! - SSH config files (~/.ssh/config)
//! - Asbru-CM configuration
//! - Remmina connection files
//! - Ansible inventory files
//! - Royal TS rJSON files
//! - MobaXterm session files
//! - Virt-viewer (.vv) files (SPICE/VNC from libvirt, Proxmox VE)
//! - Libvirt domain XML files (VNC/SPICE/RDP from QEMU/KVM, GNOME Boxes)
//!
//! For large imports (more than 10 connections), use `BatchImporter` for
//! efficient batch processing with progress reporting and cancellation support.
//!
//! After importing, use `ImportNormalizer` to ensure consistency:
//! - Deduplicate groups with identical names
//! - Validate SSH key paths
//! - Normalize ports and auth methods
//! - Add import metadata tags
//!
//! # Import Preview and Merge Strategies
//!
//! Use `ImportPreview` to show users what will be imported before applying:
//!
//! ```ignore
//! let result = importer.import_from_path(&path)?;
//! let preview = ImportPreview::from_result(
//!     &result,
//!     &existing_connections,
//!     &existing_groups,
//!     MergeStrategy::SkipExisting,
//!     "source_id",
//!     "path",
//! );
//!
//! // Show preview to user, let them modify actions...
//!
//! let (to_create, to_update, groups) = preview.apply();
//! ```

mod ansible;
mod asbru;
pub mod batch;
mod csv_import;
mod libvirt;
mod libvirt_daemon;
mod mobaxterm;
mod mremoteng;
mod normalize;
mod preview;
mod putty;
mod rdm;
mod rdp_file;
mod remmina;
mod royalts;
mod securecrt;
mod ssh_config;
mod traits;
mod update;
mod validation;
mod vv;

pub use ansible::AnsibleInventoryImporter;
pub use asbru::AsbruImporter;
pub use batch::{
    BATCH_IMPORT_THRESHOLD, BatchCancelHandle, BatchImportResult, BatchImporter,
    DEFAULT_IMPORT_BATCH_SIZE,
};
pub use csv_import::{CsvColumnMapping, CsvImporter, CsvParseOptions};
pub use libvirt::LibvirtXmlImporter;
pub use libvirt_daemon::LibvirtDaemonImporter;
pub use mobaxterm::MobaXtermImporter;
pub use mremoteng::MRemoteNgImporter;
pub use normalize::{
    ImportNormalizer, NormalizeOptions, is_valid_hostname, looks_like_hostname, parse_host_port,
    sanitize_imported_value,
};
pub use preview::{
    DuplicateAction, ImportPreview, MergeStrategy, PreviewConnection, PreviewGroup, PreviewKind,
};
pub use putty::PuttyImporter;
pub use rdm::RdmImporter;
pub use rdp_file::{OpenedRdpFile, RdpFileImporter};
pub use remmina::RemminaImporter;
pub use royalts::RoyalTsImporter;
pub use securecrt::SecureCrtImporter;
pub use ssh_config::SshConfigImporter;
pub use traits::{
    ImportResult, ImportSource, ImportStatistics, ImportWarning, SkippedEntry, SkippedField,
    SkippedFieldReason,
};
pub use update::{ConnectionUpdate, FieldChange, NotUpdated};
pub use vv::VirtViewerImporter;
