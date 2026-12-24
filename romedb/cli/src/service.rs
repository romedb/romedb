use romedb_service::{
    directory::DirectoryService,
    http::{serve, serve_directory, Token},
    DatabaseService, DEFAULT_REQUEST_TIMEOUT,
};
use std::{io::Write, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

pub fn run(args: Vec<String>) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h") {
        println!("Usage: romedb serve DATABASE [--port PORT] [--token-file PATH] [--create] [--timeout SECONDS]\n       romedb serve --directory DIRECTORY [--port PORT] [--token-file PATH] [--create] [--max-open N] [--timeout SECONDS]\n       romedb serve ... --daemon [--name NAME] | --remove-daemon | --check\nServe one MVCC database on 127.0.0.1 (default port 4321).\n--create exclusively creates a new MVCC file; ordinary startup never creates a file.\nExisting WAL files require explicit backup and migration before serving.\n--directory serves every DIRECTORY/ID.romedb file behind one token with RomeDB Cloud's\norganization routes; --create makes the directory if it is missing, and --max-open\n(default 32) bounds the databases kept open at once.\n--timeout is how long one request may wait and run (default 15, at most 600). Raise it to\nindex or scan a large table, and give the client the same timeoutMs.\nFiles stored through the file API are kept in DATABASE.files/, or DIRECTORY/ID.files/\nwith --directory.\nThe token is stored in a private file and is never printed.\n--daemon runs the server as a systemd service that starts with the computer, and\nreturns when it answers. Without root it is a service of your user. With root it runs\nas the owner of the database folder. Repeat it to change the port. --remove-daemon\nstops and removes the service and keeps the database. --name replaces the service\nname, which comes from the file name.\n--check starts everything once, prints the addresses and stops.\nCtrl-C or SIGTERM stops admission, finishes active requests and closes the database.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut path = None;
    let mut token_file = None;
    let mut create = false;
    let mut port = None;
    let mut directory = None;
    let mut max_open = None;
    let mut check = false;
    let mut daemon = None;
    let mut name = None;
    let mut timeout = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--create" if !create => create = true,
            "--check" if !check => check = true,
            "--daemon" if daemon.is_none() => daemon = Some(true),
            "--remove-daemon" if daemon.is_none() => daemon = Some(false),
            "--name" if name.is_none() => {
                name = Some(args.next().ok_or("--name requires a service name")?)
            }
            "--directory" if directory.is_none() => {
                directory = Some(PathBuf::from(
                    args.next().ok_or("--directory requires a path")?,
                ))
            }
            "--max-open" if max_open.is_none() => {
                let value = args
                    .next()
                    .ok_or("--max-open requires a number")?
                    .parse::<usize>()?;
                if !(1..=1024).contains(&value) {
                    return Err("--max-open must be between 1 and 1024".into());
                }
                max_open = Some(value);
            }
            "--timeout" if timeout.is_none() => {
                let value = args
                    .next()
                    .ok_or("--timeout requires a number of seconds")?
                    .parse::<u64>()?;
                if !(1..=600).contains(&value) {
                    return Err("--timeout must be between 1 and 600 seconds".into());
                }
                timeout = Some(Duration::from_secs(value));
            }
            "--port" if port.is_none() => {
                let value = args
                    .next()
                    .ok_or("--port requires a number")?
                    .parse::<u16>()?;
                if value == 0 {
                    return Err("port must be between 1 and 65535".into());
                }
                port = Some(value);
            }
            "--token-file" if token_file.is_none() => {
                token_file = Some(PathBuf::from(
                    args.next().ok_or("--token-file requires a path")?,
                ))
            }
            _ if arg.starts_with('-') => {
                return Err("unknown or repeated serve option; use romedb serve --help".into())
            }
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err("serve requires exactly one database path".into()),
        }
    }
    if name.is_some() && daemon.is_none() {
        return Err("--name applies to --daemon and --remove-daemon".into());
    }
    if let Some(install) = daemon {
        if check {
            return Err("--check does not go with --daemon or --remove-daemon".into());
        }
        return run_daemon(
            install, path, directory, token_file, create, port, max_open, timeout, name,
        );
    }
    let timeout = timeout.unwrap_or(DEFAULT_REQUEST_TIMEOUT);
    if let Some(directory) = directory {
        if path.is_some() {
            return Err("serve takes a database path or --directory, not both".into());
        }
        return run_directory(
            directory,
            token_file,
            create,
            port,
            max_open.unwrap_or(32),
            check,
            timeout,
        );
    }
    if max_open.is_some() {
        return Err("--max-open applies to --directory".into());
    }
    let requested = path.ok_or("serve requires a database path; use romedb serve --help")?;
    let parent = requested
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let path = parent.canonicalize()?.join(
        requested
            .file_name()
            .ok_or("database requires a file name")?,
    );
    if create && path.try_exists()? {
        return Err("--create requires a missing database file".into());
    }
    if !create && !path.is_file() {
        return Err("database is missing; use --create to create a new MVCC database".into());
    }
    let token_file = token_file.unwrap_or_else(|| {
        let mut name = path.as_os_str().to_os_string();
        name.push(".token");
        PathBuf::from(name)
    });
    let token_file = if token_file.is_absolute() {
        token_file
    } else {
        std::env::current_dir()?.join(token_file)
    };
    runtime()?.block_on(async {
        let stop = stop_request(check)?;
        let listener = listen(port.unwrap_or(4321)).await?;
        let address = listener.local_addr()?;
        let database = Arc::new(
            if create {
                DatabaseService::create(&path)?
            } else {
                DatabaseService::open(&path)?
            }
            .with_request_timeout(timeout),
        );
        let token = Token::load_or_create(&token_file)?;
        println!(
            "Database URL: http://{address}/v1/database\nToken file: {}",
            token_file.display()
        );
        std::io::stdout().flush()?;
        serve(listener, database, token, stop).await?;
        Ok::<_, Box<dyn std::error::Error>>(ExitCode::SUCCESS)
    })
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn run_daemon(
    install: bool,
    path: Option<PathBuf>,
    directory: Option<PathBuf>,
    token_file: Option<PathBuf>,
    create: bool,
    port: Option<u16>,
    max_open: Option<usize>,
    timeout: Option<Duration>,
    name: Option<String>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use crate::daemon::{self, Daemon};
    let (target, directory) = match (path, directory) {
        (Some(path), None) => (path, false),
        (None, Some(path)) => (path, true),
        _ => return Err("serve takes a database path or --directory".into()),
    };
    let target = std::path::absolute(target)?;
    // One database has one path in its unit, whichever link leads to it.
    let target = match (
        target.parent().map(|path| path.canonicalize()),
        target.file_name(),
    ) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => return Err("the folder that holds the database is missing".into()),
    };
    let daemon = Daemon {
        target,
        directory,
        create,
        port: port.unwrap_or(4321),
        token_file: token_file.map(std::path::absolute).transpose()?,
        max_open,
        timeout: timeout.unwrap_or(DEFAULT_REQUEST_TIMEOUT),
        name,
    };
    if install {
        daemon::install(&daemon)?;
    } else {
        daemon::remove(&daemon)?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
fn run_daemon(
    _install: bool,
    _path: Option<PathBuf>,
    _directory: Option<PathBuf>,
    _token_file: Option<PathBuf>,
    _create: bool,
    _port: Option<u16>,
    _max_open: Option<usize>,
    _timeout: Option<Duration>,
    _name: Option<String>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    Err("--daemon needs Linux with systemd".into())
}

fn run_directory(
    directory: PathBuf,
    token_file: Option<PathBuf>,
    create: bool,
    port: Option<u16>,
    max_open: usize,
    check: bool,
    timeout: Duration,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let directory = if directory.is_absolute() {
        directory
    } else {
        std::env::current_dir()?.join(directory)
    };
    let service = Arc::new(
        DirectoryService::open(&directory, create, max_open)?.with_request_timeout(timeout),
    );
    let directory = directory.canonicalize()?;
    let token_file = match token_file {
        Some(path) if path.is_absolute() => path,
        Some(path) => std::env::current_dir()?.join(path),
        None => directory.join("romedb.token"),
    };
    runtime()?.block_on(async {
        let stop = stop_request(check)?;
        let listener = listen(port.unwrap_or(4321)).await?;
        let address = listener.local_addr()?;
        let token = Token::load_or_create(&token_file)?;
        println!(
            "Organization URL: http://{address}/v1/organizations/{}\nToken file: {}",
            service.organization_id(),
            token_file.display()
        );
        std::io::stdout().flush()?;
        serve_directory(listener, service, token, stop).await?;
        Ok::<_, Box<dyn std::error::Error>>(ExitCode::SUCCESS)
    })
}

async fn listen(port: u16) -> Result<tokio::net::TcpListener, Box<dyn std::error::Error>> {
    match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await {
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            Err(format!("port {port} is in use; choose another with --port").into())
        }
        result => Ok(result?),
    }
}

