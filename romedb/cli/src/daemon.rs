//! `romedb serve … --daemon`: the same server as a systemd service.
//!
//! A normal user gets a user service. Root gets a system service that runs as the owner
//! of the database folder, never as root.
use romedb_service::DEFAULT_REQUEST_TIMEOUT;
use std::{
    ffi::OsStr,
    net::{Ipv4Addr, TcpStream},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// What one service serves, with absolute paths.
pub struct Daemon {
    pub target: PathBuf,
    pub directory: bool,
    pub create: bool,
    pub port: u16,
    pub token_file: Option<PathBuf>,
    pub max_open: Option<usize>,
    pub timeout: Duration,
    pub name: Option<String>,
}

/// The first line of a unit file that this command wrote, followed by the served path.
const MARK: &str = "# Written by romedb serve --daemon for ";

struct Systemd {
    root: bool,
}

impl Systemd {
    fn find() -> Result<Self> {
        if !Path::new("/run/systemd/system").is_dir() {
            return Err("--daemon needs systemd, which does not run on this system".into());
        }
        // SAFETY: geteuid takes no arguments and cannot fail.
        let root = unsafe { libc::geteuid() } == 0;
        Ok(Self { root })
    }

    fn folder(&self) -> Result<PathBuf> {
        if self.root {
            return Ok("/etc/systemd/system".into());
        }
        let config = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(path) if Path::new(&path).is_absolute() => PathBuf::from(path),
            _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".config"),
        };
        Ok(config.join("systemd/user"))
    }

    fn command(&self) -> Command {
        let mut command = Command::new("systemctl");
        if !self.root {
            command.arg("--user");
        }
        command
    }

    fn run<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<()> {
        let output = self.command().args(args).output()?;
        if output.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&output.stderr);
        Err(format!("systemctl failed: {}", text.trim()).into())
    }

    fn is_active(&self, unit: &str) -> bool {
        self.command()
            .args(["is-active", "--quiet", unit])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// `systemctl --user` or `systemctl`, as the user types it.
    fn shown(&self, program: &str) -> String {
        match (self.root, program) {
            (true, program) => format!("sudo {program}"),
            (false, program) => format!("{program} --user"),
        }
    }
}

pub fn install(daemon: &Daemon) -> Result<()> {
    let systemd = Systemd::find()?;
    let service = service_name(daemon)?;
    let unit = format!("{service}.service");
    let file = systemd.folder()?.join(&unit);
    let previous = read_unit(&file, &daemon.target)?;
    let owner = if systemd.root {
        Some(service_owner(&daemon.target)?)
    } else {
        None
    };
    let executable = std::env::current_exe()?.canonicalize()?;
    let text = unit_text(daemon, &executable, owner)?;

    // The running service owns the port and the file that the check below opens.
    let was_active = previous.is_some() && systemd.is_active(&unit);
    if was_active {
        systemd.run(&["stop", &unit])?;
    }
    if let Err(error) = check(daemon, &executable, owner) {
        if was_active {
            systemd.run(&["start", &unit])?;
        }
        return Err(error);
    }

    std::fs::create_dir_all(file.parent().ok_or("the unit file has no folder")?)?;
    std::fs::write(&file, text)?;
    let started = systemd
        .run(&["daemon-reload"])
        .and_then(|()| systemd.run(&["reset-failed", &unit]).or(Ok(())))
        .and_then(|()| systemd.run(&["enable", &unit]))
        .and_then(|()| systemd.run(&["restart", &unit]))
        .and_then(|()| wait_until_ready(&systemd, &unit, daemon.port));
    if let Err(error) = started {
        // Leave the system as it was: the earlier service, or none.
        match previous {
            Some(text) => {
                std::fs::write(&file, text)?;
                systemd.run(&["daemon-reload"])?;
                if was_active {
                    systemd.run(&["restart", &unit])?;
                }
            }
            None => uninstall(&systemd, &unit, &file)?,
        }
        return Err(error);
    }

    println!("Service: {service}, running now and after every restart of this computer");
    if !systemd.root && !keep_running_without_login() {
        println!(
            "It stops when you log out. To keep it running, enter this once:\n  sudo loginctl enable-linger \"$USER\""
        );
    }
    println!(
        "\nStatus:  {} status {service}\nLog:     {} -u {service} -f\nRemove:  {}romedb serve {}{} --remove-daemon{}",
        systemd.shown("systemctl"),
        systemd.shown("journalctl"),
        if systemd.root { "sudo " } else { "" },
        if daemon.directory { "--directory " } else { "" },
        shell_word(&daemon.target)?,
        daemon
            .name
            .as_ref()
            .map(|name| format!(" --name {name}"))
            .unwrap_or_default(),
    );
    Ok(())
}

