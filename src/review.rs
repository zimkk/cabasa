//! Looks at a paused run and answers its calls, with no need of the agent that made it.

use crate::journal::Journal;
use crate::json::Json;
use crate::state::{Call, State};
use cabasa_kernel::Stage;

/// The calls in a journal that wait for a person. Those that a crash cut off wait too.
pub fn waiting(path: &str, key: &str) -> Result<Vec<Call>, String> {
    let state = State::replay(&Journal::read(path, key)?)?;
    let mut all = Vec::new();
    for call in state.calls.iter() {
        let is_cut_off = matches!(call.stage, Stage::Started) && !call.is_repeatable;
        if is_cut_off || matches!(call.stage, Stage::Waiting | Stage::Unknown) {
            all.push(call.clone());
        }
    }
    Ok(all)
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
