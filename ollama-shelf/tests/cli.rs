use assert_cmd::Command;
use predicates::prelude::*;

#[test]
fn config_init_and_list_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/shelves.yaml");
    Command::cargo_bin("ollama-shelf")
        .unwrap()
        .args([
            "--config",
            path.to_str().unwrap(),
            "--hostname",
            "test-host",
            "config",
            "init",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("created"));
    Command::cargo_bin("ollama-shelf")
        .unwrap()
        .args([
            "--config",
            path.to_str().unwrap(),
            "--hostname",
            "test-host",
            "list",
            "core",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("== CORE ==")
                .and(predicate::str::contains("qwen2.5-coder:7b")),
        );
}

#[test]
fn config_init_refuses_to_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shelves.yaml");
    let args = [
        "--config",
        path.to_str().unwrap(),
        "--hostname",
        "test-host",
        "config",
        "init",
    ];
    Command::cargo_bin("ollama-shelf")
        .unwrap()
        .args(args)
        .assert()
        .success();
    Command::cargo_bin("ollama-shelf")
        .unwrap()
        .args(args)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
}

const SHELF: &str = "hosts:
  - hostname: default
    shelves:
      core:
        - {name: 'tiny:1b', slot: tiny, purpose: routing}
        - {name: 'coder:7b', slot: coder, purpose: code}
      extra:
        - {name: 'thinker:8b', slot: reasoner, purpose: puzzles}
";