pub fn remove(daemon: &Daemon) -> Result<()> {
    let systemd = Systemd::find()?;
    let service = service_name(daemon)?;
    let unit = format!("{service}.service");
    let file = systemd.folder()?.join(&unit);
    if read_unit(&file, &daemon.target)?.is_none() {
        return Err(format!("there is no service {service} for this database").into());
    }
    uninstall(&systemd, &unit, &file)?;
    println!("Removed the service {service}. The database and its token file are still there.");
    Ok(())
}

fn uninstall(systemd: &Systemd, unit: &str, file: &Path) -> Result<()> {
    systemd.run(&["disable", "--now", unit])?;
    std::fs::remove_file(file)?;
    systemd.run(&["daemon-reload"])
}

/// The text of the unit, if there is one. A unit of someone else, or for another
/// database, is never replaced.
fn read_unit(file: &Path, target: &Path) -> Result<Option<String>> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let served = text.lines().next().and_then(|line| line.strip_prefix(MARK));
    if served == Some(text_of(target)?) {
        return Ok(Some(text));
    }
    Err(format!(
        "{} belongs to something else. Choose another name with --name",
        file.display()
    )
    .into())
}

fn service_name(daemon: &Daemon) -> Result<String> {
    if let Some(name) = &daemon.name {
        let valid = !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !valid {
            return Err("--name takes up to 64 letters, digits, - and _".into());
        }
        return Ok(format!("romedb-{name}"));
    }
    let stem = if daemon.directory {
        daemon.target.file_name()
    } else {
        daemon.target.file_stem()
    };
    let name: String = stem
        .ok_or("the service needs a name; use --name")?
        .to_string_lossy()
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    Ok(format!("romedb-{name}"))
}

/// The account that owns the folder of the database, which must be able to write there.
fn service_owner(target: &Path) -> Result<(u32, u32)> {
    let folder = target
        .ancestors()
        .find(|path| path.is_dir())
        .ok_or("the database has no folder")?;
    let metadata = folder.metadata()?;
    if metadata.uid() == 0 {
        return Err(format!(
            "{} belongs to root, and the service must not run as root. Give the database a folder of its own that belongs to the account of your app:\n  sudo install -d -o ACCOUNT /var/lib/romedb",
            folder.display()
        )
        .into());
    }
    Ok((metadata.uid(), metadata.gid()))
}

/// Starts the server once without serving, as the account of the service. This makes the
/// missing files, finds a port in use, and prints the address and the token file.
fn check(daemon: &Daemon, executable: &Path, owner: Option<(u32, u32)>) -> Result<()> {
    let mut command = Command::new(executable);
    command
        .arg("serve")
        .args(serve_args(daemon)?)
        .arg("--check");
    if daemon.create {
        command.arg("--create");
    }
    if let Some((uid, gid)) = owner {
        command.gid(gid).uid(uid).current_dir("/");
    }
    if command.status()?.success() {
        return Ok(());
    }
    Err("the server cannot start, so no service was installed".into())
}

fn serve_args(daemon: &Daemon) -> Result<Vec<String>> {
    let mut args = Vec::new();
    if daemon.directory {
        args.push("--directory".to_owned());
    }
    args.push(text_of(&daemon.target)?.to_owned());
    args.extend(["--port".to_owned(), daemon.port.to_string()]);
    if let Some(path) = &daemon.token_file {
        args.extend(["--token-file".to_owned(), text_of(path)?.to_owned()]);
    }
    if let Some(count) = daemon.max_open {
        args.extend(["--max-open".to_owned(), count.to_string()]);
    }
    if daemon.timeout != DEFAULT_REQUEST_TIMEOUT {
        args.extend(["--timeout".to_owned(), daemon.timeout.as_secs().to_string()]);
    }
    Ok(args)
}

fn unit_text(daemon: &Daemon, executable: &Path, owner: Option<(u32, u32)>) -> Result<String> {
    let target = text_of(&daemon.target)?;
    let mut start = quote(text_of(executable)?);
    start.push_str(" serve");
    for arg in serve_args(daemon)? {
        start.push(' ');
        // systemd replaces $NAME in the arguments, though not in the program.
        start.push_str(&quote(&arg).replace('$', "$$"));
    }
    let account = match owner {
        Some((uid, gid)) => format!("User={uid}\nGroup={gid}\nProtectSystem=full\n"),
        None => String::new(),
    };
    let wanted_by = if owner.is_some() {
        "multi-user.target"
    } else {
        "default.target"
    };
    Ok(format!(
        "{MARK}{target}\n[Unit]\nDescription=RomeDB {}\n\n[Service]\nExecStart={start}\n{account}NoNewPrivileges=true\nRestart=on-failure\nRestartSec=2\nTimeoutStopSec={}\n\n[Install]\nWantedBy={wanted_by}\n",
        target.replace('%', "%%"),
        daemon.timeout.as_secs() + 45,
    ))
}

