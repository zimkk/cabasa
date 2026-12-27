//! An MCP server that runs as a child process, and speaks over its standard input and output.
//!
//! Rattle can't start processes, so this is left out there, by leaving off the feature `process`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::json::Json;

/// The longest message that a server may send.
const LIMIT: u64 = 32 * 1024 * 1024;

/// What a server gets of our environment. The rest can hold secrets, such as the key for a model.
const PASSED_ON: [&str; 8] = ["HOME", "LANG", "LOGNAME", "PATH", "SHELL", "TERM", "TMPDIR", "USER"];

type Waiting = Mutex<HashMap<i64, Sender<Json>>>;
type Input = Mutex<Option<ChildStdin>>;

pub struct Process {
    name: String,
    child: Child,
    input: Arc<Input>,
    waiting: Arc<Waiting>,
}

fn write(input: &Input, message: &Json) -> Result<(), String> {
    let line = format!("{}\n", message);
    match &mut *input.lock().unwrap() {
        Some(input) => input
            .write_all(line.as_bytes())
            .and_then(|_| input.flush())
            .map_err(|error| format!("the MCP server doesn't listen: {}", error)),
        None => Err("the MCP server is closed".to_string()),
    }
}

/// Hands each answer to the call that waits for it, until the server's output ends.
fn read(output: ChildStdout, input: Arc<Input>, waiting: Arc<Waiting>) {
    let mut output = BufReader::new(output);
    loop {
        let mut line = Vec::new();
        match (&mut output).take(LIMIT).read_until(b'\n', &mut line) {
            Ok(count) if count > 0 && line.last() == Some(&b'\n') => {}
            _ => break,
        }
        // Some servers print other things here, such as a greeting.
        let message = match std::str::from_utf8(&line).ok().and_then(|line| Json::parse(line.trim()).ok()) {
            Some(message) => message,
            None => continue,
        };
        let id = match message.get("id") {
            Some(id) => id.clone(),
            None => continue,
        };
        if message.get("method").is_none() {
            let caller = id.as_i64().and_then(|id| waiting.lock().unwrap().remove(&id));
            if let Some(caller) = caller {
                let _ = caller.send(message);
            }
            continue;
        }
        // A request of the server to us. We announce no abilities, so there is only `ping` to answer.
        let answer = if message.text("method") == "ping" {
            ("result", Json::Object(Vec::new()))
        } else {
            let error = vec![("code", Json::Int(-32601)), ("message", Json::str("not supported"))];
            ("error", Json::object(error))
        };
        let _ = write(&input, &Json::object(vec![("jsonrpc", Json::str("2.0")), ("id", id), answer]));
    }
    // First nobody can send any more. Then those who wait learn of it, since their senders are gone.
    input.lock().unwrap().take();
    waiting.lock().unwrap().clear();
}

impl Process {
    pub fn start(program: &str, args: &[String], variables: &[(String, String)]) -> Result<Process, String> {
        let mut command = Command::new(program);
        command.args(args).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped());
        for name in PASSED_ON.iter() {
            if let Ok(value) = std::env::var(name) {
                command.env(name, value);
            }
        }
        for (name, value) in variables.iter() {
            command.env(name, value);
        }
        let mut child = command.spawn().map_err(|error| format!("can't start `{}`: {}", program, error))?;
        let input = Arc::new(Mutex::new(child.stdin.take()));
        let waiting: Arc<Waiting> = Arc::new(Mutex::new(HashMap::new()));
        if let Some(output) = child.stdout.take() {
            let (input, waiting) = (input.clone(), waiting.clone());
            std::thread::spawn(move || read(output, input, waiting));
        }
        Ok(Process { name: program.to_string(), child: child, input: input, waiting: waiting })
    }

    /// Sends a message that needs no answer.
    pub fn tell(&self, message: &Json) -> Result<(), String> {
        write(&self.input, message)
    }

    /// Sends a request with this id, and waits for its answer. Threads may do this at the same time.
    pub fn ask(&self, id: i64, message: &Json, longest: Duration) -> Result<Json, String> {
        let (sender, answer) = channel();
        self.waiting.lock().unwrap().insert(id, sender);
        // The reader closes the input before it ends, so a request after that fails here and doesn't wait.
        if let Err(why) = self.tell(message) {
            self.waiting.lock().unwrap().remove(&id);
            return Err(why);
        }
        match answer.recv_timeout(longest) {
            Ok(message) => Ok(message),
            Err(RecvTimeoutError::Disconnected) => Err(format!("the MCP server `{}` ended", self.name)),
            Err(RecvTimeoutError::Timeout) => {
                self.waiting.lock().unwrap().remove(&id);
                let params = vec![("requestId", Json::Int(id)), ("reason", Json::str("it took too long"))];
                let _ = self.tell(&Json::object(vec![
                    ("jsonrpc", Json::str("2.0")),
                    ("method", Json::str("notifications/cancelled")),
                    ("params", Json::object(params)),
                ]));
                Err(format!("the MCP server `{}` gave no answer in {} seconds", self.name, longest.as_secs()))
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // A server ends when its input does. One that doesn't is ended after two seconds.
        self.input.lock().unwrap().take();
        for _ in 0..200 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