/// Completes when the operating system asks the service to stop. The request is
/// registered here, before the service starts, so that none is lost. `--check` asks for
/// it at once.
#[cfg(unix)]
fn stop_request(at_once: bool) -> std::io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        if at_once {
            return;
        }
        tokio::select! { _ = interrupt.recv() => {}, _ = terminate.recv() => {} }
    })
}

/// Windows: Ctrl-C, Ctrl-Break, a closed console window, and the end of the session.
#[cfg(windows)]
fn stop_request(at_once: bool) -> std::io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
    let mut interrupt = ctrl_c()?;
    let mut pause = ctrl_break()?;
    let mut close = ctrl_close()?;
    let mut shutdown = ctrl_shutdown()?;
    Ok(async move {
        if at_once {
            return;
        }
        tokio::select! {
            _ = interrupt.recv() => {},
            _ = pause.recv() => {},
            _ = close.recv() => {},
            _ = shutdown.recv() => {},
        }
    })
}

/// The parser moves to a new 32 MiB stack when less than 16 MiB of its thread's stack is
/// left, and each move maps and unmaps that memory. With this size a request stays on its
/// thread. The system gives a thread only the part of its stack that it uses.
const THREAD_STACK_BYTES: usize = 24 * 1024 * 1024;

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(36)
        .thread_stack_size(THREAD_STACK_BYTES)
        .enable_all()
        .build()
}
