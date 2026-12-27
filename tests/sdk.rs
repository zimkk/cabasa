//! MCP against servers made with the official Python SDK.
//!
//! Set `CABASA_MCP_PYTHON` to a Python that has the package `mcp`. Without it these tests are skipped.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use cabasa::model::Block;
use cabasa::{Agent, Mcp, Policy, Script};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn tools_of_the_python_sdk() {
    let pythons = match std::env::var("CABASA_MCP_PYTHON") {
        Ok(pythons) => pythons,
        Err(_) => {
            println!("skipped: CABASA_MCP_PYTHON isn't set");
            return;
        }
    };
    for python in pythons.split(':') {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let _server = Server(
            Command::new(python)
                .args(["tests/sdk/server.py", &port.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        check(python, Mcp::new(&format!("http://127.0.0.1:{}/mcp", port)));
        #[cfg(feature = "process")]
        check(python, Mcp::program(python, &["tests/sdk/server.py", "0"]));
    }
}

fn check(python: &str, server: Mcp) {
    let tools = server.reads(&["add"]).tools().unwrap();
    assert_eq!(tools.iter().map(|tool| tool.name()).collect::<Vec<_>>(), ["add", "fail", "greet"]);
    let calls = [
        ("a", "add", r#"{"a":2,"b":40}"#),
        ("b", "add", r#"{"a":1,"b":1}"#),
        ("c", "greet", r#"{"name":"Zoë"}"#),
        ("d", "fail", r#"{"why":"no luck"}"#),
    ];
    let model = Arc::new(Script::new().calls(&calls).says("Done."));
    let agent = Agent::with(model.clone()).tools(tools).policy(Policy::new().allow("*")).build().unwrap();
    assert!(agent.run("Go").unwrap().is_done());
    let mut answers = Vec::new();
    for block in model.seen()[1].last().unwrap().blocks.iter() {
        if let Block::Answer { content, is_error, .. } = block {
            answers.push((content.clone(), *is_error));
        }
    }
    println!("{}: {:?}", python, answers);
    assert_eq!(answers[0], ("42".to_string(), false));
    assert_eq!(answers[1], ("2".to_string(), false));
    assert_eq!(answers[2], ("Grüezi Zoë".to_string(), false));
    assert!(answers[3].1);
}
