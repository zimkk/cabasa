//! MCP servers that are programs, here shell scripts that know which request comes next.

#![cfg(feature = "process")]
#![cfg(unix)]

use std::time::{Duration, Instant};

use cabasa::{Agent, Mcp, Outcome, Policy, Script, Tool};

/// Greets, gives one tool, and then does what `rest` says about the call, whose id is 3.
fn server(rest: &str) -> Mcp {
    let script = format!(
        r#"echo Welcome; read hello; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'; read ready; read list
        echo '{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{{"name":"go","inputSchema":{{"type":"object"}}}}]}}}}'
        read call; {}"#,
        rest
    );
    Mcp::program("sh", &["-c", &script])
}

fn result(text: &str) -> String {
    format!(r#"echo '{{"jsonrpc":"2.0","id":3,"result":{{"content":[{{"type":"text","text":"'"{}"'"}}]}}}}'"#, text)
}

fn go(tools: Vec<Tool>) -> (Outcome, String) {
    let model = std::sync::Arc::new(Script::new().calls(&[("a", "go", "{}")]).says("Done."));
    let agent = Agent::with(model.clone()).tools(tools).policy(Policy::new().allow("*")).build().unwrap();
    let outcome = agent.run("Go").unwrap();
    (outcome, format!("{:?}", model.seen()[1].last().unwrap().blocks))
}

#[test]
fn a_program_gets_no_secrets_but_those_it_is_given() {
    // Cargo sets this for a test, so it stands for any variable of ours.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
    let script = result("path ${PATH:+set}, token $TOKEN, ours ${CARGO_MANIFEST_DIR:-unknown}");
    let (_, answer) = go(server(&script).variable("TOKEN", "t1").tools().unwrap());
    assert!(answer.contains("path set, token t1, ours unknown"), "{}", answer);
}

#[test]
fn a_program_that_asks_back_is_answered() {
    let ask = r#"echo '{"jsonrpc":"2.0","id":"x","method":"ping"}'; read pong
        case "$pong" in *'"id":"x","result"'*) heard=pong;; esac; "#;
    let (_, answer) = go(server(&format!("{}{}", ask, result("heard $heard"))).tools().unwrap());
    assert!(answer.contains("heard pong"), "{}", answer);
}

#[test]
fn a_program_that_ends_or_hangs_is_an_error_for_the_model() {
    let (outcome, answer) = go(server("exit 1").tools().unwrap());
    assert!(outcome.is_done());
    assert!(answer.contains("the MCP server `sh` ended"), "{}", answer);

    let begun = Instant::now();
    // It ignores the end of its input too, so it has to be killed.
    let (outcome, answer) = go(server("exec sleep 60").longest(Duration::from_secs(1)).tools().unwrap());
    assert!(outcome.is_done());
    assert!(answer.contains("gave no answer in 1 seconds"), "{}", answer);
    assert!(begun.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_program_that_is_not_there() {
    let error = Mcp::program("cabasa-no-such-program", &[]).tools().err().unwrap();
    assert!(error.contains("can't start `cabasa-no-such-program`"), "{}", error);
}

#[test]
fn a_program_that_knows_only_the_newer_protocol() {
    let tools = r#"{"tools":[{"name":"go","inputSchema":{"type":"object"}}]}"#;
    let script = format!(
        r#"read hello; echo '{{"jsonrpc":"2.0","id":1,"error":{{"code":-32601,"message":"what?"}}}}'; read list
        case "$list" in *protocolVersion*2026-07-28*) echo '{{"jsonrpc":"2.0","id":2,"result":{}}}';; esac; read end"#,
        tools
    );
    assert_eq!(Mcp::program("sh", &["-c", &script]).tools().unwrap().len(), 1);
}

fn command(input: &str, seconds: u64, policy: Policy) -> (Outcome, String) {
    let folder = std::env::temp_dir().to_str().unwrap().to_string();
    let tool = cabasa::commands::tool(&folder, &["sh", "echo"], seconds).unwrap();
    let model = std::sync::Arc::new(Script::new().calls(&[("a", "run_command", input)]).says("Done."));
    let agent = Agent::with(model.clone()).tool(tool).policy(policy).build().unwrap();
    let outcome = agent.run("Go").unwrap();
    let seen = model.seen();
    (outcome, seen.get(1).map(|messages| format!("{:?}", messages.last().unwrap().blocks)).unwrap_or(String::new()))
}

#[test]
fn commands_run_without_a_shell_or_secrets_and_end_in_time() {
    let all = || Policy::new().allow("*");
    let (_, answer) = command(r#"{"program":"echo","args":["$HOME; ls"]}"#, 5, all());
    assert!(answer.contains("$HOME; ls"), "{}", answer);
    let (_, answer) = command(r#"{"program":"rm","args":[]}"#, 5, all());
    assert!(answer.contains("is_error: true"), "{}", answer);
    let script = r#"{"program":"sh","args":["-c","echo ours ${CARGO_MANIFEST_DIR:-unknown}; echo bad >&2; exit 3"]}"#;
    let (_, answer) = command(script, 5, all());
    assert!(answer.contains("ours unknown") && answer.contains("bad") && answer.contains("status: 3"), "{}", answer);
    // More than a pipe holds, on both outputs.
    let script = r#"{"program":"sh","args":["-c","echo first; head -c 900000 /dev/zero >&2; head -c 900000 /dev/zero; echo last"]}"#;
    let (_, answer) = command(script, 20, all());
    assert!(answer.contains("first") && answer.contains("bytes left out") && answer.contains("last"));

    let begun = Instant::now();
    let (outcome, answer) = command(r#"{"program":"sh","args":["-c","echo begun; exec sleep 60"]}"#, 1, all());
    assert!(outcome.is_done() && answer.contains("ended after 1 seconds") && answer.contains("begun"), "{}", answer);
    assert!(begun.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_policy_can_look_at_a_commands_arguments() {
    let policy = || {
        Policy::parse(
            r#"{"rules":[{"tools":"run_command","when":{"program":{"one_of":["echo"]},"args.0":{"one_of":["test"]}},"then":"allow"}]}"#,
        )
        .unwrap()
    };
    assert!(command(r#"{"program":"echo","args":["test"]}"#, 5, policy()).0.is_done());
    for other in [
        r#"{"program":"echo","args":["rm"]}"#,
        r#"{"program":"sh","args":["test"]}"#,
        r#"{"program":"echo","args":[]}"#,
    ] {
        let outcome = command(other, 5, policy()).0;
        assert!(matches!(outcome.status, cabasa::Status::Paused(_)), "{}", other);
    }
}
