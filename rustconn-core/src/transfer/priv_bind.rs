//! Opens a privileged UDP port on behalf of the unprivileged app.
//!
//! Port 69 is privileged on Linux, macOS and FreeBSD. Asking for elevation is
//! the user's call: the GUI runs `rustconn-cli tftp-bind` through `pkexec`
//! (Linux) or `osascript` (macOS), and that helper only binds the UDP socket and
//! passes the open descriptor back over a private Unix socket. The TFTP server
//! itself keeps running as the user, so root never reads the shared folder: a
//! root server would bypass file permissions and turn a symlink inside the
//! folder into "read any file" for any device that can reach the port.

use std::net::SocketAddr;

use thiserror::Error;

/// The only port the elevated helper will open: standard TFTP.
pub const TFTP_PORT: u16 = 69;

/// Why the privileged socket could not be obtained.
#[derive(Debug, Error)]
pub enum PrivBindError {
    /// The helper could not be started, or the handshake failed.
    #[error("privileged bind helper I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The user dismissed the administrator prompt, or no polkit agent answers.
    #[error("administrator rights were not granted")]
    Denied,
    /// The prompt was not answered in time.
    #[error("the administrator prompt did not answer in time")]
    Timeout,
    /// The helper exited without sending a socket.
    #[error("the privileged helper exited with {0}")]
    HelperExited(std::process::ExitStatus),
    /// The helper exited and said why on its error output.
    #[error("the privileged helper failed: {0}")]
    HelperFailed(String),
    /// The helper sent no file descriptor.
    #[error("the privileged helper sent no socket")]
    NoFd,
    /// The descriptor is not a UDP socket.
    #[error("the privileged helper sent something that is not a UDP socket")]
    WrongType,
    /// The descriptor is bound to an address other than the one requested.
    #[error("the privileged helper bound {0}, not {1}")]
    WrongAddr(SocketAddr, SocketAddr),
    /// The helper only opens the TFTP port.
    #[error("only the TFTP port (69) can be opened this way, not {0}")]
    PortNotAllowed(u16),
    /// Elevation is not available on this platform or build.
    #[error("opening a privileged port is not supported here")]
    Unavailable,
    /// The helper could be swapped by a non-root user before it runs as root.
    #[error("the rustconn-cli helper is not a root-owned system file")]
    HelperUntrusted,
    /// `rustconn-cli` is not installed beside the app.
    #[error("the rustconn-cli helper was not found next to the app")]
    HelperMissing,
}

#[cfg(unix)]
mod unix {
    use std::io::ErrorKind;
    use std::mem::MaybeUninit;
    use std::net::{SocketAddr, UdpSocket};
    use std::os::fd::{AsFd, OwnedFd};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    use std::process::Command;
    use std::process::{Child, ExitStatus};
    use std::time::{Duration, Instant};

