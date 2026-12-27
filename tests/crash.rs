//! Kills a process inside a tool, and goes on with its run.

use std::process::Command;

use cabasa::{Agent, Journal, Policy, Script, Status, Tool, review};

/// What the process that gets killed does.
#[test]
fn victim() {
    let (path, effect) = match (std::env::var("CABASA_CRASH"), std::env::var("CABASA_EFFECT")) {
        (Ok(path), Ok(effect)) => (path, effect),
        _ => return,
    };
    let agent = agent(&path, &effect, true, Script::new().calls(&[("a", "send", "{}")]));
    let _ = agent.start(Journal::create(&path).unwrap()).unwrap().say("Send it");
}

fn agent(path: &str, effect: &str, dies: bool, script: Script) -> std::sync::Arc<Agent> {
    let log = format!("{}.sent", path);
    let tool = if effect == "read" { Tool::read("send", "") } else { Tool::write("send", "") };
    let tool = tool.runs(move |_| {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).create(true).open(&log).unwrap();
        file.write_all(b"sent\n").unwrap();
        if dies {
            // As hard as `kill -9`: nothing gets to clean up.
            let id = std::process::id().to_string();
            if cfg!(windows) {
                Command::new("taskkill").args(["/F", "/PID", id.as_str()]).status().unwrap();
            } else {
                Command::new("kill").args(["-9", id.as_str()]).status().unwrap();
            }
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        Ok("sent".to_string())
    });
    Agent::new(script).tool(tool).policy(Policy::new().allow("*")).build().unwrap()
}

fn crash(effect: &str) -> String {
    let path = std::env::temp_dir().join(format!("cabasa-crash-{}-{}.jsonl", effect, std::process::id()));
    let path = path.to_str().unwrap().to_string();
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}.sent", path));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["victim", "--exact"])
        .env("CABASA_CRASH", &path)
        .env("CABASA_EFFECT", effect)
        .output()
        .unwrap()
        .status;
    assert!(!status.success());
    path
}

fn sent(path: &str) -> usize {
    std::fs::read_to_string(format!("{}.sent", path)).unwrap().lines().count()
}

#[test]
fn a_write_that_was_cut_off_is_not_repeated_unasked() {
    let path = crash("write");
    assert_eq!(sent(&path), 1);
    let next = agent(&path, "write", false, Script::new().says("Done."));
    let outcome = next.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap();
    match outcome.status {
        Status::Paused(calls) => assert!(calls[0].because.contains("may or may not have taken effect")),
        other => panic!("{:?}", other),
    }
    assert_eq!(sent(&path), 1, "it stays at one until a person has looked");

    review::reject(&path, "", "1.1", "dana", "I saw that it arrived.").unwrap();
    let outcome = next.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap();
    assert!(outcome.is_done());
    assert_eq!(sent(&path), 1);
}

#[test]
fn a_person_can_answer_before_the_agent_is_back() {
    let path = crash("write2");
    assert_eq!(review::waiting(&path, "").unwrap().len(), 1);
    review::approve(&path, "", "1.1", "dana").unwrap();
    let next = agent(&path, "write2", false, Script::new().says("Done."));
    assert!(next.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap().is_done());
    assert_eq!(sent(&path), 2);
}

#[test]
fn a_read_that_was_cut_off_runs_again() {
    let path = crash("read");
    let next = agent(&path, "read", false, Script::new().says("Done."));
    assert!(next.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap().is_done());
    assert_eq!(sent(&path), 2);
}