/// A temp directory holding a shelf config, and a stub Ollama HTTP server
/// that logs each call (as `list`, `pull MODEL` or `rm MODEL`) and serves a
/// canned model list.
struct Fixture {
    dir: tempfile::TempDir,
    url: String,
    calls: std::sync::Arc<std::sync::Mutex<String>>,
    fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Reads one HTTP request, returning its method, path and body.
fn read_request(reader: &mut impl std::io::BufRead) -> (String, String, String) {
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (method, path, String::from_utf8(body).unwrap())
}

fn respond(stream: &mut impl std::io::Write, status: u16, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

impl Fixture {
    fn new(installed: &[&str]) -> Self {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shelves.yaml"), SHELF).unwrap();
        let models: Vec<_> = installed
            .iter()
            .map(|name| serde_json::json!({"name": name, "size": 1u64 << 30}))
            .collect();
        let tags = serde_json::json!({ "models": models }).to_string();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (log, failing) = (calls.clone(), fail.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = std::io::BufReader::new(stream.unwrap());
                let (method, path, body) = read_request(&mut reader);
                let model = || {
                    serde_json::from_str::<serde_json::Value>(&body).unwrap()["model"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                };
                let call = match (method.as_str(), path.as_str()) {
                    ("GET", "/api/tags") => "list".to_owned(),
                    ("POST", "/api/pull") => format!("pull {}", model()),
                    ("DELETE", "/api/delete") => format!("rm {}", model()),
                    _ => format!("{method} {path}"),
                };
                log.lock().unwrap().push_str(&format!("{call}\n"));
                let stream = reader.get_mut();
                if failing.load(Ordering::SeqCst) {
                    respond(stream, 500, r#"{"error":"boom"}"#);
                } else if call == "list" {
                    respond(stream, 200, &tags);
                } else if call.starts_with("pull ") {
                    respond(
                        stream,
                        200,
                        "{\"status\":\"pulling manifest\"}\n{\"status\":\"success\"}\n",
                    );
                } else {
                    respond(stream, 200, "");
                }
            }
        });
        Self {
            dir,
            url,
            calls,
            fail,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::cargo_bin("ollama-shelf").unwrap();
        command
            .env("OLLAMA_MODELS", self.dir.path().join("models"))
            .env("OLLAMA_HOST_URL", &self.url)
            .env_remove("OLLAMA_SHELF_CONFIG")
            .env_remove("XDG_CONFIG_HOME")
            .args([
                "--config",
                self.dir.path().join("shelves.yaml").to_str().unwrap(),
                "--hostname",
                "devbox",
            ]);
        command
    }

    /// A scripted editor that appends a line to the file it is given.
    fn editor(&self) -> std::path::PathBuf {
        let path = self.dir.path().join("editor");
        std::fs::write(&path, "#!/bin/sh\necho '# edited' >> \"$1\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn calls(&self) -> String {
        self.calls.lock().unwrap().clone()
    }

    fn fail_ollama(&self) {
        self.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn list_all_prints_every_shelf() {
    let fixture = Fixture::new(&[]);
    fixture.command().arg("list").assert().success().stdout(
        predicate::str::contains("== CORE ==")
            .and(predicate::str::contains("== EXTRA =="))
            .and(predicate::str::contains("thinker:8b")),
    );
}

#[test]
fn list_unknown_shelf_fails() {
    Fixture::new(&[])
        .command()
        .args(["list", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("shelf \"nope\" is not configured"));
}

#[test]
fn missing_config_is_created_on_first_use() {
    let fixture = Fixture::new(&[]);
    let path = fixture.dir.path().join("shelves.yaml");
    std::fs::remove_file(&path).unwrap();
    fixture
        .command()
        .args(["list", "optional"])
        .assert()
        .success()
        .stderr(predicate::str::contains("created default configuration"))
        .stdout(predicate::str::contains("deepseek-r1:8b"));
    assert!(path.exists());
}

#[test]
fn config_path_can_come_from_environment() {
    let fixture = Fixture::new(&[]);
    let mut command = Command::cargo_bin("ollama-shelf").unwrap();
    command
        .env(
            "OLLAMA_SHELF_CONFIG",
            fixture.dir.path().join("shelves.yaml"),
        )
        .args(["--hostname", "devbox", "list", "extra"])
        .assert()
        .success()
        .stdout(predicate::str::contains("thinker:8b"));
}

#[test]
fn which_names_the_model_for_a_task() {
    let fixture = Fixture::new(&[]);
    fixture
        .command()
        .args(["which", "fix", "the", "bug"])
        .assert()
        .success()
        .stdout("coder -> coder:7b\n");
    fixture
        .command()
        .args(["which", "embed", "these", "docs"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("\"embedder\""));
}

#[test]
fn pull_fetches_only_missing_models() {
    let fixture = Fixture::new(&["tiny:1b"]);
    fixture
        .command()
        .arg("pull")
        .assert()
        .success()
        .stdout("have   tiny:1b\npull   coder:7b\n       pulling manifest\n       success\n");
    assert_eq!(fixture.calls(), "list\npull coder:7b\n");
}

#[test]
fn pull_all_covers_every_shelf() {
    let fixture = Fixture::new(&["tiny:1b", "coder:7b"]);
    fixture.command().args(["pull", "all"]).assert().success();
    assert_eq!(fixture.calls(), "list\npull thinker:8b\n");
}

#[test]
fn pull_reports_ollama_failure() {
    let fixture = Fixture::new(&[]);
    fixture.fail_ollama();
    fixture
        .command()
        .arg("pull")
        .assert()
        .failure()
        .stderr(predicate::str::contains("list models").and(predicate::str::contains("boom")));
}

#[test]
fn gc_with_clean_shelf_removes_nothing() {
    let fixture = Fixture::new(&["tiny:1b"]);
    fixture
        .command()
        .arg("gc")
        .assert()
        .success()
        .stdout(predicate::str::contains("shelf is clean"));
    assert_eq!(fixture.calls(), "list\n");
}

#[test]
fn gc_yes_removes_orphans() {
    let fixture = Fixture::new(&["tiny:1b", "zeta:1b", "alpha:2b"]);
    fixture
        .command()
        .args(["gc", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("  alpha:2b\n  zeta:1b\n"));
    assert_eq!(fixture.calls(), "list\nrm alpha:2b\nrm zeta:1b\n");
}

#[test]
fn untagged_shelf_models_match_latest() {
    let fixture = Fixture::new(&["tiny:1b", "coder:7b", "embed:latest", "other:latest"]);
    std::fs::write(
        fixture.dir.path().join("shelves.yaml"),
        SHELF.replace(
            "      extra:\n",
            "        - {name: embed, slot: embedder, purpose: vectors}\n      extra:\n",
        ),
    )
    .unwrap();
    fixture
        .command()
        .arg("pull")
        .assert()
        .success()
        .stdout("have   tiny:1b\nhave   coder:7b\nhave   embed\n");
    fixture
        .command()
        .args(["gc", "--yes"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("  other:latest\n")
                .and(predicate::str::contains("embed:latest").not()),
        );
    assert_eq!(fixture.calls(), "list\nlist\nrm other:latest\n");
}

#[test]
fn gc_prompt_respects_answer() {
    let fixture = Fixture::new(&["orphan:1b"]);
    fixture
        .command()
        .arg("gc")
        .write_stdin("n\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("nothing removed"));
    assert_eq!(fixture.calls(), "list\n");

    fixture
        .command()
        .arg("gc")
        .write_stdin("y\n")
        .assert()
        .success();
    assert_eq!(fixture.calls(), "list\nlist\nrm orphan:1b\n");
}

#[test]
fn size_aligns_an_empty_list() {
    Fixture::new(&[])
        .command()
        .arg("size")
        .assert()
        .success()
        .stdout(predicate::str::ends_with("NAME   SIZE\ntotal  0 B\n"));
}

#[test]
fn size_reports_blob_store() {
    let fixture = Fixture::new(&["tiny:1b", "coder:7b"]);
    fixture.command().arg("size").assert().success().stdout(
        predicate::str::contains(
            "NAME      SIZE\ncoder:7b  1.0 GiB\ntiny:1b   1.0 GiB\ntotal     2.0 GiB\n",
        )
        .and(predicate::str::contains("blob store").not()),
    );

    let blobs = fixture.dir.path().join("models/blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join("sha256-1"), vec![0u8; 2048]).unwrap();
    fixture
        .command()
        .arg("size")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "actual blob store on disk: 2.0 KiB",
        ));
}

#[test]
fn pull_reports_server_errors_during_download() {
    let (url, server) = serve(vec![
        (200, r#"{"models":[]}"#),
        (
            200,
            "{\"status\":\"pulling manifest\"}\n{\"error\":\"manifest unknown\"}\n",
        ),
    ]);
    Fixture::new(&[])
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .args(["pull", "extra"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "pull thinker:8b: manifest unknown",
        ));
    server.join().unwrap();
}

#[test]
fn unreachable_server_is_reported() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    Fixture::new(&[])
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .arg("gc")
        .assert()
        .failure()
        .stderr(predicate::str::contains(format!(
            "connect to Ollama at {url}"
        )));
}

/// Serves one canned HTTP response per entry in `responses`, returning the
/// base URL and a handle yielding the request bodies it received.
fn serve(responses: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        for (status, body) in responses {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            bodies.push(String::from_utf8(request).unwrap());
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        bodies
    });
    (url, handle)
}

#[test]
fn bench_reports_throughput() {
    let (url, server) = serve(vec![
        (200, r#"{"capabilities":["completion"]}"#),
        (
            200,
            r#"{"eval_count":100,"eval_duration":2000000000,"prompt_eval_count":30,"prompt_eval_duration":100000000,"load_duration":400000000}"#,
        ),
    ]);
    Fixture::new(&[])
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .args(["bench", "thinker:8b"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("gen   50.0 tok/s")
                .and(predicate::str::contains("prompt    300.0 tok/s"))
                .and(predicate::str::contains("TTFT    500 ms")),
        );
    let bodies = server.join().unwrap();
    assert!(bodies[0].contains("\"model\":\"thinker:8b\""));
}

#[test]
fn bench_shelf_counts_failures() {
    let (url, server) = serve(vec![
        (404, r#"{"error":"model \"tiny:1b\" not found"}"#),
        (200, r#"{"capabilities":["completion"]}"#),
        (500, "overloaded"),
    ]);
    Fixture::new(&[])
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .args(["bench", "core"])
        .assert()
        .failure()
        .stdout(
            predicate::str::contains("tiny:1b                ERROR: model \"tiny:1b\" not found")
                .and(predicate::str::contains(
                    "coder:7b               ERROR: Ollama returned 500 Internal Server Error: overloaded",
                )),
        )
        .stderr(predicate::str::contains("2 benchmark(s) failed"));
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
fn bench_skips_models_that_do_not_generate_text() {
    let (url, server) = serve(vec![
        (200, r#"{"capabilities":["embedding"]}"#),
        (200, r#"{}"#),
        (
            200,
            r#"{"eval_count":10,"eval_duration":1000000000,"prompt_eval_count":10,"prompt_eval_duration":1000000000,"load_duration":0}"#,
        ),
    ]);
    let fixture = Fixture::new(&[]);
    std::fs::write(
        fixture.dir.path().join("shelves.yaml"),
        "hosts:\n  - hostname: default\n    shelves:\n      core:\n        - {name: embed, slot: embedder}\n        - {name: old:1b, slot: tiny}\n",
    )
    .unwrap();
    fixture
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .args(["bench", "core"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("embed                  skipped: does not generate text").and(
                predicate::str::contains("old:1b                 gen   10.0 tok/s"),
            ),
        );
    let bodies = server.join().unwrap();
    assert_eq!(bodies.len(), 3);
    assert!(bodies[2].contains("\"model\":\"old:1b\""));
}

#[test]
fn bench_rejects_zero_durations() {
    let (url, server) = serve(vec![
        (200, r#"{"capabilities":["completion"]}"#),
        (
            200,
            r#"{"eval_count":1,"eval_duration":0,"prompt_eval_count":1,"prompt_eval_duration":1,"load_duration":0}"#,
        ),
    ]);
    Fixture::new(&[])
        .command()
        .env("OLLAMA_HOST_URL", &url)
        .args(["bench", "tiny:1b"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("zero timing duration"));
    server.join().unwrap();
}

#[test]
fn init_is_now_config_init() {
    Fixture::new(&[])
        .command()
        .arg("init")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unrecognized subcommand"));
}

#[test]
fn config_prints_location_and_contents_by_default() {
    let fixture = Fixture::new(&[]);
    let path = fixture.dir.path().join("shelves.yaml");
    let expected = format!("# {}\n\n{SHELF}", path.display());
    for args in [&["config"][..], &["config", "print"]] {
        fixture
            .command()
            .args(args)
            .assert()
            .success()
            .stdout(expected.clone());
    }
}

#[test]
fn config_print_creates_a_missing_config_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shelves.yaml");
    Command::cargo_bin("ollama-shelf")
        .unwrap()
        .args([
            "--config",
            path.to_str().unwrap(),
            "--hostname",
            "test-host",
        ])
        .arg("config")
        .assert()
        .success()
        .stderr(predicate::str::contains("created default configuration"))
        .stdout(predicate::str::starts_with(format!(
            "# {}\n\n",
            path.display()
        )));
    assert!(path.exists());
}

#[test]
fn config_works_with_a_broken_config() {
    let fixture = Fixture::new(&[]);
    let path = fixture.dir.path().join("shelves.yaml");
    std::fs::write(&path, "hosts: [\n").unwrap();
    fixture.command().arg("list").assert().failure();
    fixture
        .command()
        .arg("config")
        .assert()
        .success()
        .stdout(predicate::str::ends_with("hosts: [\n"));
    fixture
        .command()
        .args(["config", "edit"])
        .env("VISUAL", fixture.editor())
        .assert()
        .success();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .ends_with("# edited\n")
    );
}

#[test]
fn config_edit_reports_a_missing_editor() {
    Fixture::new(&[])
        .command()
        .args(["config", "edit"])
        .env("VISUAL", "no-such-editor")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "editor not found: VISUAL is \"no-such-editor\"",
        ));
}