    use rustix::net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, SocketType, recvmsg, sendmsg, sockopt,
    };

    use super::{PrivBindError, TFTP_PORT};

    /// rustix returns its own `Errno`; the rest of this module speaks
    /// `std::io::Error`.
    impl From<rustix::io::Errno> for PrivBindError {
        fn from(error: rustix::io::Errno) -> Self {
            Self::Io(error.into())
        }
    }

    /// Time the user has to answer the administrator prompt.
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
    /// Time to wait for the descriptor once the helper has connected.
    const READ_TIMEOUT: Duration = Duration::from_secs(5);
    /// Poll interval while waiting for the helper to connect.
    const POLL: Duration = Duration::from_millis(20);

    /// Binds `addr` through the elevated helper and returns the open socket.
    ///
    /// # Errors
    /// Returns [`PrivBindError::Denied`] when the rights are not granted,
    /// [`PrivBindError::Timeout`] when the prompt is not answered, and an I/O
    /// or validation variant when no valid socket arrives.
    pub fn request_bound_socket(addr: SocketAddr) -> Result<UdpSocket, PrivBindError> {
        request_with(addr, HANDSHAKE_TIMEOUT, launch_helper)
    }

    /// Checks, without prompting or binding anything, that the helper can be
    /// run: it is installed and, on Linux, root-owned. Lets the app refuse
    /// before it stops a server that is already running.
    ///
    /// # Errors
    /// Returns [`PrivBindError::HelperMissing`] or
    /// [`PrivBindError::HelperUntrusted`] when the helper cannot be used.
    pub fn check_helper() -> Result<(), PrivBindError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        helper_path()?;
        Ok(())
    }

    /// Helper side: binds `addr` and sends the socket to the waiting app.
    ///
    /// # Errors
    /// Returns [`PrivBindError::PortNotAllowed`] unless `addr` is the TFTP port,
    /// and an I/O or handshake error if the socket cannot be bound or sent.
    pub fn serve_bind_request(socket_path: &Path, addr: SocketAddr) -> Result<(), PrivBindError> {
        if addr.port() != TFTP_PORT {
            return Err(PrivBindError::PortNotAllowed(addr.port()));
        }
        let socket = UdpSocket::bind(addr)?;
        send_bound_socket(socket_path, &socket)
    }

    /// Runs `launch`, waits for the socket it should send back, and validates it.
    fn request_with(
        addr: SocketAddr,
        timeout: Duration,
        launch: impl FnOnce(&Path, SocketAddr) -> Result<Child, PrivBindError>,
    ) -> Result<UdpSocket, PrivBindError> {
        let dir = tempfile::Builder::new()
            .prefix("rustconn-tftp-")
            // Only this user (and root, which connects) may reach the socket.
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(socket_base_dir())?;
        let path = dir.path().join("sock");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let mut child = launch(&path, addr)?;
        let deadline = Instant::now() + timeout;
        loop {
            match listener.accept() {
                Ok((stream, _)) => return take_socket(&mut child, &stream, addr),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => {
                    reap(&mut child);
                    return Err(error.into());
                }
            }
            if let Some(status) = child.try_wait()? {
                return after_exit(&listener, &mut child, status, addr);
            }
            if Instant::now() >= deadline {
                abandon(child);
                return Err(PrivBindError::Timeout);
            }
            std::thread::sleep(POLL);
        }
    }

    /// The helper has exited and was not accepted yet. It sends the descriptor
    /// and exits at once, so it may have connected between the accept and the
    /// exit check: look once more before reading the exit as a failure.
    fn after_exit(
        listener: &UnixListener,
        child: &mut Child,
        status: ExitStatus,
        addr: SocketAddr,
    ) -> Result<UdpSocket, PrivBindError> {
        if let Ok((stream, _)) = listener.accept() {
            return take_socket(child, &stream, addr);
        }
        Err(match classify_exit(status) {
            PrivBindError::HelperExited(status) => helper_failure(child, status),
            other => other,
        })
    }

    /// Reads the descriptor from the helper's connection and validates it.
    fn take_socket(
        child: &mut Child,
        stream: &UnixStream,
        addr: SocketAddr,
    ) -> Result<UdpSocket, PrivBindError> {
        reap(child);
        stream.set_nonblocking(false)?;
        // The helper sends and exits at once, so its end is often already closed
        // here. macOS then refuses `SO_RCVTIMEO` with EINVAL. The timeout only
        // guards a silent peer, and a closed one never blocks the read: the
        // queued descriptor or EOF returns immediately. Best effort.
        if let Err(error) = stream.set_read_timeout(Some(READ_TIMEOUT)) {
            tracing::debug!(%error, "could not set the read timeout on the helper socket");
        }
        receive_fd(stream, addr)
    }

    /// The helper's job is done once the descriptor is here; stop waiting on it.
    fn reap(child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    /// The helper's first line on stderr (for example "Address already in
    /// use"), which is what the user needs after authenticating for nothing.
    fn helper_failure(child: &mut Child, status: ExitStatus) -> PrivBindError {
        use std::io::Read;

        let mut text = String::new();
        if let Some(stderr) = child.stderr.take() {
            // The helper has exited, so this ends at EOF; the cap is a guard.
            let _ = stderr.take(4096).read_to_string(&mut text);
        }
        match text.lines().map(str::trim).find(|line| !line.is_empty()) {
            Some(line) => PrivBindError::HelperFailed(line.to_owned()),
            None => PrivBindError::HelperExited(status),
        }
    }

    /// Gives up on a helper whose prompt nobody answered.
    ///
    /// Once pkexec has authenticated the helper runs as root and an unprivileged
    /// `kill` fails with `EPERM`, so a plain `wait` would block this worker until
    /// the user answers. Reap it on a detached thread instead; a late approval
    /// then finds the handshake socket gone and the helper exits.
    fn abandon(mut child: Child) {
        let _ = child.kill();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    /// Directory for the handshake socket. macOS `$TMPDIR` is too long for
    /// `sun_path`, so macOS falls back to `/tmp` as the SSH ControlMaster paths
    /// do; `XDG_RUNTIME_DIR` is user-private and short on Linux.
    fn socket_base_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
        {
            return dir;
        }
        if cfg!(target_os = "macos") {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        }
    }

    /// Reads one descriptor and refuses anything but a UDP socket bound to
    /// `expected`; the app trusts only what it can verify.
    fn receive_fd(stream: &UnixStream, expected: SocketAddr) -> Result<UdpSocket, PrivBindError> {
        let mut buf = [0u8; 1];
        let mut iov = [std::io::IoSliceMut::new(&mut buf)];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut cmsg = RecvAncillaryBuffer::new(&mut space);
        // CMSG_CLOEXEC is Linux-only; the fcntl below covers every platform.
        recvmsg(stream, &mut iov, &mut cmsg, recv_flags()).map_err(recv_error)?;

        let mut received: Option<OwnedFd> = None;
        for message in cmsg.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                for fd in fds {
                    if received.is_none() {
                        received = Some(fd);
                    }
                    // Anything extra is dropped here and closed.
                }
            }
        }
        let fd = received.ok_or(PrivBindError::NoFd)?;
        // Without this every child RustConn spawns later (ssh, shells, viewers)
        // would inherit UDP 69 and keep the port busy after Stop Server.
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
        let socket = UdpSocket::from(fd);
        if sockopt::socket_type(&socket)? != SocketType::DGRAM {
            return Err(PrivBindError::WrongType);
        }
        let bound = socket.local_addr()?;
        if bound != expected {
            return Err(PrivBindError::WrongAddr(bound, expected));
        }
        Ok(socket)
    }

    #[cfg(target_os = "linux")]
    fn recv_flags() -> RecvFlags {
        RecvFlags::CMSG_CLOEXEC
    }

    #[cfg(not(target_os = "linux"))]
    fn recv_flags() -> RecvFlags {
        RecvFlags::empty()
    }

    fn recv_error(error: rustix::io::Errno) -> PrivBindError {
        let error = std::io::Error::from(error);
        if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
            PrivBindError::Timeout
        } else {
            PrivBindError::Io(error)
        }
    }

    /// Sends the socket's descriptor to the app listening on `socket_path`.
    fn send_bound_socket(socket_path: &Path, socket: &impl AsFd) -> Result<(), PrivBindError> {
        let stream = UnixStream::connect(socket_path)?;
        let payload = b"F";
        let iov = [std::io::IoSlice::new(payload)];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut cmsg = SendAncillaryBuffer::new(&mut space);
        let fds = [socket.as_fd()];
        if !cmsg.push(SendAncillaryMessage::ScmRights(&fds)) {
            return Err(PrivBindError::Io(std::io::Error::other(
                "ancillary message buffer is too small",
            )));
        }
        sendmsg(&stream, &iov, &mut cmsg, SendFlags::empty())?;
        Ok(())
    }

    /// The CLI installed beside the GUI, never resolved through `PATH`.
    ///
    /// ponytail: on macOS the app bundle is user-writable, so a standard user
    /// could swap this binary before an administrator authenticates. Someone
    /// who already holds the administrator password needs no such trick; if the
    /// helper ever gains more than "bind UDP 69", move it behind SMAppService
    /// (macOS) instead of a bundle path.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn helper_path() -> Result<PathBuf, PrivBindError> {
        let helper = helper_beside(&std::env::current_exe()?)?;
        // pkexec must run the file that was checked, not a symlink that can be
        // repointed after the check.
        #[cfg(target_os = "linux")]
        let helper = require_root_owned(&helper)?;
        Ok(helper)
    }

    /// Whether a file with this owner and mode cannot be replaced by a
    /// non-root user: owned by root and not writable by group or others.
    #[cfg(any(target_os = "linux", test))]
    fn root_only_writable(uid: u32, mode: u32) -> bool {
        uid == 0 && mode & 0o022 == 0
    }

    /// Whether a directory on the way to the helper can be trusted: owned by
    /// root and either closed to group and others, or sticky, where nobody can
    /// rename or remove an entry that root owns (`/tmp` style).
    #[cfg(any(target_os = "linux", test))]
    fn root_only_replaceable_dir(uid: u32, mode: u32) -> bool {
        uid == 0 && (mode & 0o022 == 0 || mode & 0o1000 != 0)
    }

    /// pkexec asks the user to authenticate and then runs this file as root. A
    /// helper in a user-writable place (`~/.local/bin`, `target/debug`) could be
    /// swapped by any process of that user in between, so only run one that
    /// root owns, with no group or world write bit, in a chain of directories
    /// up to `/` that root owns and that nobody else can rename within.
    /// shortcut: the check is a Linux-only snapshot, not a descriptor-pinned
    /// exec. Move to a polkit action bound to a fixed path if more than a UDP
    /// bind is ever done as root.
    #[cfg(target_os = "linux")]
    fn require_root_owned(helper: &Path) -> Result<PathBuf, PrivBindError> {
        use std::os::unix::fs::MetadataExt;

        let helper = std::fs::canonicalize(helper)?;
        let meta = std::fs::metadata(&helper)?;
        if !root_only_writable(meta.uid(), meta.mode()) {
            return Err(PrivBindError::HelperUntrusted);
        }
        // The path is canonical, so every ancestor is a real directory.
        for dir in helper.ancestors().skip(1) {
            let meta = std::fs::metadata(dir)?;
            if !root_only_replaceable_dir(meta.uid(), meta.mode()) {
                return Err(PrivBindError::HelperUntrusted);
            }
        }
        Ok(helper)
    }

    /// A missing helper is its own failure: `pkexec` would exit 127 for it too,
    /// and that is indistinguishable from a refused prompt.
    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    fn helper_beside(exe: &Path) -> Result<PathBuf, PrivBindError> {
        let helper = exe.with_file_name("rustconn-cli");
        if helper.is_file() {
            Ok(helper)
        } else {
            Err(PrivBindError::HelperMissing)
        }
    }

    #[cfg(target_os = "linux")]
    fn launch_helper(socket_path: &Path, addr: SocketAddr) -> Result<Child, PrivBindError> {
        // A fixed path first: a manipulated PATH must not decide what runs as
        // root. NixOS and similar have no /usr/bin/pkexec, so PATH is only the
        // fallback and can at worst start pkexec itself.
        let pkexec = if Path::new("/usr/bin/pkexec").is_file() {
            "/usr/bin/pkexec"
        } else {
            "pkexec"
        };
        let mut command = Command::new(pkexec);
        command
            .arg("--disable-internal-agent")
            .arg(helper_path()?)
            .arg("tftp-bind")
            .arg("--socket")
            .arg(socket_path)
            .arg("--addr")
            .arg(addr.to_string());
        spawn_helper(command)
    }

    #[cfg(target_os = "macos")]
    fn launch_helper(socket_path: &Path, addr: SocketAddr) -> Result<Child, PrivBindError> {
        use crate::shell_escape::escape_path;

        let helper = helper_path()?;
        let command = format!(
            "{} tftp-bind --socket {} --addr {}",
            escape_path(&helper.to_string_lossy()),
            escape_path(&socket_path.to_string_lossy()),
            escape_path(&addr.to_string()),
        );
        let script = format!(
            "do shell script \"{}\" with administrator privileges",
            applescript_string(&command)
        );
        let mut command = Command::new("/usr/bin/osascript");
        command.arg("-e").arg(script);
        spawn_helper(command)
    }

    /// A missing `pkexec`/`osascript` means this system has no prompt to offer,
    /// not that the launch failed for a reason worth showing as I/O.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn spawn_helper(mut command: Command) -> Result<Child, PrivBindError> {
        command.stderr(std::process::Stdio::piped());
        command.spawn().map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                PrivBindError::Unavailable
            } else {
                PrivBindError::Io(error)
            }
        })
    }

    /// `escape_path` quotes for a shell; an AppleScript string also needs its
    /// backslashes and double quotes escaped.
    #[cfg(target_os = "macos")]
    fn applescript_string(text: &str) -> String {
        text.replace('\\', "\\\\").replace('"', "\\\"")
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn launch_helper(_socket_path: &Path, _addr: SocketAddr) -> Result<Child, PrivBindError> {
        Err(PrivBindError::Unavailable)
    }

    #[cfg(target_os = "linux")]
    fn classify_exit(status: ExitStatus) -> PrivBindError {
        // pkexec: 126 is a dismissed prompt, 127 is "not authorized" or no
        // authentication agent.
        match status.code() {
            Some(126 | 127) => PrivBindError::Denied,
            _ => PrivBindError::HelperExited(status),
        }
    }

    #[cfg(target_os = "macos")]
    fn classify_exit(status: ExitStatus) -> PrivBindError {
        // osascript exits non-zero both for "User canceled." and real failures;
        // the app can only act on "the rights were not granted".
        if status.success() {
            PrivBindError::HelperExited(status)
        } else {
            PrivBindError::Denied
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn classify_exit(status: ExitStatus) -> PrivBindError {
        PrivBindError::HelperExited(status)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn handshake() -> (tempfile::TempDir, PathBuf, UnixListener) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("sock");
            let listener = UnixListener::bind(&path).unwrap();
            (dir, path, listener)
        }

        #[test]
        fn a_missing_helper_is_not_reported_as_denied_rights() {
            assert!(matches!(
                helper_beside(Path::new("/nonexistent/rustconn")),
                Err(PrivBindError::HelperMissing)
            ));
        }

        #[test]
        fn only_root_owned_files_nobody_else_can_write_are_trusted() {
            assert!(root_only_writable(0, 0o100_755));
            assert!(!root_only_writable(1000, 0o100_755));
            assert!(!root_only_writable(0, 0o100_775));
            assert!(!root_only_writable(0, 0o100_757));
        }

        #[test]
        fn a_directory_is_trusted_when_root_owns_it_and_nobody_can_rename_within() {
            assert!(root_only_replaceable_dir(0, 0o040_755));
            assert!(root_only_replaceable_dir(0, 0o041_777));
            assert!(!root_only_replaceable_dir(0, 0o040_777));
            assert!(!root_only_replaceable_dir(0, 0o040_775));
            assert!(!root_only_replaceable_dir(1000, 0o040_755));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_helper_in_a_user_owned_subtree_is_refused() {
            use std::os::unix::fs::MetadataExt;

            // Everything a test creates belongs to the test user, so the
            // helper or its first ancestor fails the check.
            let dir = tempfile::tempdir().unwrap();
            let sub = dir.path().join("bin");
            std::fs::create_dir(&sub).unwrap();
            let helper = sub.join("rustconn-cli");
            std::fs::write(&helper, b"").unwrap();
            if std::fs::metadata(&helper).unwrap().uid() != 0 {
                assert!(matches!(
                    require_root_owned(&helper),
                    Err(PrivBindError::HelperUntrusted)
                ));
            }
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_helper_in_a_user_owned_directory_is_refused() {
            use std::os::unix::fs::MetadataExt;

            let dir = tempfile::tempdir().unwrap();
            let helper = dir.path().join("rustconn-cli");
            std::fs::write(&helper, b"").unwrap();
            // Root owns nothing a test creates, unless the suite runs as root.
            if std::fs::metadata(&helper).unwrap().uid() != 0 {
                assert!(matches!(
                    require_root_owned(&helper),
                    Err(PrivBindError::HelperUntrusted)
                ));
            }
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_symlinked_helper_is_replaced_by_its_checked_target() {
            let dir = tempfile::tempdir().unwrap();
            let link = dir.path().join("rustconn-cli");
            std::os::unix::fs::symlink("/bin/sh", &link).unwrap();
            let target = std::fs::canonicalize("/bin/sh").unwrap();
            // Only a system whose /bin/sh is root-owned in a root-owned
            // directory passes the check; then pkexec must get the target.
            if let Ok(checked) = require_root_owned(&link) {
                assert_eq!(checked, target);
                assert!(!checked.starts_with(dir.path()));
            }
        }

        #[test]
        fn passes_a_bound_udp_socket_back() {
            let (_dir, path, listener) = handshake();
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let expected = socket.local_addr().unwrap();
            let helper = std::thread::spawn(move || {
                send_bound_socket(&path, &socket).unwrap();
            });
            let (stream, _) = listener.accept().unwrap();
            let received = receive_fd(&stream, expected).unwrap();
            assert_eq!(received.local_addr().unwrap(), expected);
            let flags = rustix::io::fcntl_getfd(&received).unwrap();
            assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
            helper.join().unwrap();
        }

        #[test]
        fn refuses_a_descriptor_that_is_not_udp() {
            let (_dir, path, listener) = handshake();
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let helper = std::thread::spawn(move || {
                send_bound_socket(&path, &tcp).unwrap();
            });
            let (stream, _) = listener.accept().unwrap();
            assert!(matches!(
                receive_fd(&stream, "127.0.0.1:1".parse().unwrap()),
                Err(PrivBindError::WrongType)
            ));
            helper.join().unwrap();
        }

        #[test]
        fn refuses_a_socket_bound_elsewhere() {
            let (_dir, path, listener) = handshake();
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let helper = std::thread::spawn(move || {
                send_bound_socket(&path, &socket).unwrap();
            });
            let (stream, _) = listener.accept().unwrap();
            let expected: SocketAddr = "127.0.0.1:0".parse().unwrap();
            assert!(matches!(
                receive_fd(&stream, expected),
                Err(PrivBindError::WrongAddr(_, asked)) if asked == expected
            ));
            helper.join().unwrap();
        }

        #[test]
        fn the_helper_only_opens_the_tftp_port() {
            let dir = tempfile::tempdir().unwrap();
            let error =
                serve_bind_request(&dir.path().join("sock"), "127.0.0.1:6969".parse().unwrap())
                    .unwrap_err();
            assert!(matches!(error, PrivBindError::PortNotAllowed(6969)));
        }

        #[test]
        fn a_silent_helper_times_out() {
            let error = request_with(
                "127.0.0.1:0".parse().unwrap(),
                Duration::from_millis(100),
                |_, _| Ok(Command::new("sleep").arg("5").spawn().unwrap()),
            )
            .unwrap_err();
            assert!(matches!(error, PrivBindError::Timeout));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn pkexec_codes_126_and_127_mean_denied_and_others_a_failure() {
            use std::os::unix::process::ExitStatusExt;

            for code in [126, 127] {
                assert!(
                    matches!(
                        classify_exit(ExitStatus::from_raw(code << 8)),
                        PrivBindError::Denied
                    ),
                    "exit {code}"
                );
            }
            for code in [1, 2, 3, 125] {
                assert!(
                    matches!(
                        classify_exit(ExitStatus::from_raw(code << 8)),
                        PrivBindError::HelperExited(_)
                    ),
                    "exit {code}"
                );
            }
            // Killed by a signal: no exit code at all.
            assert!(matches!(
                classify_exit(ExitStatus::from_raw(9)),
                PrivBindError::HelperExited(_)
            ));
        }

        /// Runs `script` as a helper that has already exited, as `after_exit` sees it.
        fn failure_of(script: &str) -> PrivBindError {
            let mut child = Command::new("sh")
                .args(["-c", script])
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let status = child.wait().unwrap();
            helper_failure(&mut child, status)
        }

        #[test]
        fn helper_stderr_maps_to_a_failure_or_a_bare_exit() {
            // (script, expected first line; None = nothing usable on stderr)
            let cases: [(&str, Option<&str>); 4] = [
                ("exit 3", None),
                ("echo >&2; echo '  ' >&2; exit 3", None),
                (
                    "echo >&2; echo '  no socket  ' >&2; echo later >&2; exit 3",
                    Some("no socket"),
                ),
                ("echo boom >&2; exit 3", Some("boom")),
            ];
            for (script, expected) in cases {
                match (failure_of(script), expected) {
                    (PrivBindError::HelperFailed(line), Some(want)) => assert_eq!(line, want),
                    (PrivBindError::HelperExited(_), None) => {}
                    (other, _) => panic!("{script:?}: unexpected {other:?}"),
                }
            }
        }

        #[test]
        fn helper_stderr_is_read_up_to_4096_bytes() {
            // One 5000-byte line: only the first 4096 bytes are read.
            let PrivBindError::HelperFailed(line) =
                failure_of("head -c 5000 /dev/zero | tr '\\0' x >&2; exit 3")
            else {
                panic!("expected HelperFailed");
            };
            assert_eq!(line.len(), 4096);
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_failing_helper_reports_its_first_error_line() {
            let error = request_with(
                "127.0.0.1:0".parse().unwrap(),
                Duration::from_secs(5),
                |_, _| {
                    Ok(Command::new("sh")
                        .args(["-c", "echo 'Address already in use' >&2; exit 3"])
                        .stderr(std::process::Stdio::piped())
                        .spawn()
                        .unwrap())
                },
            )
            .unwrap_err();
            assert!(matches!(
                error,
                PrivBindError::HelperFailed(ref line) if line == "Address already in use"
            ));
        }

        /// What macOS reports today: osascript exits 1 both for "User
        /// canceled." (-128) and for a helper that ran and failed, and every
        /// non-zero exit, a signal included, reads as rights not granted. So a
        /// helper error such as "Address already in use" never reaches
        /// `helper_failure` there (listed for the maintainer, not changed).
        #[cfg(target_os = "macos")]
        #[test]
        fn every_failed_osascript_exit_reads_as_denied() {
            use std::os::unix::process::ExitStatusExt;
            for raw in [1 << 8, 2 << 8, 126 << 8, 127 << 8, 9] {
                assert!(
                    matches!(
                        classify_exit(ExitStatus::from_raw(raw)),
                        PrivBindError::Denied
                    ),
                    "raw status {raw}"
                );
            }
            assert!(matches!(
                classify_exit(ExitStatus::from_raw(0)),
                PrivBindError::HelperExited(_)
            ));
        }

        /// The shell command goes inside an AppleScript string literal:
        /// backslashes first, then double quotes, so an escaped quote is not
        /// escaped twice.
        #[cfg(target_os = "macos")]
        #[test]
        fn the_helper_command_is_escaped_for_applescript() {
            assert_eq!(applescript_string("plain"), "plain");
            assert_eq!(applescript_string(r#"a"b"#), r#"a\"b"#);
            assert_eq!(applescript_string(r"a\b"), r"a\\b");
            assert_eq!(applescript_string(r#"\""#), r#"\\\""#);
            assert_eq!(
                applescript_string("'/Applications/Rust Conn.app/x' tftp-bind"),
                "'/Applications/Rust Conn.app/x' tftp-bind"
            );
        }

        #[test]
        fn a_descriptor_queued_before_the_exit_check_is_not_lost() {
            let (_dir, path, listener) = handshake();
            listener.set_nonblocking(true).unwrap();
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let expected = socket.local_addr().unwrap();
            // The helper connected, sent and exited; the loop saw no connection
            // yet but sees the exit.
            send_bound_socket(&path, &socket).unwrap();
            let mut child = Command::new("true").spawn().unwrap();
            let status = child.wait().unwrap();
            let received = after_exit(&listener, &mut child, status, expected).unwrap();
            assert_eq!(received.local_addr().unwrap(), expected);
        }

        #[test]
        fn a_sent_socket_ends_the_wait() {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let expected = socket.local_addr().unwrap();
            let received = request_with(expected, Duration::from_secs(5), move |path, _| {
                let path = path.to_path_buf();
                std::thread::spawn(move || send_bound_socket(&path, &socket).unwrap());
                Ok(Command::new("sleep").arg("5").spawn().unwrap())
            })
            .unwrap();
            assert_eq!(received.local_addr().unwrap(), expected);
        }
    }
}

#[cfg(unix)]
pub use unix::{check_helper, request_bound_socket, serve_bind_request};

#[cfg(not(unix))]
pub fn check_helper() -> Result<(), PrivBindError> {
    Ok(())
}

#[cfg(not(unix))]
pub fn request_bound_socket(_addr: SocketAddr) -> Result<std::net::UdpSocket, PrivBindError> {
    Err(PrivBindError::Unavailable)
}

#[cfg(not(unix))]
pub fn serve_bind_request(
    _socket_path: &std::path::Path,
    _addr: SocketAddr,
) -> Result<(), PrivBindError> {
    Err(PrivBindError::Unavailable)
}
