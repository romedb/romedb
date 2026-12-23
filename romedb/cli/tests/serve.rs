use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(path: &std::path::Path, port: u16, create: bool) -> (Server, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_romedb"));
    command
        .arg("serve")
        .arg(path)
        .arg("--port")
        .arg(port.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if create {
        command.arg("--create");
    }
    stoppable(&mut command);
    let mut server = Server(command.spawn().unwrap());
    let mut stdout = BufReader::new(server.0.stdout.take().unwrap());
    let mut url = String::new();
    stdout.read_line(&mut url).unwrap();
    assert!(url.starts_with("Database URL: "), "service failed to start");
    let mut token_line = String::new();
    stdout.read_line(&mut token_line).unwrap();
    let token = std::fs::read_to_string(token_line.trim().strip_prefix("Token file: ").unwrap())
        .unwrap()
        .trim()
        .to_owned();
    assert!(!url.contains(&token));
    assert!(!token_line.contains(&token));
    (server, token)
}

fn stop(server: &mut Server) {
    request_stop(&server.0);
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
        assert!(Instant::now() < deadline, "service did not shut down");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
fn stoppable(_command: &mut Command) {}

#[cfg(unix)]
fn request_stop(server: &Child) {
    assert!(Command::new("kill")
        .arg("-TERM")
        .arg(server.id().to_string())
        .status()
        .unwrap()
        .success());
}

/// Windows sends Ctrl-Break to a process group, so the service gets a group of its own.
#[cfg(windows)]
fn stoppable(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
}

#[cfg(windows)]
fn request_stop(server: &Child) {
    extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    }
    const CTRL_BREAK_EVENT: u32 = 1;
    assert_ne!(
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, server.id()) },
        0,
        "{}",
        std::io::Error::last_os_error()
    );
}

#[test]
fn cli_service_replays_after_restart_and_refuses_a_second_file_owner() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("app.romedb");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (mut server, token) = start(&path, port, true);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/v1/database");
    let body = json!({"requestId":"setup","afterSequence":0,"statements":[{"sql":"CREATE TABLE items (id INTEGER PRIMARY KEY)"},{"sql":"INSERT INTO items VALUES(1)"}]}).to_string();
    let reply = client
        .post(format!("{url}/query"))
        .bearer_auth(&token)
        .header("content-type", "application/json")
        .body(body.clone())
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert!(
        serde_json::from_str::<Value>(&reply).unwrap()["error"].is_null(),
        "{reply}"
    );
    let mut competitor = Command::new(env!("CARGO_BIN_EXE_romedb-cli"))
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    competitor
        .stdin
        .take()
        .unwrap()
        .write_all(b"SELECT 1;\n")
        .unwrap();
    assert!(!competitor.wait_with_output().unwrap().status.success());
    stop(&mut server);
    drop(server);
    let (mut server, restarted_token) = start(&path, port, false);
    assert_eq!(token, restarted_token);
    let replay = client
        .post(format!("{url}/query"))
        .bearer_auth(&token)
        .header("content-type", "application/json")
        .body(body)
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert_eq!(reply, replay);
    stop(&mut server);
}

#[test]
fn public_alias_preserves_embedded_commands_and_creation_is_explicit() {
    for binary in [
        env!("CARGO_BIN_EXE_romedb"),
        env!("CARGO_BIN_EXE_romedb-cli"),
    ] {
        let help = Command::new(binary)
            .args(["serve", "--help"])
            .output()
            .unwrap();
        assert!(help.status.success());
        let mut child = Command::new(binary)
            .arg(":memory:")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"SELECT 1;\n")
            .unwrap();
        assert!(child.wait_with_output().unwrap().status.success());
    }
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing.romedb");
    assert!(!Command::new(env!("CARGO_BIN_EXE_romedb"))
        .arg("serve")
        .arg(&missing)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!missing.exists());
}

#[test]
fn acknowledged_http_writes_and_receipts_survive_sigkill() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("crash.romedb");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (mut server, token) = start(&path, port, true);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/v1/database");
    let setup = json!({"requestId":"setup","afterSequence":0,"statements":[
        {"sql":"CREATE TABLE docs;"},
        {"sql":"CREATE UNIQUE INDEX docs_n ON docs(n)"},
        {"sql":"CREATE SEARCH INDEX docs_text ON docs(title) USING FULLTEXT"},
        {"sql":"CREATE SEARCH INDEX docs_vector ON docs(v) USING VECTOR WITH (dimensions=2,metric='l2')"},
        {"sql":"CREATE SEARCH INDEX docs_spatial ON docs(location) USING SPATIAL"},
        {"sql":"INSERT INTO docs {id:docs:a,n:1,title:'beforeterm',v:vector32('[1,0]'),location:geo::point(0,0)}"}
    ]}).to_string();
    let send = |body: &str| {
        client
            .post(format!("{url}/query"))
            .bearer_auth(&token)
            .header("content-type", "application/json")
            .body(body.to_owned())
            .send()
            .unwrap()
            .text()
            .unwrap()
    };
    let reply: Value = serde_json::from_str(&send(&setup)).unwrap();
    assert!(reply["error"].is_null(), "{reply}");
    let body = json!({"requestId":"acknowledged","afterSequence":1,"statements":[
        {"sql":"UPDATE docs SET n=2,title='afterterm',v=vector32('[0,1]'),location=geo::point(10,0) WHERE id=docs:a"}
    ]}).to_string();
    let acknowledged = send(&body);
    let reply: Value = serde_json::from_str(&acknowledged).unwrap();
    assert!(reply["error"].is_null(), "{reply}");
    assert_eq!(reply["sequence"], 2);
    server.0.kill().unwrap();
    let killed = server.0.wait().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(killed.signal(), Some(9));
    }
    assert!(!killed.success());
    drop(server);
    {
        let database = romedb::Database::open_mvcc(path.to_str().unwrap()).unwrap();
        let connection = database.connect().unwrap();
        assert_eq!(connection.service_catalog().unwrap().sequence, 2);
        assert_eq!(
            connection
                .service_receipt("acknowledged")
                .unwrap()
                .unwrap()
                .response,
            acknowledged
        );
        for sql in [
            "SELECT id FROM docs WHERE n=2",
            "SELECT id FROM search::text('docs_text','afterterm',10)",
            "SELECT id FROM search::vector('docs_vector',vector32('[0,1]'),1)",
            "SELECT id FROM search::near('docs_spatial',geo::point(10,0),1)",
        ] {
            assert_eq!(
                connection
                    .execute(sql, &romedb::Parameters::new())
                    .unwrap()
                    .rows
                    .len(),
                1,
                "{sql}"
            );
        }
        let integrity = connection
            .check_collection_integrity("docs", Default::default())
            .unwrap();
        assert_eq!((integrity.documents, integrity.index_entries), (1, 4));
    }
    let (mut server, restarted_token) = start(&path, port, false);
    assert_eq!(token, restarted_token);
    assert_eq!(send(&body), acknowledged);
    stop(&mut server);
}

