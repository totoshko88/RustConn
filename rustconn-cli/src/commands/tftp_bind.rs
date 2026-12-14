//! Hidden helper the GUI launches with administrator rights.
//!
//! It only binds the UDP socket and sends the descriptor back over the Unix
//! socket the GUI created; the TFTP server itself stays unprivileged.

use std::net::SocketAddr;
use std::path::Path;

use rustconn_core::transfer::priv_bind;

use crate::error::CliError;

/// Binds `addr` and hands the socket to the process listening on `socket`.
pub(super) fn cmd_tftp_bind(socket: &Path, addr: SocketAddr) -> Result<(), CliError> {
    priv_bind::serve_bind_request(socket, addr)
        .map_err(|error| CliError::TftpBind(error.to_string()))
}
