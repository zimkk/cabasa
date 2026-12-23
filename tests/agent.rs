//! Runs of an agent whose model follows a script.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cabasa::json::Json;
use cabasa::model::{Block, Message, ModelError, Price, Reply, Stop, Usage};
use cabasa::state::State;
use cabasa::{Agent, Answer, Event, Journal, Limits, Outcome, Policy, Script, Status, Tool, review};

fn folder(name: &str) -> String {
    let path = std::env::temp_dir().join(format!("cabasa-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path.to_str().unwrap().to_string()
}

fn counter() -> (Arc<AtomicU64>, Tool) {
    let count = Arc::new(AtomicU64::new(0));
    let inner = count.clone();
    let tool = Tool::write("pay", "Pays someone.").integer("dollars", "How much").runs(move |_| {
        inner.fetch_add(1, Ordering::SeqCst);
        Ok("paid".to_string())
    });
    (count, tool)
}

fn answers(messages: &[Message]) -> Vec<(String, bool)> {
    let mut all = Vec::new();
    for block in messages.last().unwrap().blocks.iter() {
        if let Block::Answer { content, is_error, .. } = block {
            all.push((content.clone(), *is_error));
        }
    }
    all
}

fn why(outcome: &Outcome) -> String {
    match &outcome.status {
        Status::Stopped(why) => why.clone(),
        other => panic!("expected a stop, found {:?}", other),
    }
}

#[test]
fn a_tool_call_and_its_answer() {
    let model = Arc::new(Script::new().calls(&[("a", "double", r#"{"n":21}"#)]).says("It is 42."));
    let double = Tool::read("double", "Doubles.")
        .integer("n", "A number")
        .runs(|input| Ok((input.get("n").unwrap().as_i64().unwrap() * 2).to_string()));
    let agent = Agent::with(model.clone()).tool(double).build().unwrap();
    let outcome = agent.run("Double 21").unwrap();
    assert!(outcome.is_done());
    assert_eq!(outcome.text, "It is 42.");
    assert_eq!((outcome.used.turns, outcome.used.calls, outcome.used.tokens), (2, 1, 240));
    assert_eq!(answers(&model.seen()[1]), vec![("42".to_string(), false)]);
}

#[test]
fn bad_calls_never_reach_the_tool() {
    let model = Arc::new(
        Script::new()
            .calls(&[
                ("a", "pay", r#"{"dollars":"ten"}"#),
                ("b", "pay", "{oops"),
                ("c", "steal", "{}"),
                ("d", "pay", "{}"),
            ])
            .says("Sorry."),
    );
    let (count, pay) = counter();
    let agent = Agent::with(model.clone()).tool(pay).policy(Policy::new().allow("*")).build().unwrap();
    assert!(agent.run("Pay").unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let answers = answers(&model.seen()[1]);
    assert_eq!(answers.len(), 4);
    assert!(answers.iter().all(|(_, is_error)| *is_error));
    assert!(answers[0].0.contains("expected integer, found string"), "{}", answers[0].0);
    assert!(answers[1].0.contains("isn't valid JSON"));
    assert!(answers[2].0.contains("no tool `steal`"));
}

#[test]
fn a_write_waits_for_a_person_in_another_process() {
    let path = format!("{}/run.jsonl", folder("pause"));
    let (count, pay) = counter();
    let first =
        Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":10}"#)])).tool(pay.clone()).build().unwrap();
    let outcome = first.start(Journal::create(&path).unwrap()).unwrap().say("Pay 10").unwrap();
    let waiting = match outcome.status {
        Status::Paused(calls) => calls,
        other => panic!("{:?}", other),
    };
    assert_eq!((waiting.len(), waiting[0].key.as_str(), waiting[0].tool.as_str()), (1, "1.1", "pay"));
    assert_eq!(count.load(Ordering::SeqCst), 0);

    // Resuming changes nothing while nobody has answered.
    let model = Arc::new(Script::new().says("Paid."));
    let second = Agent::with(model.clone()).tool(pay).build().unwrap();
    let outcome = second.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap();
    assert!(matches!(outcome.status, Status::Paused(_)));
    assert!(model.seen().is_empty());

    assert_eq!(review::waiting(&path, "").unwrap().len(), 1);
    assert!(review::approve(&path, "", "9.9", "dana").is_err());
    review::approve(&path, "", "1.1", "dana").unwrap();
    assert!(review::approve(&path, "", "1.1", "dana").is_err(), "a call is approved once");
    let outcome = second.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap();
    assert_eq!(outcome.text, "Paid.");
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // Everything is in the journal, and it adds up again.
    let state = State::replay(&Journal::read(&path, "").unwrap()).unwrap();
    assert_eq!(state.used().calls, 1);
    assert_eq!(state.text(), "Paid.");
}

#[test]
fn a_rejection_tells_the_model_why() {
    let model = Arc::new(Script::new().calls(&[("a", "pay", r#"{"dollars":10}"#)]).says("All right."));
    let (count, pay) = counter();
    let agent = Agent::with(model.clone())
        .tool(pay)
        .approver(|_| Answer::Reject("dana".to_string(), "Too much.".to_string()))
        .build()
        .unwrap();
    assert!(agent.run("Pay 10").unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert_eq!(answers(&model.seen()[1]), vec![("Not run. Too much.".to_string(), true)]);
}

#[test]
fn a_stricter_policy_holds_after_a_pause() {
    let path = format!("{}/run.jsonl", folder("stricter"));
    let (count, pay) = counter();
    let agent =
        Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":10}"#)])).tool(pay.clone()).build().unwrap();
    agent.start(Journal::create(&path).unwrap()).unwrap().say("Pay 10").unwrap();
    review::approve(&path, "", "1.1", "dana").unwrap();
    let agent = Agent::new(Script::new().says("No.")).tool(pay).policy(Policy::new().deny("pay")).build().unwrap();
    assert!(agent.start(Journal::open(&path).unwrap()).unwrap().resume().unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn limits_on_calls_hold_within_one_turn() {
    let five: Vec<(&str, &str, &str)> =
        ["a", "b", "c", "d", "e"].iter().map(|id| (*id, "pay", r#"{"dollars":1}"#)).collect();
    // The run's own limit.
    let (count, pay) = counter();
    let model = Arc::new(Script::new().calls(&five).says("Done."));
    let agent = Agent::with(model.clone())
        .tool(pay)
        .policy(Policy::new().allow("pay"))
        .limits(Limits::new().tool_calls(3))
        .build()
        .unwrap();
    assert_eq!(agent.run("Go").unwrap().used.calls, 3);
    assert_eq!(count.load(Ordering::SeqCst), 3);
    assert!(answers(&model.seen()[1])[3].0.contains("limit on tool calls"));
    // The policy's cap on one tool.
    let (count, pay) = counter();
    let agent = Agent::new(Script::new().calls(&five).calls(&five).says("Done."))
        .tool(pay)
        .policy(Policy::new().allow("pay").max_calls("pay", 2))
        .build()
        .unwrap();
    assert!(agent.run("Go").unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_loop_ends_at_its_limits() {
    let mut script = Script::new();
    for _ in 0..20 {
        script = script.calls(&[("a", "look", "{}")]);
    }
    let look = Tool::read("look", "Looks.").runs(|_| Ok("nothing".to_string()));
    let agent = Agent::new(script).tool(look).limits(Limits::new().turns(5)).build().unwrap();
    let outcome = agent.run("Look forever").unwrap();
    assert!(why(&outcome).contains("limit on turns"));
    assert_eq!(outcome.used.turns, 5);
}

#[test]
fn a_request_that_could_cost_too_much_is_not_sent() {
    let price = Price { input: 4_000_000, output: 20_000_000, cache_read: 200_000, cache_write: 5_000_000 };
    let model = Arc::new(Script::new().price(price).says("Hi."));
    let agent = Agent::with(model.clone()).limits(Limits::new().dollars(0.001)).build().unwrap();
    assert!(why(&agent.run("Hello").unwrap()).contains("limit on cost"));
    assert!(model.seen().is_empty());
    // A limit that can't be kept is refused at once.
    assert!(Agent::new(Script::new()).limits(Limits::new().dollars(1.0)).build().is_err());
}

#[test]
fn reads_run_together_and_writes_do_not() {
    let slow = |tool: Tool, log: Arc<Mutex<Vec<(Instant, Instant)>>>| {
        tool.runs(move |_| {
            let begun = Instant::now();
            std::thread::sleep(Duration::from_millis(100));
            log.lock().unwrap().push((begun, Instant::now()));
            Ok(String::new())
        })
    };
    let overlaps = |log: &Arc<Mutex<Vec<(Instant, Instant)>>>| {
        let mut log = log.lock().unwrap().clone();
        log.sort();
        log.windows(2).filter(|pair| pair[1].0 < pair[0].1).count()
    };
    let calls = [("a", "t", "{}"), ("b", "t", "{}"), ("c", "t", "{}")];
    for (tool, expected) in [(Tool::read("t", ""), 2), (Tool::write("t", ""), 0)] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let agent = Agent::new(Script::new().calls(&calls).says("Done."))
            .tool(slow(tool, log.clone()))
            .policy(Policy::new().allow("*"))
            .build()
            .unwrap();
        agent.run("Go").unwrap();
        assert_eq!(overlaps(&log), expected);
    }
}

#[test]
fn a_sub_agent_spends_from_its_caller() {
    let path = format!("{}/run.jsonl", folder("sub"));
    let helper = Agent::new(Script::new().says("Paris.")).name("helper").build().unwrap();
    let share = Limits::new().turns(3).tokens(10_000).tool_calls(2);
    let model =
        Arc::new(Script::new().calls(&[("a", "ask_helper", r#"{"task":"Capital of France?"}"#)]).says("Paris."));
    let agent =
        Agent::with(model.clone()).tool(Tool::agent("ask_helper", "Asks a helper.", helper, share)).build().unwrap();
    let outcome = agent.start(Journal::create(&path).unwrap()).unwrap().say("Capital of France?").unwrap();
    assert_eq!(answers(&model.seen()[1]), vec![("Paris.".to_string(), false)]);
    assert_eq!((outcome.used.turns, outcome.used.calls, outcome.used.tokens), (3, 1, 360));

    let child = path.replace(".jsonl", ".1.1-1.jsonl");
    let records = Journal::read(&child, "").unwrap();
    let limits = records[0].data.get("limits").unwrap().clone();
    assert_eq!((limits.count("turns"), limits.count("tokens"), limits.count("calls")), (3, 10_000, 2));
}

#[test]
fn a_sub_agent_can_not_pass_its_callers_limits() {
    let look = Tool::read("look", "Looks.").runs(|_| Ok("nothing".to_string()));
    let mut script = Script::new();
    for _ in 0..50 {
        script = script.calls(&[("a", "look", "{}")]);
    }
    let helper = Agent::new(script).tool(look).build().unwrap();
    let agent = Agent::new(Script::new().calls(&[("a", "help", r#"{"task":"Look"}"#)]).says("Done."))
        .tool(Tool::agent("help", "Helps.", helper, Limits::new().turns(1000)))
        .limits(Limits::new().turns(6))
        .build()
        .unwrap();
    assert_eq!(agent.run("Go").unwrap().used.turns, 6);
}

#[test]
fn a_sub_agent_keeps_its_own_limits_too() {
    let look = Tool::read("look", "Looks.").runs(|_| Ok("nothing".to_string()));
    let mut script = Script::new();
    for _ in 0..50 {
        script = script.calls(&[("a", "look", "{}")]);
    }
    let helper = Agent::new(script).tool(look).limits(Limits::new().turns(2)).build().unwrap();
    let agent = Agent::new(Script::new().calls(&[("a", "help", r#"{"task":"Look"}"#)]).says("Done."))
        .tool(Tool::agent("help", "Helps.", helper, Limits::new().turns(20)))
        .build()
        .unwrap();
    let outcome = agent.run("Go").unwrap();
    assert!(outcome.is_done());
    assert_eq!(outcome.used.turns, 4);
}

/// Money can't be limited where a price is missing, and that shows when the agent is built.
#[test]
fn a_sub_agent_without_a_price_breaks_a_limit_on_cost() {
    let price = Price { input: 1, output: 1, cache_read: 1, cache_write: 1 };
    let helper = || Agent::new(Script::new()).build().unwrap();
    let priced = || Agent::new(Script::new().price(price));
    let tool = |share: Limits| Tool::agent("help", "", helper(), share);
    assert!(priced().tool(tool(Limits::new())).limits(Limits::new().dollars(1.0)).build().is_err());
    assert!(priced().tool(tool(Limits::new().dollars(1.0))).build().is_err());
    assert!(priced().tool(tool(Limits::new())).build().is_ok());
}

#[test]
fn a_sub_agent_asks_its_callers_approver() {
    let (count, pay) = counter();
    let helper =
        Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":1}"#)]).says("Paid.")).tool(pay).build().unwrap();
    let agent = Agent::new(Script::new().calls(&[("a", "help", r#"{"task":"Pay"}"#)]).says("Done."))
        .tool(Tool::agent("help", "Helps.", helper, Limits::new()))
        .approver(|call| {
            assert_eq!(call.tool, "pay");
            Answer::Approve("dana".to_string())
        })
        .build()
        .unwrap();
    assert!(agent.run("Go").unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn an_answer_fits_its_schema_or_the_run_says_so() {
    let schema = Json::parse(
        r#"{"type":"object","properties":{"city":{"type":"string"}},"required":["city"],"additionalProperties":false}"#,
    )
    .unwrap();
    let agent = Agent::new(Script::new().says(r#"{"city":"Paris"}"#)).output(schema.clone()).build().unwrap();
    assert_eq!(agent.run("Capital?").unwrap().json.unwrap().text("city"), "Paris");
    let agent = Agent::new(Script::new().says(r#"{"town":"Paris"}"#)).output(schema).build().unwrap();
    let outcome = agent.run("Capital?").unwrap();
    assert!(why(&outcome).contains("doesn't fit its schema"));
    assert!(outcome.json.is_none());
}

fn overloaded() -> Result<Reply, ModelError> {
    Err(ModelError {
        message: "HTTP 529: overloaded".to_string(),
        is_temporary: true,
        wait_seconds: Some(0),
        may_cost: false,
    })
}

#[test]
fn passing_failures_are_retried_and_others_are_not() {
    let agent = Agent::new(Script::new().then(overloaded()).then(overloaded()).says("Hi.")).build().unwrap();
    let outcome = agent.run("Hello").unwrap();
    assert_eq!((outcome.text.as_str(), outcome.used.turns), ("Hi.", 1));

    let agent = Agent::new(Script::new().then(overloaded()).then(overloaded()).says("Hi.")).retries(1).build().unwrap();
    assert!(why(&agent.run("Hello").unwrap()).contains("529"));

    let bad =
        ModelError { message: "HTTP 400: no".to_string(), is_temporary: false, wait_seconds: None, may_cost: false };
    let agent = Agent::new(Script::new().then(Err(bad)).says("Hi.")).build().unwrap();
    assert!(why(&agent.run("Hello").unwrap()).contains("400"));
}

#[test]
fn a_call_from_an_answer_that_was_cut_off_is_not_run() {
    let (count, pay) = counter();
    for stop in [Stop::Length, Stop::Refusal, Stop::End, Stop::Other("odd".to_string())] {
        let reply = Reply {
            blocks: vec![Block::Call {
                id: "a".to_string(),
                name: "pay".to_string(),
                input: Json::parse(r#"{"dollars":1}"#).map_err(|_| String::new()),
            }],
            stop: stop,
            usage: Usage::default(),
        };
        let agent = Agent::new(Script::new().then(Ok(reply)))
            .tool(pay.clone())
            .policy(Policy::new().allow("*"))
            .build()
            .unwrap();
        agent.run("Pay").unwrap();
    }
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn a_conversation_goes_on() {
    let model = Arc::new(Script::new().says("Hi, Dana.").says("Dana."));
    let agent = Agent::with(model.clone()).build().unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    run.say("I am Dana.").unwrap();
    assert_eq!(run.say("Who am I?").unwrap().text, "Dana.");
    assert_eq!(model.seen()[1].len(), 3);
}

#[test]
fn events_tell_the_story() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let inner = log.clone();
    let agent = Agent::new(Script::new().calls(&[("a", "look", "{}")]).says("Done."))
        .tool(Tool::read("look", "Looks.").runs(|_| Ok("x".to_string())))
        .on_event(move |_, event| {
            inner.lock().unwrap().push(match event {
                Event::Text(text) => format!("text {}", text),
                Event::Retrying { .. } => "retry".to_string(),
                Event::Replied { .. } => "replied".to_string(),
                Event::Decided { verdict, .. } => format!("decided {}", verdict),
                Event::Began { tool, .. } => format!("began {}", tool),
                Event::Finished { content, .. } => format!("finished {}", content),
            });
        })
        .build()
        .unwrap();
    agent.run("Go").unwrap();
    let log = log.lock().unwrap().clone();
    assert_eq!(log, ["replied", "decided allow", "began look", "finished x", "text Done.", "replied"]);
}

#[test]
fn long_results_are_cut_at_a_whole_character() {
    let model = Arc::new(Script::new().calls(&[("a", "look", "{}")]).says("Done."));
    let agent = Agent::with(model.clone())
        .tool(Tool::read("look", "Looks.").runs(|_| Ok("é".repeat(100))))
        .max_tool_output(11)
        .build()
        .unwrap();
    agent.run("Go").unwrap();
    assert!(answers(&model.seen()[1])[0].0.starts_with("ééééé\n[cut off"));
}

#[test]
fn a_changed_journal_is_refused() {
    let folder = folder("tamper");
    let path = format!("{}/run.jsonl", folder);
    let (_, pay) = counter();
    let agent = Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":10}"#)])).tool(pay).build().unwrap();
    let mut run = agent.start(Journal::create_keyed(&path, "secret").unwrap()).unwrap();
    assert!(Journal::open_keyed(&path, "secret").is_err(), "only one process has it open");
    run.say("Pay 10").unwrap();
    drop(run);
    let whole = std::fs::read_to_string(&path).unwrap();
    assert!(Journal::read(&path, "secret").is_ok());
    assert!(Journal::read(&path, "guess").is_err());
    assert!(Journal::read(&path, "").is_err());

    std::fs::write(&path, whole.replace("\"dollars\":10", "\"dollars\":99")).unwrap();
    assert!(Journal::read(&path, "secret").unwrap_err().contains("changed"));
    // A record taken out, and two swapped.
    let lines: Vec<&str> = whole.lines().collect();
    std::fs::write(&path, [&lines[..2], &lines[3..]].concat().join("\n") + "\n").unwrap();
    assert!(Journal::read(&path, "secret").is_err());
    // Half a record at the end is what a crash leaves, and it is cut off.
    std::fs::write(&path, format!("{}{}", whole, &lines[1][..lines[1].len() / 2])).unwrap();
    assert_eq!(Journal::open_keyed(&path, "secret").unwrap().records().len(), lines.len());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), whole);
}

/// Someone who has the key, or a journal without one, can still not make a run that breaks the rules.
#[test]
fn a_journal_that_skips_the_approval_is_refused() {
    let path = format!("{}/run.jsonl", folder("skip"));
    let (_, pay) = counter();
    let agent = Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":10}"#)]).says("Done."))
        .tool(pay)
        .approver(|_| Answer::Approve("dana".to_string()))
        .build()
        .unwrap();
    agent.start(Journal::create(&path).unwrap()).unwrap().say("Pay 10").unwrap();
    let mut records = Journal::read(&path, "").unwrap();
    assert!(State::replay(&records).is_ok());
    records.retain(|record| record.kind != "approve");
    let error = State::replay(&records).err().unwrap();
    assert!(error.contains("begin") && error.contains("can't take this step"), "{}", error);
}

#[test]
fn builds_refuse_what_can_not_work() {
    let tool = |name: &str| Tool::read(name, "").runs(|_| Ok(String::new()));
    assert!(Agent::new(Script::new()).tool(tool("two words")).build().is_err());
    assert!(Agent::new(Script::new()).tool(tool("a")).tool(tool("a")).build().is_err());
    assert!(Agent::new(Script::new()).tool(Tool::read("a", "")).build().is_err());
}
