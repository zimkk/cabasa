//! The command line: starts projects, and shows, checks and answers runs.

use std::process::ExitCode;

use cabasa::http::{Client, HttpError, Url};
use cabasa::json::Json;
use cabasa::{Journal, Stage, review};

const HELP: &str = "\
cabasa: agents whose limits and approvals hold

  cabasa new <folder>                   Start a project
  cabasa runs <folder>                  List the runs in a folder, and what they used
  cabasa show <journal>                 Show a run, step by step
  cabasa verify <journal>               Check a run's hashes, and each step against the rules
  cabasa waiting <journal or folder>    List the calls that wait for a person
  cabasa approve <journal> <call>       Let a call run when the agent resumes
  cabasa reject <journal> <call> [why]  Refuse a call, and tell the model why
  cabasa trace <journal> [url]          Print the run as an OpenTelemetry trace, or send it to a collector
  cabasa login <url> [client id]        Sign in to an MCP server, for agents that use `signed_in`

A collector's URL is such as http://localhost:4318. OTEL_EXPORTER_OTLP_HEADERS adds headers, as in a=b,c=d.
A journal with a key takes it from CABASA_JOURNAL_KEY. Answers carry the name in CABASA_USER, or else USER.
";

const MAIN: &str = r#"use cabasa::{Agent, Anthropic, Limits, Tool};

fn main() -> Result<(), String> {
    let model = Anthropic::from_env("claude-opus-5-6")?;

    let add = Tool::read("add", "Adds two whole numbers.")
        .integer("a", "The first number")
        .integer("b", "The second number")
        .runs(|input| {
            let (a, b) = (input.get("a").and_then(|n| n.as_i64()), input.get("b").and_then(|n| n.as_i64()));
            match (a, b) {
                (Some(a), Some(b)) => a.checked_add(b).map(|sum| sum.to_string()).ok_or("too large".to_string()),
                _ => Err("a and b must be whole numbers".to_string()),
            }
        });

    let agent = Agent::new(model)
        .instructions("You help with sums. Use the tool for each one.")
        .tool(add)
        .limits(Limits::new().turns(10).dollars(0.50))
        .build()?;

    let outcome = agent.run("What is 1234567 + 7654321?")?;
    println!("{}", outcome.text);
    Ok(())
}
"#;

fn key() -> String {
    std::env::var("CABASA_JOURNAL_KEY").unwrap_or(String::new())
}

fn user() -> String {
    match std::env::var("CABASA_USER") {
        Ok(name) => name,
        Err(_) => std::env::var("USER").or(std::env::var("USERNAME")).unwrap_or("someone".to_string()),
    }
}

/// Text from a model or a tool, made safe for a terminal and cut to one line.
fn line(text: &str, longest: usize) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == longest {
            out.push_str("...");
            break;
        }
        // Control characters could move the cursor and hide what an approver has to see. So could marks that
        // turn the direction of the text.
        let is_unsafe =
            c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if c == '\n' {
            out.push(' ');
        } else if is_unsafe {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn clock(time: u64) -> String {
    let time = time / 1000;
    format!("{:02}:{:02}:{:02}", time / 3600 % 24, time / 60 % 60, time % 60)
}

fn dollars(cost: u64) -> String {
    format!("${}.{:04}", cost / 1_000_000, cost % 1_000_000 / 100)
}

/// How a new project gets the Cabasa that this command came from.
fn dependency() -> String {
    let source = env!("CARGO_MANIFEST_DIR");
    if source.contains("/registry/src/") {
        format!("\"{}\"", env!("CARGO_PKG_VERSION"))
    } else if source.contains("/git/checkouts/") {
        "{ git = \"https://github.com/zimkk/cabasa\" }".to_string()
    } else {
        format!("{{ path = {:?} }}", source)
    }
}

fn new(folder: &str) -> Result<(), String> {
    let name = match std::path::Path::new(folder).file_name().and_then(|name| name.to_str()) {
        Some(name) if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => {
            name
        }
        _ => return Err("the folder's name needs letters, digits, `-` or `_` only".to_string()),
    };
    let fail = |error: std::io::Error| format!("{}: {}", folder, error);
    std::fs::create_dir(folder).map_err(fail)?;
    std::fs::create_dir(format!("{}/src", folder)).map_err(fail)?;
    let manifest = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\ncabasa = {}\n",
        name,
        dependency()
    );
    std::fs::write(format!("{}/Cargo.toml", folder), manifest).map_err(fail)?;
    std::fs::write(format!("{}/src/main.rs", folder), MAIN).map_err(fail)?;
    std::fs::write(format!("{}/.gitignore", folder), "/target\n*.jsonl\n").map_err(fail)?;
    let set = if cfg!(windows) { "$env:ANTHROPIC_API_KEY = \"...\"" } else { "export ANTHROPIC_API_KEY=..." };
    println!("Made {}. Next:\n\n  cd {}\n  {}\n  cargo run", folder, folder, set);
    Ok(())
}

