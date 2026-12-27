//! Looks at a paused run and answers its calls, with no need of the agent that made it.

use crate::journal::Journal;
use crate::json::Json;
use crate::state::{Call, State};
use cabasa_kernel::Amount;
use cabasa_kernel::Stage;

/// The calls in a journal that wait for a person. Those that a crash cut off wait too.
pub fn waiting(path: &str, key: &str) -> Result<Vec<Call>, String> {
    Ok(waiting_in(&State::replay(&Journal::read(path, key)?)?))
}

/// One run of a folder.
#[derive(Clone)]
pub struct Overview {
    pub path: String,
    pub agent: String,
    /// `done`, `waiting`, `open`, or why it stopped. An open run is going on, or its process has ended.
    pub status: String,
    /// When its latest step was, in milliseconds since 1970.
    pub time: u64,
    /// All that it used so far.
    pub used: Amount,
    pub waiting: Vec<Call>,
}

fn overview(path: &str, key: &str) -> Result<Overview, String> {
    let records = Journal::read(path, key)?;
    let state = State::replay(&records)?;
    let waiting = waiting_in(&state);
    let last = records.last().ok_or(format!("{} is empty", path))?;
    let status = match last.kind.as_str() {
        "end" if waiting.is_empty() => last.data.text("status").to_string(),
        _ if state.waiting().is_empty() => "open".to_string(),
        _ => "waiting".to_string(),
    };
    Ok(Overview {
        path: path.to_string(),
        agent: state.agent.clone(),
        status: status,
        time: last.time,
        used: state.used(),
        waiting: waiting,
    })
}

/// All runs with a journal in this folder, the latest first, without those of sub-agents. A journal that can't be
/// read, or that was changed, gives an error in its place.
pub fn runs(folder: &str, key: &str) -> Result<Vec<Result<Overview, String>>, String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|error| format!("{}: {}", folder, error))? {
        let entry = entry.map_err(|error| format!("{}: {}", folder, error))?;
        if let Some(name) = entry.file_name().to_string_lossy().strip_suffix(".jsonl") {
            names.push(name.to_string());
        }
    }
    let known: std::collections::HashSet<String> = names.iter().cloned().collect();
    let mut all = Vec::new();
    for name in names.iter() {
        // A sub-agent's file is named after its caller's.
        let is_child = name.match_indices('.').any(|(at, _)| known.contains(&name[..at]));
        if !is_child {
            all.push(overview(&format!("{}/{}.jsonl", folder.trim_end_matches('/'), name), key));
        }
    }
    all.sort_by_key(|one| std::cmp::Reverse(one.as_ref().map(|one| one.time).unwrap_or(u64::MAX)));
    Ok(all)
}

fn waiting_in(state: &State) -> Vec<Call> {
    let mut all = Vec::new();
    for call in state.calls.iter() {
        let is_cut_off = matches!(call.stage, Stage::Started) && !call.is_repeatable;
        if is_cut_off || matches!(call.stage, Stage::Waiting | Stage::Unknown) {
            all.push(call.clone());
        }
    }
    all
}

fn answer(path: &str, key: &str, call: &str, kind: &str, by: &str, because: &str) -> Result<(), String> {
    // Holding the file's lock shows that no process still runs the call.
    let mut journal = Journal::open_keyed(path, key)?;
    let mut state = State::replay(journal.records())?;
    let mut steps = Vec::new();
    if state.calls.iter().any(|known| known.key.as_str() == call && matches!(known.stage, Stage::Started)) {
        steps.push(("lose", Json::object(vec![("call", Json::str(call))])));
    }
    let mut data = vec![("call", Json::str(call)), ("by", Json::str(by))];
    if kind == "reject" {
        data.push(("because", Json::str(if because.is_empty() { "A person said no." } else { because })));
    }
    steps.push((kind, Json::object(data)));
    for (kind, data) in steps {
        state.apply(kind, &data)?;
        journal.append(kind, data, true)?;
    }
    Ok(())
}

/// Lets a call run when the agent resumes.
pub fn approve(path: &str, key: &str, call: &str, by: &str) -> Result<(), String> {
    answer(path, key, call, "approve", by, "")
}

/// Refuses a call. The model is told why.
pub fn reject(path: &str, key: &str, call: &str, by: &str, because: &str) -> Result<(), String> {
    answer(path, key, call, "reject", by, because)
}
