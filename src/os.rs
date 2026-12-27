//! Everything that differs between macOS and Windows.
use crate::data::home;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::{fs, io};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// The app that shows files.
pub const FILES: &str = if cfg!(windows) { "Explorer" } else { "Finder" };

/// Where Red keeps its own files.
pub fn data_dir() -> PathBuf {
    home().join(if cfg!(windows) { "AppData/Roaming/Red" } else { "Library/Application Support/Red" })
}

/// A tool that ships with Windows, by full path, so a file next to Red cannot stand in for it.
#[cfg(windows)]
fn system(tool: &str) -> Command {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    quiet(root.join("System32").join(tool))
}

/// Without this flag every command flashes a console window.
#[cfg(windows)]
fn quiet(program: PathBuf) -> Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Both systems ship bsdtar, which also reads and writes .zip files.
pub fn tar() -> Command {
    #[cfg(windows)]
    return system("tar.exe");
    #[cfg(not(windows))]
    Command::new("/usr/bin/tar")
}

/// The installed `claude`, ready for its arguments.
#[cfg(not(windows))]
pub fn claude() -> io::Result<Command> {
    // Apps opened from Finder get a bare PATH, so a login shell has to find `claude`.
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| s.ends_with("/bash") || s.ends_with("/zsh"))
        .unwrap_or_else(|| "/bin/zsh".into());
    let mut cmd = Command::new(shell);
    cmd.args(["-lc", "exec claude \"$@\" 2>&1", "red"]);
    Ok(cmd)
}

#[cfg(windows)]
pub fn claude() -> io::Result<Command> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Claude's own installer uses .local\bin, npm makes a .cmd file.
    let dirs = std::env::split_paths(&path).chain([home().join(".local").join("bin")]);
    dirs.flat_map(|d| [d.join("claude.exe"), d.join("claude.cmd")])
        .find(|p| p.is_file())
        .map(quiet)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Claude Code is not installed, or not on your PATH"))
}

/// Starts `claude`. What it prints and its errors come back as one stream.
#[cfg(not(windows))]
pub fn spawn(mut cmd: Command) -> io::Result<(Child, impl io::Read + Send + 'static)> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    Ok((child, stdout))
}

#[cfg(windows)]
pub fn spawn(mut cmd: Command) -> io::Result<(Child, impl io::Read + Send + 'static)> {
    let (output, into) = io::pipe()?;
    // `cmd` holds the write ends and is dropped here, so the stream ends when Claude does.
    let child = cmd.stdin(Stdio::piped()).stdout(into.try_clone()?).stderr(into).spawn()?;
    Ok((child, output))
}

/// Asks Claude to stop, as Ctrl-C does, or insists.
#[cfg(not(windows))]
pub fn stop(pid: u32, insist: bool) {
    let signal = if insist { "-TERM" } else { "-INT" };
    _ = Command::new("/bin/kill").args([signal, &pid.to_string()]).status();
}

// shortcut: always ends Claude at once, send it an interrupt message if half-written replies get lost
#[cfg(windows)]
pub fn stop(pid: u32, _insist: bool) {
    _ = system("taskkill.exe").args(["/T", "/F", "/PID", &pid.to_string()]).status();
}

/// Points at the item without opening it, so a folder that is an app does not start.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
        // Explorer only understands quotes around the path itself, and Windows paths cannot contain any.
        _ = Command::new(root.join("explorer.exe")).raw_arg(format!("/select,\"{}\"", path.display())).status();
    }
    #[cfg(not(windows))]
    {
        _ = Command::new("/usr/bin/open").arg("-R").arg(path).status();
    }
}

/// Lets the Red Sync extension, and no other, hand its list to this copy of Red.
pub fn connect_red_sync() -> io::Result<()> {
    let host = json!({
        "name": "local.red",
        "description": "Red",
        "path": std::env::current_exe()?,
        "type": "stdio",
        "allowed_origins": ["chrome-extension://halopgiafnhimcaapcnglmnicocpnfcl/"],
    });
    let dir = if cfg!(windows) {
        data_dir()
    } else {
        home().join("Library/Application Support/Google/Chrome/NativeMessagingHosts")
    };
    fs::create_dir_all(&dir)?;
    let file = dir.join("local.red.json");
    fs::write(&file, host.to_string())?;
    // On Windows, Chrome finds that file through the registry.
    #[cfg(windows)]
    system("reg.exe")
        .args(["add", r"HKCU\Software\Google\Chrome\NativeMessagingHosts\local.red", "/ve", "/t", "REG_SZ", "/f", "/d"])
        .arg(&file)
        .output()?;
    Ok(())
}
