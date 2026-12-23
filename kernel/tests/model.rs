//! Compares this crate with the model whose rules AnTT has proved.

use cabasa_kernel::{Amount, Ledger, Meter, Stage, Step, Verdict};

const STAGES: [(&str, Stage); 7] = [
    ("proposed", Stage::Proposed),
    ("waiting", Stage::Waiting),
    ("cleared", Stage::Cleared),
    ("refused", Stage::Refused),
    ("started", Stage::Started),
    ("finished", Stage::Finished),
    ("unknown", Stage::Unknown),
];

const STEPS: [(&str, Step); 9] = [
    ("(rule allow)", Step::Rule(Verdict::Allow)),
    ("(rule ask)", Step::Rule(Verdict::Ask)),
    ("(rule deny)", Step::Rule(Verdict::Deny)),
    ("approve", Step::Approve),
    ("reject", Step::Reject),
    ("start", Step::Start),
    ("finish", Step::Finish),
    ("lose", Step::Lose),
    ("repeats", Step::Repeat),
];

/// The types derive nothing that this could compare with.
fn name(stage: Option<Stage>) -> &'static str {
    match stage {
        None => "none",
        Some(Stage::Proposed) => "proposed",
        Some(Stage::Waiting) => "waiting",
        Some(Stage::Cleared) => "cleared",
        Some(Stage::Refused) => "refused",
        Some(Stage::Started) => "started",
        Some(Stage::Finished) => "finished",
        Some(Stage::Unknown) => "unknown",
    }
}

/// The model's clauses for `next`, as the text `flag stage step` and its result.
fn clauses() -> Vec<(String, String)> {
    let text = include_str!("../../model/src/Calls.antt");
    let mut all = Vec::new();
    for line in text.lines() {
        if let Some((left, right)) = line.strip_prefix("next ").and_then(|rest| rest.split_once(" = ")) {
            all.push((left.to_string(), right.to_string()));
        }
    }
    assert!(all.len() > 40, "the model's table is gone");
    all
}

fn fits(clause: &str, flag: &str, stage: &str, step: &str) -> bool {
    let rest = match clause.strip_prefix(flag).or(clause.strip_prefix("_")) {
        Some(rest) => rest.trim_start(),
        None => return false,
    };
    match rest.strip_prefix(stage) {
        Some(rest) => {
            let rest = rest.trim();
            rest == step || rest == "_" || (rest == "(rule _)" && step.starts_with("(rule"))
        }
        None => false,
    }
}

#[test]
fn every_step_is_as_in_the_model() {
    let clauses = clauses();
    let mut count = 0;
    for (stage_name, stage) in STAGES {
        for (step_name, step) in STEPS {
            for (flag, is_repeatable) in [("true", true), ("false", false)] {
                let clause = clauses
                    .iter()
                    .find(|(left, _)| fits(left, flag, stage_name, step_name))
                    .unwrap_or_else(|| panic!("no clause for {flag} {stage_name} {step_name}"));
                let expected = clause.1.strip_prefix("to ").unwrap_or("none");
                assert_eq!(name(stage.next(step, is_repeatable)), expected, "{flag} {stage_name} {step_name}");
                count += 1;
            }
        }
    }
    assert_eq!(count, 126);
}

/// The model's `hold` and `settle` over numbers with no bound.
fn model_hold(m: [i128; 4], amount: i128) -> Option<[i128; 4]> {
    let [limit, spent, held, over] = m;
    if over <= 0 && spent + held + amount <= limit { Some([limit, spent, held + amount, over]) } else { None }
}

fn model_settle(m: [i128; 4], back: i128, used: i128) -> [i128; 4] {
    let minus = |a: i128, b: i128| (a - b).max(0);
    let [limit, spent, held, over] = m;
    let room = minus(minus(limit, spent), minus(held, back));
    [limit, spent + used.min(room), minus(held, back), over + minus(used, room)]
}

fn numbers(m: Meter) -> [i128; 4] {
    [m.limit as i128, m.spent as i128, m.held as i128, m.over as i128]
}

#[test]
fn meters_are_as_in_the_model() {
    // All small cases, which include every edge between the branches.
    for limit in 0..5u64 {
        for spent in 0..=limit {
            for held in 0..=(limit - spent) {
                for over in 0..3u64 {
                    let meter = Meter { limit, spent, held, over };
                    for amount in 0..7u64 {
                        assert_eq!(meter.hold(amount).map(numbers), model_hold(numbers(meter), amount as i128));
                    }
                    for back in 0..=held {
                        for used in 0..9u64 {
                            let expected = model_settle(numbers(meter), back as i128, used as i128);
                            assert_eq!(numbers(meter.settle(back, used)), expected);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_largest_numbers_do_not_wrap() {
    let full = Meter::new(u64::MAX).hold(u64::MAX).unwrap();
    assert!(full.hold(1).is_none());
    let done = full.settle(u64::MAX, u64::MAX);
    assert_eq!((done.spent, done.over), (u64::MAX, 0));
    let past = done.settle(0, u64::MAX).settle(0, u64::MAX);
    assert_eq!((past.spent, past.over), (u64::MAX, u64::MAX));
    assert!(past.hold(0).is_none());
}

#[test]
fn a_ledger_holds_all_or_nothing() {
    let limits = Amount { turns: 2, calls: 2, tokens: 100, cost: 10 };
    let ledger = Ledger::new(limits);
    for bad in [
        Amount { turns: 3, calls: 0, tokens: 0, cost: 0 },
        Amount { turns: 0, calls: 3, tokens: 0, cost: 0 },
        Amount { turns: 0, calls: 0, tokens: 101, cost: 0 },
        Amount { turns: 0, calls: 0, tokens: 0, cost: 11 },
    ] {
        assert!(ledger.hold(bad).is_none());
    }
    assert!(ledger.hold(limits).is_some());
}
