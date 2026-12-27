//! A tool that runs programs on this machine.
//!
//! Rattle can't start processes, so this is left out there, by leaving off the feature `process`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crate::json::Json;
use crate::tool::Tool;

/// What a program gets of our environment. The rest can hold secrets, such as the key for a model.
pub(crate) const PASSED_ON: [&str; 18] = [
    "HOME",
    "LANG",
    "LOGNAME",
    "PATH",
    "SHELL",
    "TERM",
    "TMPDIR",
    "USER",
    // Windows
    "APPDATA",
    "COMSPEC",
    "LOCALAPPDATA",
    "PATHEXT",
    "PROGRAMFILES",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERPROFILE",
];

/// How much of each output is kept.
const KEPT: usize = 50_000;

/// Reads to the end, but keeps only the first and the last part. The middle of a long log matters least.
fn collect<R: Read + Send + 'static>(mut source: R) -> Receiver<String> {
    let (sender, all) = channel();
    std::thread::spawn(move || {
        let mut start: Vec<u8> = Vec::new();
        let mut end: Vec<u8> = Vec::new();
        let mut dropped = 0;
        let mut buffer = [0u8; 8192];
        while let Ok(count) = source.read(&mut buffer) {
            if count == 0 {
                break;
            }
            let room = (KEPT / 2).saturating_sub(start.len()).min(count);
            start.extend_from_slice(&buffer[..room]);
            end.extend_from_slice(&buffer[room..count]);
            if end.len() > KEPT {
                let extra = end.len() - KEPT / 2;
                end.drain(..extra);
                dropped += extra;
            }
        }
        let mut text = String::from_utf8_lossy(&start).to_string();
        if dropped > 0 {
            text.push_str(&format!("\n[{} bytes left out here]\n", dropped));
        }
        text.push_str(&String::from_utf8_lossy(&end));
        let _ = sender.send(text);
    });
    all
}

fn run(folder: &str, seconds: u64, program: &str, args: &[String]) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args).current_dir(folder).env_clear();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for name in PASSED_ON.iter() {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    let mut child = command.spawn().map_err(|error| format!("can't start `{}`: {}", program, error))?;
    let out = child.stdout.take().map(collect);
    let err = child.stderr.take().map(collect);
    let end = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) => break Some(status),
            None if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    // A program that it left behind could keep an output open, so this doesn't wait for long.
    let text = |all: Option<Receiver<String>>| {
        let all = all.and_then(|all| all.recv_timeout(Duration::from_secs(1)).ok());
        all.unwrap_or("[still open, so left out]".to_string())
    };
    let (out, err) = (text(out), text(err));
    let mut shown = String::new();
    if !out.is_empty() {
        shown.push_str(&out);
    }
    if !err.is_empty() {
        shown.push_str(&format!("\n[standard error]\n{}", err));
    }
    match status {
        Some(status) if status.success() => {
            Ok(if shown.is_empty() { "done, with no output".to_string() } else { shown })
        }
        Some(status) => Err(format!("{}\n{}", status, shown)),
        None => Err(format!("ended after {} seconds\n{}", seconds, shown)),
    }
}

/// `run_command`, which starts one of these programs in a folder, with a list of arguments and no shell between.
/// It ends after `seconds`, though not what it started itself.
///
/// Every call asks a person, unless the policy says otherwise. A program can do whatever you can, also outside the
/// folder, so a policy that allows one without asking should look at `args.0` too, or the agent should be in a
/// container.
pub fn tool(folder: &str, programs: &[&str], seconds: u64) -> Result<Tool, String> {
    if !std::path::Path::new(folder).is_dir() {
        return Err(format!("{} isn't a folder", folder));
    }
    let folder = folder.to_string();
    let args = Json::object(vec![
        ("type", Json::str("array")),
        ("items", Json::object(vec![("type", Json::str("string"))])),
        ("description", Json::str("The arguments, one each. There is no shell, so no pipes, wildcards or quotes")),
    ]);
    Ok(Tool::destructive("run_command", "Runs a program, and gives its output.")
        .choice("program", "The program", programs)
        .field("args", args, true)
        .runs(move |input| {
            let mut args = Vec::new();
            for arg in input.get("args").and_then(|args| args.as_array()).unwrap_or(&Vec::new()).iter() {
                args.push(arg.as_str().unwrap_or("").to_string());
            }
            run(&folder, seconds, input.text("program"), &args)
        }))
}