#[test]
fn cli_serves_a_directory_with_one_token_and_refuses_a_second_directory_owner() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("sites");
    let romedb = env!("CARGO_BIN_EXE_romedb");
    for (args, message) in [
        (
            vec!["--directory", "sites"],
            "database directory is missing",
        ),
        (
            vec!["--directory", "sites", "--max-open", "0"],
            "--max-open must be between 1 and 1024",
        ),
        (
            vec!["app.romedb", "--max-open", "4"],
            "--max-open applies to --directory",
        ),
        (vec!["app.romedb", "--directory", "sites"], "not both"),
        (
            vec!["app.romedb", "--timeout", "0"],
            "--timeout must be between 1 and 600 seconds",
        ),
        (
            vec!["app.romedb", "--timeout", "601"],
            "--timeout must be between 1 and 600 seconds",
        ),
    ] {
        let output = Command::new(romedb)
            .arg("serve")
            .args(args)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut command = Command::new(romedb);
    command
        .args(["serve", "--directory"])
        .arg(&directory)
        .args(["--create", "--max-open", "2", "--timeout", "45"])
        .args(["--port", &port.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    stoppable(&mut command);
    let mut server = Server(command.spawn().unwrap());
    let mut stdout = BufReader::new(server.0.stdout.take().unwrap());
    let mut url = String::new();
    stdout.read_line(&mut url).unwrap();
    let organization = url
        .trim()
        .strip_prefix(&format!(
            "Organization URL: http://127.0.0.1:{port}/v1/organizations/"
        ))
        .unwrap()
        .to_owned();
    let mut token_line = String::new();
    stdout.read_line(&mut token_line).unwrap();
    let token_file = directory.canonicalize().unwrap().join("romedb.token");
    assert_eq!(
        token_line.trim(),
        format!("Token file: {}", token_file.display())
    );
    let token = std::fs::read_to_string(&token_file)
        .unwrap()
        .trim()
        .to_owned();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let created: Value = serde_json::from_str(
        &client
            .post(format!(
                "http://127.0.0.1:{port}/v1/organizations/{organization}/databases"
            ))
            .bearer_auth(&token)
            .header("content-type", "application/json")
            .body(json!({"name":"main"}).to_string())
            .send()
            .unwrap()
            .text()
            .unwrap(),
    )
    .unwrap();
    let id = created["id"].as_str().unwrap();
    assert!(directory.join(format!("{id}.romedb")).is_file());
    let details: Value = serde_json::from_str(
        &client
            .get(format!(
                "http://127.0.0.1:{port}/v1/organizations/{organization}/databases/{id}"
            ))
            .bearer_auth(&token)
            .send()
            .unwrap()
            .text()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(details["limits"]["executionTimeoutMs"], 45_000, "{details}");
    let competitor = Command::new(romedb)
        .args(["serve", "--directory"])
        .arg(&directory)
        .args(["--port", "1"])
        .output()
        .unwrap();
    assert!(!competitor.status.success());
    assert!(String::from_utf8_lossy(&competitor.stderr)
        .contains("another romedb serve owns this directory"));
    stop(&mut server);
}

#[test]
fn check_starts_everything_once_and_stops() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("app.romedb");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let check = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_romedb"))
            .arg("serve")
            .arg(&path)
            .args(["--port", &port, "--check"])
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(!check(&[]).status.success(), "a missing file is not made");
    let made = check(&["--create"]);
    assert!(made.status.success());
    let text = String::from_utf8(made.stdout).unwrap();
    assert!(text.contains(&format!(
        "Database URL: http://127.0.0.1:{port}/v1/database"
    )));
    assert!(folder.path().join("app.romedb.token").is_file());
    assert!(check(&[]).status.success());
    let _taken = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    let busy = check(&[]);
    assert!(!busy.status.success());
    assert!(String::from_utf8_lossy(&busy.stderr).contains(&format!("port {port} is in use")));
    assert!(!check(&["--daemon"]).status.success());
    assert!(!check(&["--name", "app"]).status.success());
}