fn describe(kind: &str, data: &Json) -> String {
    let call = data.text("call");
    match kind {
        "start" => format!("{} on {}", data.text("agent"), data.text("model")),
        "shorten" => format!("replaced the conversation by notes: {}", line(data.text("text"), 160)),
        "user" => line(data.text("text"), 160),
        "reply" => {
            let used = data.get("used").cloned().unwrap_or(Json::Null);
            let mut out = format!("{} tokens, {}", used.count("tokens"), dollars(used.count("cost")));
            for block in data.get("blocks").and_then(|blocks| blocks.as_array()).unwrap_or(&Vec::new()).iter() {
                let text = if block.text("text").is_empty() {
                    block.at("opaque.text").and_then(|t| t.as_str())
                } else {
                    block.get("text").and_then(|t| t.as_str())
                };
                if let Some(text) = text {
                    out.push_str(&format!("\n             {}", line(text, 160)));
                }
                if !block.text("tool").is_empty() {
                    let input = match block.get("input") {
                        Some(input) => input.to_string(),
                        None => block.text("raw").to_string(),
                    };
                    out.push_str(&format!("\n             {} {}", line(block.text("tool"), 64), line(&input, 160)));
                }
            }
            out
        }
        "fail" | "correct" => line(data.text("why"), 160),
        "rule" => format!("{} {}: {}", call, data.text("verdict"), line(data.text("because"), 160)),
        "approve" => format!("{} by {}", call, line(data.text("by"), 64)),
        "reject" => format!("{} by {}: {}", call, line(data.text("by"), 64), line(data.text("because"), 160)),
        "begin" => format!("{} {}", call, line(data.text("tool"), 64)),
        "finish" => {
            let word = if data.get("is_error") == Some(&Json::Bool(true)) { " failed" } else { "" };
            format!("{}{}: {}", call, word, line(data.text("content"), 160))
        }
        "end" => data.text("status").to_string(),
        _ => call.to_string(),
    }
}

fn show(path: &str) -> Result<(), String> {
    for record in Journal::read(path, &key())?.iter() {
        if record.kind.as_str() != "turn" {
            println!(
                "{} {:>3} {:<7} {}",
                clock(record.time),
                record.number,
                record.kind,
                describe(&record.kind, &record.data)
            );
        }
    }
    Ok(())
}

fn verify(path: &str) -> Result<(), String> {
    let records = Journal::read(path, &key())?;
    let state = cabasa::state::State::replay(&records)?;
    let used = state.used();
    println!("{} records. Every hash fits, and every step was allowed.", records.len());
    println!("Used {} turns, {} calls, {} tokens and {}.", used.turns, used.calls, used.tokens, dollars(used.cost));
    // Whoever cuts records off the end leaves a journal that is still right, so the last hash has to be
    // compared with a copy kept elsewhere.
    println!("Last hash: {}", records.last().map(|record| record.hash.as_str()).unwrap_or("none"));
    for record in records.iter() {
        let child = record.data.at("journal.path").and_then(|path| path.as_str()).unwrap_or("");
        if child.is_empty() {
            continue;
        }
        let child = cabasa::journal::beside_of(path, child);
        let head = record.data.at("journal.head").and_then(|head| head.as_str()).unwrap_or("");
        println!("\nSub-agent of call {}: {}", record.data.text("call"), child);
        match Journal::read(&child, &key())?.last() {
            Some(last) if last.hash.as_str() == head => verify(&child)?,
            _ => return Err(format!("{} isn't the one that this run recorded", child)),
        }
    }
    Ok(())
}

/// How long ago, for a person.
fn ago(time: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_secs()).unwrap_or(0);
    match now.saturating_sub(time / 1000) {
        seconds if seconds < 120 => format!("{} s ago", seconds),
        seconds if seconds < 7_200 => format!("{} min ago", seconds / 60),
        seconds if seconds < 172_800 => format!("{} h ago", seconds / 3_600),
        seconds => format!("{} days ago", seconds / 86_400),
    }
}

