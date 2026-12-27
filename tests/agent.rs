//! Runs of an agent whose model follows a script.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cabasa::json::Json;
use cabasa::model::{Block, Message, Model, ModelError, Price, Reply, Request, Stop, Usage};
use cabasa::state::State;
use cabasa::{
    Agent, Answer, Attachment, Backup, Budget, Decision, Event, Journal, Limits, Outcome, Policy, Script, Status, Tool,
    review, trace,
};

fn folder(name: &str) -> String {
    let path = std::env::temp_dir().join(format!("cabasa-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path.to_str().unwrap().to_string()
}

fn unpriced() -> cabasa::OpenAi {
    cabasa::OpenAi::new("http://localhost/v1", "local", "")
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
    assert!(Agent::new(unpriced()).limits(Limits::new().dollars(1.0)).build().is_err());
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
    // It got half of the five turns that were left, so its caller still has room for an answer.
    let outcome = agent.run("Go").unwrap();
    assert!(outcome.is_done());
    assert_eq!(outcome.used.turns, 5);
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
    let helper = || Agent::new(unpriced()).build().unwrap();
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
    let agent = Agent::new(Script::new().says(r#"{"town":"Paris"}"#)).output(schema).corrections(0).build().unwrap();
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
                _ => "other".to_string(),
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

/// Usage as of a long conversation.
fn long(text: &str, tokens: u64) -> Result<Reply, ModelError> {
    let usage = Usage { input: tokens, output: 10, cache_read: 0, cache_write: 0, fees: 0 };
    Ok(Reply { blocks: vec![Block::Text(text.to_string())], stop: Stop::End, usage: usage })
}

#[test]
fn a_long_conversation_is_replaced_by_notes() {
    let path = format!("{}/run.jsonl", folder("shorten"));
    let model = Arc::new(Script::new().then(long("One.", 9_000)).says("Dana wants tea.").says("Two.").says("Three."));
    let agent = Agent::with(model.clone()).shorten_at(5_000).build().unwrap();
    {
        let mut run = agent.start(Journal::create(&path).unwrap()).unwrap();
        run.say("I am Dana").unwrap();
        let outcome = run.say("Tea?").unwrap();
        assert_eq!((outcome.text.as_str(), outcome.used.turns), ("Two.", 3));
    }
    let seen = model.seen();
    // The notes are asked for after all that came before, and then stand for it.
    assert_eq!((seen[1].len(), seen[2].len()), (4, 2));
    assert_eq!(seen[1][..3], [seen[0].clone(), seen[1][1..3].to_vec()].concat()[..]);
    assert!(format!("{:?}", seen[2][0]).contains("Dana wants tea."));
    assert_eq!(seen[2][1], Message::user("Tea?"));
    // Another process reads the same from the journal.
    agent.start(Journal::at(&path).unwrap()).unwrap().say("More?").unwrap();
    assert_eq!(model.seen()[3][..2], seen[2][..]);
    assert_eq!(model.seen()[3].len(), 4);
}

#[test]
fn notes_after_a_tool_call_leave_no_loose_ends() {
    let call = Block::Call {
        id: "a".to_string(),
        name: "pay".to_string(),
        input: Json::parse(r#"{"dollars":1}"#).map_err(|_| String::new()),
    };
    let usage = Usage { input: 9_000, output: 10, cache_read: 0, cache_write: 0, fees: 0 };
    let model = Arc::new(
        Script::new()
            .then(Ok(Reply { blocks: vec![call], stop: Stop::Tools, usage: usage }))
            // It calls a tool where it should write notes. The call isn't run, and it is asked again.
            .calls(&[("b", "pay", r#"{"dollars":1}"#)])
            .says("Counted once.")
            .says("Done."),
    );
    let (count, tool) = counter();
    let agent = Agent::with(model.clone()).tool(tool).policy(Policy::new().allow("*")).shorten_at(5_000).build();
    assert_eq!(agent.unwrap().run("Go").unwrap().text, "Done.");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    // The answer to a call mustn't stand without its call.
    assert_eq!(model.seen()[3].len(), 1);
}

/// Goes on for as long as someone reads.
struct Endless;

impl Model for Endless {
    fn name(&self) -> String {
        "endless".to_string()
    }

    fn price(&self, _: u64) -> Option<Price> {
        None
    }

    fn send(&self, _: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        while on_text("la ") {
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(ModelError { message: "stopped".to_string(), is_temporary: true, wait_seconds: None, may_cost: true })
    }
}

#[test]
fn a_run_can_be_stopped_from_another_thread() {
    let agent = Agent::new(Endless).build().unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    let stopper = run.stopper();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        stopper.stop();
    });
    assert_eq!(why(&run.say("Sing").unwrap()), "someone stopped the run");
    thread.join().unwrap();

    // The time limit cuts an answer off too, and one stop ends one `say` only.
    let agent = Agent::new(Endless).limits(Limits::new().seconds(1)).build().unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    run.stopper().stop();
    assert_eq!(why(&run.say("Sing").unwrap()), "someone stopped the run");
    assert_eq!(why(&run.resume().unwrap()), "the time is up");
}

#[test]
fn a_stop_reaches_sub_agents_and_open_calls_can_be_dropped() {
    let helper = Agent::new(Endless).name("helper").build().unwrap();
    let calls = [("a", "helper", r#"{"task":"Sing"}"#), ("b", "pay", r#"{"dollars":1}"#)];
    let model = Arc::new(Script::new().calls(&calls).says("As you wish."));
    let (count, tool) = counter();
    let agent = Agent::with(model.clone())
        .tool(Tool::agent("helper", "Sings.", helper, Limits::new()))
        .tool(tool)
        .policy(Policy::new().allow("*"))
        .build()
        .unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    let stopper = run.stopper();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        stopper.stop();
    });
    assert_eq!(why(&run.say("Go").unwrap()), "someone stopped the run");
    assert!(run.say("Something else").is_err());
    run.reject_all("dana", "Never mind.").unwrap();
    assert_eq!(run.say("Something else").unwrap().text, "As you wish.");
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let seen = format!("{:?}", model.seen()[1]);
    assert!(seen.contains("someone stopped the run") && seen.contains("Not run. Never mind."));
}

#[test]
fn an_answer_without_a_count_uses_all_that_was_held() {
    let silent =
        || Ok(Reply { blocks: vec![Block::Text("Hm.".to_string())], stop: Stop::End, usage: Usage::default() });
    let agent = Agent::new(Script::new().then(silent()).then(silent()))
        .max_tokens(1_000)
        .limits(Limits::new().tokens(1_800))
        .build()
        .unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    assert!(run.say("Hello").unwrap().used.tokens > 1_000);
    assert_eq!(why(&run.say("Hello").unwrap()), "the limit on tokens leaves no room for another turn");
}

#[test]
fn a_wrong_answer_goes_back_to_the_model() {
    let path = format!("{}/run.jsonl", folder("correct"));
    let schema = Json::parse(r#"{"type":"object","properties":{"n":{"type":"integer"}},"required":["n"]}"#).unwrap();
    let model = Arc::new(
        Script::new().says("five").says(r#"{"n":5}"#).says(r#"{"n":6}"#).says(r#"{"n":7}"#).says("no").says("no"),
    );
    let agent = Agent::with(model.clone())
        .output(schema)
        .check(|text| if text.contains('5') { Err("5 is taken.".to_string()) } else { Ok(()) })
        .build()
        .unwrap();
    let mut run = agent.start(Journal::create(&path).unwrap()).unwrap();
    let outcome = run.say("A number?").unwrap();
    assert!(outcome.is_done());
    assert_eq!((outcome.json.unwrap().count("n"), outcome.used.turns), (6, 3));
    let last = |at: usize| format!("{:?}", model.seen()[at].last().unwrap().blocks);
    assert!(last(1).contains("isn't JSON"), "{}", last(1));
    assert!(last(2).contains("5 is taken."), "{}", last(2));

    // A new message has its own corrections, and the journal adds up with them.
    assert!(run.say("Another?").unwrap().is_done());
    let outcome = run.say("Another?").unwrap();
    assert!(matches!(outcome.status, Status::Stopped(_)));
    drop(run);
    assert_eq!(State::replay(&Journal::read(&path, "").unwrap()).unwrap().used().turns, 6);
}

#[test]
fn a_tool_that_hangs_does_not_hold_up_its_run() {
    let model = Arc::new(Script::new().calls(&[("a", "slow", "{}")]).says("Never mind."));
    let slow = Tool::read("slow", "Waits.").seconds(1).runs(|_| {
        std::thread::sleep(Duration::from_secs(20));
        Ok("late".to_string())
    });
    let begun = Instant::now();
    let agent = Agent::with(model.clone()).tool(slow).build().unwrap();
    assert!(agent.run("Go").unwrap().is_done());
    assert!(begun.elapsed() < Duration::from_secs(10));
    let answers = answers(&model.seen()[1]);
    assert!(answers[0].1 && answers[0].0.contains("no answer in 1 seconds"), "{}", answers[0].0);
}

/// Not in a Rattle build, where a panic ends the process.
#[test]
fn a_tool_with_a_time_limit_may_panic() {
    let model = Arc::new(Script::new().calls(&[("a", "broken", "{}")]).says("Never mind."));
    let broken = Tool::read("broken", "Breaks.").seconds(9).runs(|_| panic!("on purpose"));
    assert!(Agent::with(model.clone()).tool(broken).build().unwrap().run("Go").unwrap().is_done());
    let answers = answers(&model.seen()[1]);
    assert!(answers[0].1 && answers[0].0.contains("broke off"), "{}", answers[0].0);
}

#[test]
fn rules_in_code_only_make_the_policy_stricter() {
    let try_with = |policy: Policy, dollars: u64| {
        let (count, pay) = counter();
        let input = format!(r#"{{"dollars":{}}}"#, dollars);
        let model = Arc::new(Script::new().calls(&[("a", "pay", &input)]).says("."));
        let agent = Agent::with(model.clone())
            .tool(pay)
            .policy(policy)
            .rule(|call| {
                let dollars = call.input.as_ref().map(|input| input.count("dollars")).unwrap_or(0);
                if dollars > 100 { Some(Decision::deny("The till is closed.")) } else { None }
            })
            .rule(|_| Some(Decision::ask("Audit.")))
            .build()
            .unwrap();
        (agent.run("Pay").unwrap(), count.load(Ordering::SeqCst), model)
    };
    let (outcome, count, _) = try_with(Policy::new().allow("*"), 10);
    assert!(matches!(outcome.status, Status::Paused(_)) && count == 0);
    let (outcome, count, model) = try_with(Policy::new().allow("*"), 101);
    assert!(outcome.is_done() && count == 0);
    assert!(answers(&model.seen()[1])[0].0.contains("The till is closed."));
    // No rule here can lift a denial.
    let (outcome, count, _) = try_with(Policy::new().deny("*"), 10);
    assert!(outcome.is_done() && count == 0);
}

#[test]
fn a_backup_model_answers_when_the_first_fails() {
    let failure = |may_cost: bool| {
        Err(ModelError { message: "down".to_string(), is_temporary: false, wait_seconds: None, may_cost: may_cost })
    };
    let cheap = Price { input: 1, output: 9, cache_read: 1, cache_write: 1 };
    let dear = Price { input: 5, output: 5, cache_read: 0, cache_write: 1 };
    let model = Backup::new(Script::new().price(cheap).then(failure(false)))
        .then(Script::new().price(dear).says("a").says("b"));
    let price = model.price(0).unwrap();
    assert_eq!((price.input, price.output, price.cache_read), (5, 9, 1));
    let agent = Agent::new(model).build().unwrap();
    let mut run = agent.start(Journal::in_memory()).unwrap();
    assert_eq!(run.say("Hi").unwrap().text, "a");
    assert_eq!(run.say("Hi").unwrap().text, "b", "the first is passed over");

    // One that may have cost something is counted, and the next model gets a turn of its own.
    let agent =
        Agent::new(Backup::new(Script::new().then(failure(true))).then(Script::new().says("c"))).build().unwrap();
    let outcome = agent.run("Hi").unwrap();
    assert_eq!((outcome.text.as_str(), outcome.used.turns), ("c", 2));

    let agent = Agent::new(Backup::new(Script::new()).then(Script::new())).build().unwrap();
    assert!(why(&agent.run("Hi").unwrap()).contains("the script is over"));
}

/// Takes a while to answer, with a fixed use.
struct Slow;

impl Model for Slow {
    fn name(&self) -> String {
        "slow".to_string()
    }

    fn price(&self, _: u64) -> Option<Price> {
        Some(Price { input: 1_000_000, output: 1_000_000, cache_read: 0, cache_write: 0 })
    }

    fn send(&self, _: &Request<'_>, _: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        std::thread::sleep(Duration::from_millis(30));
        Ok(Reply {
            blocks: vec![Block::Text("ok".to_string())],
            stop: Stop::End,
            usage: Usage { input: 50, output: 50, ..Usage::default() },
        })
    }
}

#[test]
fn runs_share_a_budget() {
    // Each request holds about 1,000 and uses 100, so few fit at once, but all ten fit one after the other.
    let quick = Script::new().price(Price { input: 1_000_000, output: 1_000_000, cache_read: 0, cache_write: 0 });
    let quick = (0..200).fold(quick, |script, _| script.says("ok"));
    let budget = Budget::new().turns(200).dollars(0.5);
    let agent = Agent::new(quick).max_tokens(499_000).budget(&budget).build().unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| (0..25).for_each(|_| assert!(agent.run("Hi").unwrap().is_done())));
        }
    });
    assert_eq!(budget.used().unwrap().turns, 200);

    let budget = Budget::new().turns(100).dollars(0.0025);
    let agent = Arc::new(Agent::new(Slow).max_tokens(1_000).budget(&budget).build().unwrap());
    let threads: Vec<_> = (0..10)
        .map(|_| {
            let agent = agent.clone();
            std::thread::spawn(move || agent.run("Hi").unwrap().is_done())
        })
        .collect();
    assert!(threads.into_iter().all(|thread| thread.join().unwrap()));
    assert_eq!(
        (budget.used().unwrap().cost, budget.used().unwrap().turns, budget.left().unwrap().cost),
        (1_000, 10, 1_500)
    );

    // Then nothing passes it, whatever the runs' own limits are. A sub-agent draws on it too.
    let helper = Agent::new(Slow).max_tokens(1_000).build().unwrap();
    let calls = Script::new().price(Price { input: 1, output: 1, cache_read: 0, cache_write: 0 });
    let lead = Agent::new(calls.calls(&[("a", "help", r#"{"task":"x"}"#)]).says("."))
        .tool(Tool::agent("help", "Helps.", helper, Limits::new()))
        .budget(&budget)
        .build()
        .unwrap();
    assert!(lead.run("Go").unwrap().is_done());
    assert_eq!(budget.used().unwrap().turns, 13);
    let mut stopped = String::new();
    for _ in 0..40 {
        let outcome = agent.run("Hi").unwrap();
        if !outcome.is_done() {
            stopped = why(&outcome);
            break;
        }
    }
    assert!(stopped.contains("the shared budget"), "{}", stopped);
    assert!(budget.used().unwrap().cost <= 2_500);

    // A budget in money needs prices, like a limit.
    assert!(Agent::new(unpriced()).budget(&budget).build().is_err());
}

#[test]
fn a_budget_in_a_file_holds_for_all_processes() {
    let path = format!("{}/budget.json", folder("budget"));
    let budget = || Budget::file(&path).turns(30).dollars(0.0025);
    // Each has its own, as in processes of their own.
    let threads: Vec<_> = (0..10)
        .map(|_| {
            let budget = budget();
            std::thread::spawn(move || {
                let agent = Agent::new(Slow).max_tokens(1_000).budget(&budget).build().unwrap();
                agent.run("Hi").unwrap().is_done()
            })
        })
        .collect();
    assert!(threads.into_iter().all(|thread| thread.join().unwrap()));
    let budget = budget();
    assert_eq!((budget.used().unwrap().cost, budget.left().unwrap().cost), (1_000, 1_500));

    // What a crashed process held counts as used once its time is over.
    let text = std::fs::read_to_string(&path).unwrap();
    let held = |until: &str| {
        let amount = r#"{"turns":1,"calls":0,"tokens":1400,"cost":1400}"#;
        text.replace("\"held\":[]", &format!(r#""held":[{{"id":1,"until":{},"amount":{}}}]"#, until, amount))
    };
    std::fs::write(&path, held("9000000000000")).unwrap();
    assert_eq!((budget.used().unwrap().cost, budget.left().unwrap().cost), (1_000, 100));
    std::fs::write(&path, held("5")).unwrap();
    assert_eq!((budget.used().unwrap().cost, budget.left().unwrap().cost), (2_400, 100));
    let agent = Agent::new(Slow).max_tokens(1_000).budget(&budget).build().unwrap();
    assert!(why(&agent.run("Hi").unwrap()).contains("the shared budget"));

    // One that can't be read stops the run, and isn't taken for a new one.
    std::fs::write(&path, "{").unwrap();
    assert!(agent.run("Hi").is_err());
}

#[test]
fn a_recorded_run_becomes_a_test_and_shows_in_its_folder() {
    let folder = folder("recorded");
    let path = format!("{}/run.jsonl", folder);
    let helper = Agent::new(Script::new().says("4")).build().unwrap();
    let script = Script::new()
        .calls(&[("a", "help", r#"{"task":"2 + 2"}"#)])
        .calls(&[("b", "pay", r#"{"dollars":4}"#)])
        .says("It is 4.");
    let (count, add) = counter();
    let agent = |script: Script, policy: Policy, add: Tool| {
        let helper = helper.clone();
        let help = Tool::agent("help", "Helps.", helper, Limits::new());
        Agent::new(script).name("sums").tool(help).tool(add).policy(policy).build().unwrap()
    };
    let first = agent(script, Policy::new().allow("*"), add.clone());
    assert!(first.start(Journal::create(&path).unwrap()).unwrap().say("2 + 2?").unwrap().is_done());
    assert_eq!(count.load(Ordering::SeqCst), 1);

    let again = Script::from_journal(&path, "").unwrap();
    let strict = agent(again, Policy::new().allow("help").ask("*"), add);
    let second = format!("{}/second.jsonl", folder);
    let outcome = strict.start(Journal::create(&second).unwrap()).unwrap().say("2 + 2?").unwrap();
    assert!(matches!(outcome.status, Status::Paused(_)));
    assert_eq!(count.load(Ordering::SeqCst), 1);

    std::fs::write(format!("{}/bad.jsonl", folder), "{}\n").unwrap();
    let runs = cabasa::review::runs(&folder, "").unwrap();
    let seen: Vec<_> =
        runs.iter().map(|run| run.as_ref().map(|run| (run.agent.as_str(), run.status.as_str()))).collect();
    // A sub-agent's journal isn't a run of its own.
    assert!(runs.len() == 3 && seen[0].is_err(), "{:?}", seen);
    assert_eq!((seen[1].as_ref().unwrap(), seen[2].as_ref().unwrap()), (&("sums", "waiting"), &("sums", "done")));
}

#[test]
fn pictures_are_part_of_the_conversation() {
    let path = format!("{}/run.jsonl", folder("picture"));
    let picture = Attachment::new(b"\x89PNG\r\n\x1a\nrest").unwrap();
    let model = Arc::new(Script::new().says("A cat.").says("Yes."));
    let agent = Agent::with(model.clone()).build().unwrap();
    agent.start(Journal::create(&path).unwrap()).unwrap().show("What is it?", &[picture]).unwrap();
    agent.start(Journal::open(&path).unwrap()).unwrap().say("Sure?").unwrap();
    let blocks = &model.seen()[1][0].blocks;
    assert_eq!(blocks[1], Block::File { media: "image/png".to_string(), data: "iVBORw0KGgpyZXN0".to_string() });
    assert!(Attachment::new(b"<svg></svg>").is_err());
}

#[test]
fn a_journal_makes_a_trace() {
    let path = format!("{}/run.jsonl", folder("trace"));
    let (_, pay) = counter();
    let helper = Agent::new(Script::new().calls(&[("a", "pay", r#"{"dollars":1}"#)]).says("Paid."))
        .name("helper")
        .tool(pay)
        .approver(|_| Answer::Approve("dana".to_string()))
        .build()
        .unwrap();
    let agent = Agent::new(Script::new().calls(&[("a", "help", r#"{"task":"secret task"}"#)]).says("Done."))
        .name("lead")
        .tool(Tool::agent("help", "Helps.", helper, Limits::new()))
        .build()
        .unwrap();
    agent.start(Journal::create(&path).unwrap()).unwrap().say("Go").unwrap();
    let body = trace::otlp(&path, "").unwrap();
    let spans = body.at("resourceSpans.0.scopeSpans.0.spans").unwrap().as_array().unwrap();
    let names: Vec<&str> = spans.iter().map(|span| span.text("name")).collect();
    assert_eq!(
        names,
        [
            "invoke_agent lead",
            "chat script",
            "execute_tool help",
            "invoke_agent helper",
            "chat script",
            "wait_for_person",
            "execute_tool pay",
            "chat script",
            "chat script"
        ]
    );
    // One trace, whose parts hang together.
    assert!(spans.iter().all(|span| span.text("traceId") == spans[0].text("traceId")));
    assert_eq!(spans[0].text("traceId").len(), 32);
    assert_eq!(spans[3].text("parentSpanId"), spans[2].text("spanId"));
    assert_eq!(spans[6].text("parentSpanId"), spans[3].text("spanId"));
    let start: u64 = spans[0].text("startTimeUnixNano").parse().unwrap();
    assert!(start > 1_700_000_000_000_000_000);
    let text = body.to_string();
    assert!(text.contains("gen_ai.usage.input_tokens") && !text.contains("secret task"));
}
