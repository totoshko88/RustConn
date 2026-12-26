//! App Lock on the command line: no command reads the user's data before the
//! password the window asks for has been given.

use std::path::Path;

use secrecy::SecretString;

use crate::cli::Commands;
use crate::error::CliError;
use crate::util::create_config_manager;

/// Tries at the password before the command gives up.
const ATTEMPTS: u8 = 3;

/// Asks for the App Lock password when one is set and `command` needs it.
///
/// The question goes to the terminal itself, not to stdin and stdout, so a piped
/// `--password-stdin` or a redirected output is left alone. Nothing is
/// remembered: every run asks.
///
/// # Errors
///
/// Returns [`CliError::Locked`] when the password is wrong, when there is no
/// terminal to ask on, or when the lock cannot be read.
pub fn guard(config_path: Option<&Path>, command: &Commands) -> Result<(), CliError> {
    guard_with(config_path, command, || {
        rpassword::prompt_password("RustConn App Lock password: ")
    })
}

/// [`guard`] with the prompt passed in, so tests need no terminal.
fn guard_with(
    config_path: Option<&Path>,
    command: &Commands,
    mut ask: impl FnMut() -> std::io::Result<String>,
) -> Result<(), CliError> {
    // These read nothing of the user's. The GUI starts the TFTP helper as root,
    // with nobody there to answer.
    if matches!(
        command,
        Commands::Completions { .. } | Commands::ManPage | Commands::TftpBind { .. }
    ) {
        return Ok(());
    }
    let locked = |e: rustconn_core::error::ConfigError| CliError::Locked(e.to_string());
    let config = create_config_manager(config_path)?;
    let Some(lock) = config.load_app_lock().map_err(locked)? else {
        return Ok(());
    };
    for _ in 0..ATTEMPTS {
        let typed = ask().map(SecretString::from).map_err(|e| {
            CliError::Locked(format!("no terminal to ask for the password on: {e}"))
        })?;
        // Also opens encrypted files for the command that follows.
        if config.unlock_app(&lock, &typed).map_err(locked)? {
            return Ok(());
        }
        eprintln!("Incorrect password");
    }
    Err(CliError::Locked("incorrect password".to_string()))
}

#[cfg(test)]
mod tests {
    use rustconn_core::config::ConfigManager;

    use super::*;

    // Built by hand: clap's debug-build parser for this many commands does not fit
    // on a test thread's stack.
    const LIST: Commands = Commands::List {
        format: None,
        protocol: None,
        group: None,
        recursive: false,
        tag: None,
    };

    fn set_lock(dir: &tempfile::TempDir, encrypt: bool) {
        let password = SecretString::from("rightpass".to_string());
        ConfigManager::with_config_dir(dir.path().to_path_buf())
            .set_app_lock(&password, 0, true, encrypt)
            .unwrap();
    }

    fn locked_dir() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        set_lock(&dir, false);
        dir
    }

    fn run(dir: &tempfile::TempDir, command: &Commands, answers: &[&str]) -> (bool, usize) {
        let mut asked = 0;
        let result = guard_with(Some(dir.path()), command, || {
            asked += 1;
            answers
                .get(asked - 1)
                .map(|a| (*a).to_string())
                .ok_or_else(|| std::io::Error::other("no tty"))
        });
        assert!(matches!(result, Ok(()) | Err(CliError::Locked(_))));
        (result.is_ok(), asked)
    }

    #[test]
    fn only_the_right_password_lets_a_command_run() {
        let dir = locked_dir();
        assert_eq!(run(&dir, &LIST, &["rightpass"]), (true, 1));
        assert_eq!(run(&dir, &LIST, &["wrong", "rightpass"]), (true, 2));
        assert_eq!(run(&dir, &LIST, &["a", "b", "c", "rightpass"]), (false, 3));
        // No terminal: refused, not let through.
        assert_eq!(run(&dir, &LIST, &[]), (false, 1));
    }

    #[test]
    fn the_password_opens_encrypted_files_for_the_command() {
        let source = tempfile::TempDir::new().unwrap();
        set_lock(&source, true);
        // Setting the lock unlocked its directory in this process; a copy of the
        // files is what a new process finds.
        let dir = tempfile::TempDir::new().unwrap();
        for entry in std::fs::read_dir(source.path()).unwrap().flatten() {
            std::fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
        }
        let load = || {
            create_config_manager(Some(dir.path()))
                .unwrap()
                .load_connections()
        };
        assert!(load().is_err());
        assert_eq!(run(&dir, &LIST, &["a", "b", "c"]), (false, 3));
        assert!(load().is_err());
        assert_eq!(run(&dir, &LIST, &["rightpass"]), (true, 1));
        assert!(load().unwrap().is_empty());
    }

    #[test]
    fn commands_without_user_data_are_not_asked() {
        let dir = locked_dir();
        for command in [
            Commands::Completions {
                shell: clap_complete::Shell::Bash,
            },
            Commands::ManPage,
            Commands::TftpBind {
                socket: "/x".into(),
                addr: ([127, 0, 0, 1], 69).into(),
            },
        ] {
            assert_eq!(run(&dir, &command, &[]), (true, 0));
        }
    }

    #[test]
    fn no_lock_asks_nothing_and_a_damaged_one_stays_locked() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(run(&dir, &LIST, &[]), (true, 0));
        std::fs::write(dir.path().join("app_lock.toml"), "garbage").unwrap();
        assert_eq!(run(&dir, &LIST, &["rightpass"]), (false, 0));
    }
}