fn runs(folder: &str) -> Result<(), String> {
    let (mut count, mut cost, mut calls) = (0, 0, 0);
    for run in review::runs(folder, &key())?.iter() {
        count += 1;
        match run {
            Ok(run) => {
                cost += run.used.cost;
                calls += run.waiting.len();
                let used = format!("{} turns, {} tokens, {}", run.used.turns, run.used.tokens, dollars(run.used.cost));
                println!(
                    "{:<11} {}  {}  {}  {}",
                    ago(run.time),
                    run.path,
                    line(&run.agent, 40),
                    used,
                    line(&run.status, 100)
                );
            }
            Err(why) => println!("{:<11} {}", "broken", line(why, 300)),
        }
    }
    println!("{} runs, {} in all, {} calls wait for a person.", count, dollars(cost), calls);
    Ok(())
}

fn waiting(path: &str) -> Result<(), String> {
    if std::path::Path::new(path).is_dir() {
        for run in review::runs(path, &key())?.into_iter().flatten().filter(|run| !run.waiting.is_empty()) {
            println!("{}  {}, {}", run.path, line(&run.agent, 40), ago(run.time));
            waiting(&run.path)?;
        }
        return Ok(());
    }
    let calls = review::waiting(path, &key())?;
    if calls.is_empty() {
        println!("Nothing waits.");
    }
    for call in calls.iter() {
        let input = match &call.input {
            Ok(input) => input.to_string(),
            Err(raw) => raw.clone(),
        };
        // The whole input, since someone decides on it.
        println!(
            "{}  {}\n     input: {}\n     why:   {}",
            call.key,
            call.tool,
            line(&input, usize::MAX),
            line(&call.because, usize::MAX)
        );
        if matches!(call.stage, Stage::Unknown | Stage::Started) {
            println!("     It was started before. Approving it runs it again.");
        }
    }
    Ok(())
}

fn trace(path: &str, url: Option<&str>) -> Result<(), String> {
    let body = cabasa::trace::otlp(path, &key())?.to_string();
    let url = match url {
        Some(url) => url,
        None => {
            println!("{}", body);
            return Ok(());
        }
    };
    let fail = |error: HttpError| error.to_string();
    let url = Url::parse(&format!("{}/v1/traces", url.trim_end_matches('/'))).map_err(fail)?;
    let extra = std::env::var("OTEL_EXPORTER_OTLP_HEADERS").unwrap_or(String::new());
    let mut headers = vec![("Content-Type", "application/json")];
    headers.extend(extra.split(',').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.trim(), value)));
    let client = Client::new();
    let mut response = client.request("POST", &url, &headers, &body).map_err(fail)?;
    if response.status >= 300 {
        let why = response.body(10_000).unwrap_or(String::new());
        return Err(format!("the collector answered HTTP {}: {}", response.status, line(&why, 500)));
    }
    println!("Sent.");
    Ok(())
}

fn login(url: &str, id: &str) -> Result<(), String> {
    cabasa::login(url, id, &|page| {
        println!("Open this in your browser on this machine, and allow it there:\n\n  {}\n", page)
    })?;
    println!("Signed in. Agents of this user can now use {} with `signed_in`.", url);
    Ok(())
}

fn run(args: &[&str]) -> Result<(), String> {
    match args {
        ["new", folder] => new(folder),
        ["show", path] => show(path),
        ["verify", path] => verify(path),
        ["waiting", path] => waiting(path),
        ["runs", folder] => runs(folder),
        ["login", url] => login(url, ""),
        ["login", url, id] => login(url, id),
        ["trace", path] => trace(path, None),
        ["trace", path, url] => trace(path, Some(url)),
        ["approve", path, call] => {
            review::approve(path, &key(), call, &user())?;
            println!("Approved {}. It runs when the agent resumes.", call);
            Ok(())
        }
        ["reject", path, call, why @ ..] => {
            review::reject(path, &key(), call, &user(), &why.join(" "))?;
            println!("Rejected {}. The model hears of it when the agent resumes.", call);
            Ok(())
        }
        [] | ["help"] | ["--help"] | ["-h"] => {
            print!("{}", HELP);
            Ok(())
        }
        ["version"] | ["--version"] => {
            println!("cabasa {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(format!("unknown command\n\n{}", HELP)),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|arg| arg.as_str()).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("cabasa: {}", why);
            ExitCode::FAILURE
        }
    }
}
