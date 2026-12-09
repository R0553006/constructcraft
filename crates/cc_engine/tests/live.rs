//! The live link: a server answering through a thread, a client that finds
//! it by the discovery file, tokens, and the document replacement counter.

use cc_engine::Session;
use cc_engine::live::{Client, Discovery, Server};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cc_live_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Answer the server's requests on a thread as an app would: `hello`, and
/// `execute` through a session.
fn answer_in_thread(server: Server) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut session = Session::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            let Some(request) = server.try_recv() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            match request.method.as_str() {
                "hello" => request.answer(Ok(json!({ "app": "test" }))),
                "execute" => {
                    let name = request.params["name"].as_str().unwrap_or_default().to_string();
                    let args = request.params["args"].clone();
                    let result = session.execute(&name, args);
                    request.answer(result);
                }
                "stop" => {
                    request.answer(Ok(Value::Null));
                    return;
                }
                _ => {}
            }
        }
    })
}

#[test]
fn a_client_runs_commands_in_the_session_of_the_server() {
    let dir = folder("roundtrip");
    let server = Server::start(&dir, Arc::new(|| {})).unwrap();
    let found = Discovery::read(&dir).unwrap();
    assert_eq!(found.port, server.port());
    assert_eq!(found.pid, std::process::id());
    let worker = answer_in_thread(server);

    let mut client = Client::connect(&dir).expect("the server answers hello");
    let made =
        client.call("execute", json!({"name": "wall_create", "args": {"start": [0, 0], "end": [4, 0]}})).unwrap();
    let id = made.unwrap()["id"].as_u64().unwrap();
    let listed =
        client.call("execute", json!({"name": "elements_list", "args": {"category": "wall"}})).unwrap().unwrap();
    assert!(listed.to_string().contains(&id.to_string()), "{listed}");
    let bad = client.call("execute", json!({"name": "no_such_command", "args": {}})).unwrap();
    assert_eq!(bad.unwrap_err()["code"], "unknown_command");

    client.call("stop", json!({})).unwrap().unwrap();
    worker.join().unwrap();
    // The server was dropped with the thread: its file goes with it.
    assert!(Discovery::read(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_token_is_refused_and_a_stale_file_finds_nothing() {
    let dir = folder("token");
    let server = Server::start(&dir, Arc::new(|| {})).unwrap();
    let mut forged = Discovery::read(&dir).unwrap();
    forged.token = "0".repeat(32);
    std::fs::write(dir.join(cc_engine::live::FILE_NAME), serde_json::to_string(&forged).unwrap()).unwrap();
    assert!(Client::connect(&dir).is_none(), "a client with another token gets no session");
    assert!(server.try_recv().is_none(), "nothing reaches the app");
    assert_eq!(server.clients(), 0);
    drop(server);
    // The file was not the server's own (its token differs), so it stays; nobody listens on it.
    assert!(Client::connect(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tokens_differ_between_servers() {
    let (a, b) = (folder("tokens_a"), folder("tokens_b"));
    let first = Server::start(&a, Arc::new(|| {})).unwrap();
    let second = Server::start(&b, Arc::new(|| {})).unwrap();
    let (ta, tb) = (Discovery::read(&a).unwrap().token, Discovery::read(&b).unwrap().token);
    assert_eq!(ta.len(), 32);
    assert_ne!(ta, tb);
    drop((first, second));
    let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
}

#[test]
fn replacing_the_document_is_counted() {
    let mut session = Session::default();
    let before = session.replacements();
    session.execute("wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap();
    assert_eq!(session.replacements(), before, "an edit does not replace the document");
    session.execute("project_new", json!({})).unwrap();
    assert_eq!(session.replacements(), before + 1);
}