fn quote(text: &str) -> String {
    let text = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{text}\"")
}

/// A path that fits on one line of a unit file.
fn text_of(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or_else(|| "a service needs paths in UTF-8 without control characters".into())
}

fn shell_word(path: &Path) -> Result<String> {
    let text = text_of(path)?;
    let plain = text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-+@".contains(&b));
    Ok(if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    })
}

fn wait_until_ready(systemd: &Systemd, unit: &str, port: u16) -> Result<()> {
    let address = (Ipv4Addr::LOCALHOST, port).into();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let connected = TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok();
        if connected && systemd.is_active(unit) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut journal = Command::new("journalctl");
    if !systemd.root {
        journal.arg("--user");
    }
    let log = journal
        .args(["-u", unit, "-n", "10", "--no-pager", "-o", "cat"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default();
    Err(format!("the service did not start. Its log ends with:\n{log}").into())
}

/// User services stop at logout unless lingering is on. Turning it on for oneself often
/// needs no password; where it does, the user gets the command.
fn keep_running_without_login() -> bool {
    // SAFETY: geteuid takes no arguments and cannot fail.
    let user = unsafe { libc::geteuid() }.to_string();
    let lingers = Command::new("loginctl")
        .args(["show-user", &user, "--property=Linger", "--value"])
        .output()
        .is_ok_and(|output| output.stdout.trim_ascii() == b"yes");
    if lingers {
        return true;
    }
    Command::new("loginctl")
        .args(["--no-ask-password", "enable-linger"])
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daemon(target: &str) -> Daemon {
        Daemon {
            target: target.into(),
            directory: false,
            create: false,
            port: 4321,
            token_file: None,
            max_open: None,
            timeout: DEFAULT_REQUEST_TIMEOUT,
            name: None,
        }
    }

    #[test]
    fn unit_quotes_paths_for_systemd() {
        let text = unit_text(
            &daemon("/srv/my \"app\"/100% $HOME.romedb"),
            Path::new("/opt/romedb"),
            None,
        )
        .unwrap();
        assert!(text.contains(
            "ExecStart=\"/opt/romedb\" serve \"/srv/my \\\"app\\\"/100%% $$HOME.romedb\" \"--port\" \"4321\"\n"
        ));
        assert!(text.contains("WantedBy=default.target"));
        assert!(!text.contains("User="));
        assert!(unit_text(&daemon("/srv/a\nUser=root"), Path::new("/opt/romedb"), None).is_err());
    }

    #[test]
    fn a_longer_request_timeout_is_kept_and_a_stop_waits_for_it() {
        let mut daemon = daemon("/srv/a.romedb");
        let unit = |daemon: &Daemon| unit_text(daemon, Path::new("/opt/romedb"), None).unwrap();
        assert!(unit(&daemon).contains("TimeoutStopSec=60\n"));
        assert!(!unit(&daemon).contains("--timeout"));
        daemon.timeout = Duration::from_secs(600);
        assert!(unit(&daemon).contains("\"--port\" \"4321\" \"--timeout\" \"600\"\n"));
        assert!(unit(&daemon).contains("TimeoutStopSec=645\n"));
    }

    #[test]
    fn system_service_runs_as_the_folder_owner() {
        let text = unit_text(
            &daemon("/srv/a.romedb"),
            Path::new("/opt/romedb"),
            Some((1000, 100)),
        )
        .unwrap();
        assert!(text.contains("User=1000\nGroup=100\n"));
        assert!(text.contains("WantedBy=multi-user.target"));
        assert!(service_owner(Path::new("/etc/app.romedb")).is_err());
    }

    #[test]
    fn names_come_from_the_file_or_the_option() {
        let mut daemon = daemon("/srv/my app.v2.romedb");
        assert_eq!(service_name(&daemon).unwrap(), "romedb-my-app-v2");
        daemon.name = Some("shop".into());
        assert_eq!(service_name(&daemon).unwrap(), "romedb-shop");
        daemon.name = Some("../shop".into());
        assert!(service_name(&daemon).is_err());
    }

    #[test]
    fn a_unit_for_another_database_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("romedb-a.service");
        assert!(read_unit(&file, Path::new("/srv/a.romedb"))
            .unwrap()
            .is_none());
        let text = unit_text(&daemon("/srv/a.romedb"), Path::new("/opt/romedb"), None).unwrap();
        std::fs::write(&file, &text).unwrap();
        assert_eq!(
            read_unit(&file, Path::new("/srv/a.romedb")).unwrap(),
            Some(text)
        );
        assert!(read_unit(&file, Path::new("/home/a.romedb")).is_err());
        std::fs::write(&file, "[Unit]\n").unwrap();
        assert!(read_unit(&file, Path::new("/srv/a.romedb")).is_err());
    }
}
