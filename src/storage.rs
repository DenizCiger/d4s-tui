use crate::models::{Credentials, SavedAccount};
#[cfg(not(test))]
use directories::BaseDirs;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[cfg(test)]
use std::cell::RefCell;
#[cfg(test)]
use std::sync::OnceLock;

const SECRET_SERVICE: &str = "d4s-ratatui";
const CONFIG_DIR_OVERRIDE: &str = "D4S_CONFIG_DIR";

#[cfg(test)]
thread_local! {
    static TEST_CONFIG_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[cfg(test)]
static DEFAULT_TEST_CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootstrapData {
    pub saved_account: Option<SavedAccount>,
    pub saved_password: Option<String>,
    pub secure_storage_notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretStorageDiagnostic {
    pub available: bool,
    pub message: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
struct SecretFileData {
    #[serde(default)]
    entries: HashMap<String, String>,
}

pub fn config_dir() -> Result<PathBuf, StorageError> {
    if let Some(path) = std::env::var_os(CONFIG_DIR_OVERRIDE) {
        return Ok(PathBuf::from(path));
    }

    #[cfg(test)]
    if let Some(path) = TEST_CONFIG_DIR.with(|slot| slot.borrow().clone()) {
        return Ok(path);
    }

    #[cfg(test)]
    return Ok(DEFAULT_TEST_CONFIG_DIR
        .get_or_init(|| {
            std::env::temp_dir().join(format!("d4s-ratatui-tests-{}", std::process::id()))
        })
        .clone());

    #[cfg(not(test))]
    let base_dirs = BaseDirs::new()
        .ok_or_else(|| StorageError::Message("Failed to determine home directory".to_owned()))?;
    #[cfg(not(test))]
    return Ok(base_dirs.home_dir().join(".config").join("d4s-ratatui"));
}

fn config_file() -> Result<PathBuf, StorageError> {
    Ok(config_dir()?.join("config.json"))
}

fn secret_file() -> Result<PathBuf, StorageError> {
    Ok(config_dir()?.join("secrets.json"))
}

fn account_key(saved: &SavedAccount) -> String {
    saved.username.clone()
}

pub fn load_saved_account() -> Option<SavedAccount> {
    let raw = fs::read_to_string(config_file().ok()?).ok()?;
    let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    Some(SavedAccount {
        username: parsed.get("username")?.as_str()?.to_owned(),
    })
}

pub fn save_saved_account(saved: &SavedAccount) -> Result<(), StorageError> {
    fs::create_dir_all(config_dir()?)?;
    let payload = json!({ "username": saved.username });
    fs::write(config_file()?, serde_json::to_vec_pretty(&payload)?)?;
    Ok(())
}

pub fn save_credentials(credentials: &Credentials) -> Result<(), StorageError> {
    save_saved_account(&credentials.saved_account())?;
    save_password(&credentials.saved_account(), &credentials.password)
}

pub fn clear_saved_account() -> Result<(), StorageError> {
    if let Ok(path) = config_file() {
        fs::write(path, b"{}")?;
    }
    Ok(())
}

fn command_exists(command: &str) -> bool {
    let checker = if cfg!(windows) { "where" } else { "which" };
    Command::new(checker)
        .arg(command)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn windows_shell_command() -> Result<String, StorageError> {
    for candidate in ["powershell.exe", "powershell", "pwsh.exe", "pwsh"] {
        if command_exists(candidate) {
            return Ok(candidate.to_owned());
        }
    }
    Err(StorageError::Message(
        "No PowerShell executable found".to_owned(),
    ))
}

fn run_command(command: &str, args: &[&str], input: Option<&str>) -> Result<String, StorageError> {
    let mut process = Command::new(command);
    process.args(args);
    if input.is_some() {
        process.stdin(Stdio::piped());
    }
    process.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = process.spawn()?;
    if let Some(input) = input {
        use std::io::Write;
        if let Some(stdin) = child.stdin.as_mut() {
            stdin.write_all(input.as_bytes())?;
        }
    }

    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(StorageError::Message(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn run_powershell(script: &str, envs: &[(&str, &str)]) -> Result<String, StorageError> {
    let shell = windows_shell_command()?;
    let mut command = Command::new(shell);
    command
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(script);
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(StorageError::Message(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn read_windows_secret_file() -> SecretFileData {
    let path = match secret_file() {
        Ok(path) => path,
        Err(_) => return SecretFileData::default(),
    };
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => SecretFileData::default(),
    }
}

fn write_windows_secret_file(data: &SecretFileData) -> Result<(), StorageError> {
    fs::create_dir_all(config_dir()?)?;
    fs::write(secret_file()?, serde_json::to_vec_pretty(data)?)?;
    Ok(())
}

fn encrypt_dpapi(plaintext: &str) -> Result<String, StorageError> {
    run_powershell(
        "Add-Type -AssemblyName System.Security;$bytes=[System.Text.Encoding]::UTF8.GetBytes($env:D4S_SECRET);$enc=[System.Security.Cryptography.ProtectedData]::Protect($bytes,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser);[Convert]::ToBase64String($enc)",
        &[("D4S_SECRET", plaintext)],
    )
}

fn decrypt_dpapi(ciphertext_b64: &str) -> Result<String, StorageError> {
    run_powershell(
        "Add-Type -AssemblyName System.Security;$bytes=[Convert]::FromBase64String($env:D4S_SECRET_B64);$dec=[System.Security.Cryptography.ProtectedData]::Unprotect($bytes,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser);[System.Text.Encoding]::UTF8.GetString($dec)",
        &[("D4S_SECRET_B64", ciphertext_b64)],
    )
}

pub fn get_secure_storage_diagnostic() -> SecretStorageDiagnostic {
    if cfg!(target_os = "macos") {
        if !command_exists("security") {
            return SecretStorageDiagnostic {
                available: false,
                message: "macOS Keychain CLI not found; saved password login is unavailable."
                    .to_owned(),
            };
        }
        return SecretStorageDiagnostic {
            available: true,
            message: String::new(),
        };
    }

    if cfg!(target_os = "linux") {
        if !command_exists("secret-tool") {
            return SecretStorageDiagnostic {
                available: false,
                message: "Install 'secret-tool' (libsecret) to enable saved password login."
                    .to_owned(),
            };
        }
        return SecretStorageDiagnostic {
            available: true,
            message: String::new(),
        };
    }

    if cfg!(windows) {
        if windows_shell_command().is_err() {
            return SecretStorageDiagnostic {
                available: false,
                message: "PowerShell is required for saved password login.".to_owned(),
            };
        }
        if run_powershell("Add-Type -AssemblyName System.Security; 'ok'", &[]).is_err() {
            return SecretStorageDiagnostic {
                available: false,
                message: "Windows secure storage initialization failed.".to_owned(),
            };
        }
        return SecretStorageDiagnostic {
            available: true,
            message: String::new(),
        };
    }

    SecretStorageDiagnostic {
        available: false,
        message: format!(
            "Secure password storage is not supported on platform '{}'.",
            std::env::consts::OS
        ),
    }
}

pub fn save_password(saved: &SavedAccount, password: &str) -> Result<(), StorageError> {
    let account_key = account_key(saved);

    if cfg!(test) {
        let mut store = read_windows_secret_file();
        store.entries.insert(account_key, password.to_owned());
        return write_windows_secret_file(&store);
    }

    if cfg!(target_os = "macos") {
        run_command(
            "security",
            &[
                "add-generic-password",
                "-a",
                &account_key,
                "-s",
                SECRET_SERVICE,
                "-w",
                password,
                "-U",
            ],
            None,
        )?;
        return Ok(());
    }

    if cfg!(target_os = "linux") {
        run_command(
            "secret-tool",
            &[
                "store",
                "--label",
                SECRET_SERVICE,
                "service",
                SECRET_SERVICE,
                "account",
                &account_key,
            ],
            Some(password),
        )?;
        return Ok(());
    }

    if cfg!(windows) {
        let encrypted = encrypt_dpapi(password)?;
        let mut store = read_windows_secret_file();
        store.entries.insert(account_key, encrypted);
        write_windows_secret_file(&store)?;
        return Ok(());
    }

    Err(StorageError::Message(format!(
        "Unsupported platform '{}' for secure password storage",
        std::env::consts::OS
    )))
}

pub fn load_password(saved: &SavedAccount) -> Result<Option<String>, StorageError> {
    let account_key = account_key(saved);

    if cfg!(test) {
        let store = read_windows_secret_file();
        return Ok(store.entries.get(&account_key).cloned());
    }

    if cfg!(target_os = "macos") {
        return run_command(
            "security",
            &[
                "find-generic-password",
                "-a",
                &account_key,
                "-s",
                SECRET_SERVICE,
                "-w",
            ],
            None,
        )
        .map(Some)
        .or(Ok(None));
    }

    if cfg!(target_os = "linux") {
        return run_command(
            "secret-tool",
            &["lookup", "service", SECRET_SERVICE, "account", &account_key],
            None,
        )
        .map(Some)
        .or(Ok(None));
    }

    if cfg!(windows) {
        let store = read_windows_secret_file();
        let encrypted = match store.entries.get(&account_key) {
            Some(value) => value,
            None => return Ok(None),
        };
        return decrypt_dpapi(encrypted).map(Some).or(Ok(None));
    }

    Ok(None)
}

pub fn clear_password(saved: &SavedAccount) -> Result<(), StorageError> {
    let account_key = account_key(saved);

    if cfg!(test) {
        let mut store = read_windows_secret_file();
        store.entries.remove(&account_key);
        return write_windows_secret_file(&store);
    }

    if cfg!(target_os = "macos") {
        let _ = run_command(
            "security",
            &[
                "delete-generic-password",
                "-a",
                &account_key,
                "-s",
                SECRET_SERVICE,
            ],
            None,
        );
        return Ok(());
    }

    if cfg!(target_os = "linux") {
        let _ = run_command(
            "secret-tool",
            &["clear", "service", SECRET_SERVICE, "account", &account_key],
            None,
        );
        return Ok(());
    }

    if cfg!(windows) {
        let mut store = read_windows_secret_file();
        store.entries.remove(&account_key);
        write_windows_secret_file(&store)?;
    }

    Ok(())
}

pub fn build_bootstrap_data() -> BootstrapData {
    let diagnostic = get_secure_storage_diagnostic();
    let saved_account = load_saved_account();
    let saved_password = saved_account
        .as_ref()
        .and_then(|saved| load_password(saved).ok().flatten());
    BootstrapData {
        saved_account,
        saved_password,
        secure_storage_notice: if diagnostic.available {
            String::new()
        } else {
            diagnostic.message
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use tempfile::tempdir;

    static TEST_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

    struct TestDirGuard;

    impl Drop for TestDirGuard {
        fn drop(&mut self) {
            TEST_CONFIG_DIR.with(|slot| *slot.borrow_mut() = None);
        }
    }

    fn with_temp_config_dir<T>(f: impl FnOnce() -> T) -> T {
        let _guard = TEST_MUTEX
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let temp = tempdir().unwrap();
        let _dir_guard = TestDirGuard;
        TEST_CONFIG_DIR.with(|slot| *slot.borrow_mut() = Some(temp.path().to_path_buf()));
        f()
    }

    #[test]
    fn saves_and_loads_account() {
        with_temp_config_dir(|| {
            let saved = SavedAccount {
                username: "reader".to_owned(),
            };
            save_saved_account(&saved).unwrap();
            assert_eq!(load_saved_account(), Some(saved));
        });
    }

    #[test]
    fn saves_and_clears_password() {
        with_temp_config_dir(|| {
            let saved = SavedAccount {
                username: "reader".to_owned(),
            };
            save_password(&saved, "secret").unwrap();
            assert_eq!(load_password(&saved).unwrap().as_deref(), Some("secret"));
            clear_password(&saved).unwrap();
            assert_eq!(load_password(&saved).unwrap(), None);
        });
    }

    #[test]
    fn bootstrap_combines_saved_account_and_password() {
        with_temp_config_dir(|| {
            let credentials = Credentials {
                username: "reader".to_owned(),
                password: "secret".to_owned(),
            };
            save_credentials(&credentials).unwrap();

            let bootstrap = build_bootstrap_data();
            assert_eq!(bootstrap.saved_account, Some(credentials.saved_account()));
            assert_eq!(bootstrap.saved_password.as_deref(), Some("secret"));
        });
    }

    #[test]
    fn bootstrap_handles_missing_password() {
        with_temp_config_dir(|| {
            let saved = SavedAccount {
                username: "reader-no-password".to_owned(),
            };
            save_saved_account(&saved).unwrap();

            let bootstrap = build_bootstrap_data();
            assert_eq!(bootstrap.saved_account, Some(saved));
            assert_eq!(bootstrap.saved_password, None);
        });
    }

    #[test]
    fn default_test_config_dir_is_not_real_home_config() {
        let path = config_dir().unwrap();
        assert!(path.starts_with(std::env::temp_dir()));
        assert!(
            !path.ends_with(PathBuf::from(".config").join("d4s-ratatui")),
            "test config dir should not resolve to the real home config path"
        );
    }
}
