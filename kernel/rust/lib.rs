// Written by to_rust.sh from ../src/lib.rt. Don't edit it.

//! The part of Cabasa that decides: may this money be spent, and may this tool run?
//!
//! It does no IO and allocates nothing. The rest of the framework asks it before each model call
//! and each tool call. `model/` proves the rules over every sequence of steps, and the contracts
//! here say that this code follows those rules.

/// One limited quantity, such as tokens. `spent + held <= limit` always holds.
#[derive(Clone, Copy)]
pub struct Meter {
    /// The most that may be spent.
    pub limit: u64,
    /// What was used, up to the limit.
    pub spent: u64,
    /// Set aside for work in progress.
    pub held: u64,
    /// What work used beyond what was held for it. Once this isn't 0, nothing more may start.
    pub over: u64,
}

impl Meter {
    /// An unused meter.
    pub fn new(limit: u64) -> Meter {
        Meter { limit: limit, spent: 0, held: 0, over: 0 }
    }

    /// What can still be held.
    pub fn left(self) -> u64 {
        if self.over > 0 || self.spent > self.limit {
            return 0;
        }
        let unspent = self.limit - self.spent;
        if self.held > unspent {
            return 0;
        }
        unspent - self.held
    }

    /// Sets an amount aside before work starts, or refuses.
    pub fn hold(self, amount: u64) -> Option<Meter> {
        if self.over > 0 || self.spent > self.limit {
            return None;
        }
        let unspent = self.limit - self.spent;
        if self.held > unspent || amount > unspent - self.held {
            return None;
        }
        Some(Meter { limit: self.limit, spent: self.spent, held: self.held + amount, over: 0 })
    }

    /// Ends work that held `held` and used `used`.
    pub fn settle(self, held: u64, used: u64) -> Meter {
        let kept = if held > self.held { 0 } else { self.held - held };
        let committed = if self.spent > self.limit { self.limit } else { self.spent };
        let unspent = self.limit - committed;
        let room = if kept > unspent { 0 } else { unspent - kept };
        if used > room {
            let excess = used - room;
            let over =
                if excess > 0xffff_ffff_ffff_ffff - self.over { 0xffff_ffff_ffff_ffff } else { self.over + excess };
            return Meter { limit: self.limit, spent: committed + room, held: kept, over: over };
        }
        Meter { limit: self.limit, spent: committed + used, held: kept, over: self.over }
    }
}

/// What a run may use. Model turns, tool calls, tokens, and millionths of a dollar.
#[derive(Clone, Copy)]
pub struct Amount {
    pub turns: u64,
    pub calls: u64,
    pub tokens: u64,
    pub cost: u64,
}

/// A meter for each kind of amount.
#[derive(Clone, Copy)]
pub struct Ledger {
    pub turns: Meter,
    pub calls: Meter,
    pub tokens: Meter,
    pub cost: Meter,
}

impl Ledger {
    /// An unused ledger.
    pub fn new(limits: Amount) -> Ledger {
        Ledger {
            turns: Meter::new(limits.turns),
            calls: Meter::new(limits.calls),
            tokens: Meter::new(limits.tokens),
            cost: Meter::new(limits.cost),
        }
    }

    /// What nothing has used or holds.
    pub fn left(self) -> Amount {
        Amount {
            turns: self.turns.left(),
            calls: self.calls.left(),
            tokens: self.tokens.left(),
            cost: self.cost.left(),
        }
    }

    /// Holds all four amounts, or none of them.
    pub fn hold(self, amount: Amount) -> Option<Ledger> {
        let turns = match self.turns.hold(amount.turns) {
            Some(meter) => meter,
            None => return None,
        };
        let calls = match self.calls.hold(amount.calls) {
            Some(meter) => meter,
            None => return None,
        };
        let tokens = match self.tokens.hold(amount.tokens) {
            Some(meter) => meter,
            None => return None,
        };
        let cost = match self.cost.hold(amount.cost) {
            Some(meter) => meter,
            None => return None,
        };
        Some(Ledger { turns: turns, calls: calls, tokens: tokens, cost: cost })
    }

    /// Frees what was held, and counts what was used.
    pub fn settle(self, held: Amount, used: Amount) -> Ledger {
        Ledger {
            turns: self.turns.settle(held.turns, used.turns),
            calls: self.calls.settle(held.calls, used.calls),
            tokens: self.tokens.settle(held.tokens, used.tokens),
            cost: self.cost.settle(held.cost, used.cost),
        }
    }
}

/// What a rule says of a call.
#[derive(Clone, Copy)]
pub enum Verdict {
    /// It may run.
    Allow,
    /// A person decides.
    Ask,
    /// It may not run.
    Deny,
}

impl Verdict {
    /// The stricter of two verdicts. So the order of the rules never matters, and a denial always wins.
    pub fn and(self, other: Verdict) -> Verdict {
        match self {
            Verdict::Deny => Verdict::Deny,
            Verdict::Ask => match other {
                Verdict::Deny => Verdict::Deny,
                _ => Verdict::Ask,
            },
            Verdict::Allow => other,
        }
    }
}

/// Where a tool call stands.
#[derive(Clone, Copy)]
pub enum Stage {
    /// The model asked for it.
    Proposed,
    /// It waits for a person.
    Waiting,
    /// It may start.
    Cleared,
    /// It will never start.
    Refused,
    /// It is running, or the process died while it ran.
    Started,
    /// It gave a result.
    Finished,
    /// The process died while it ran, so nobody knows whether it took effect.
    Unknown,
}

/// What can happen to a call.
#[derive(Clone, Copy)]
pub enum Step {
    /// The policy decided.
    Rule(Verdict),
    /// A person allowed it.
    Approve,
    /// A person refused it, or no limit had room.
    Reject,
    /// It starts.
    Start,
    /// It ended, well or not.
    Finish,
    /// The process that ran it is gone.
    Lose,
    /// Runs it again without asking, which only a repeatable tool may do.
    Repeat,
}

impl Stage {
    /// The next stage, or `None` if the step isn't allowed here.
    pub fn next(self, step: Step, is_repeatable: bool) -> Option<Stage> {
        match self {
            Stage::Proposed => match step {
                Step::Rule(Verdict::Allow) => Some(Stage::Cleared),
                Step::Rule(Verdict::Ask) => Some(Stage::Waiting),
                Step::Rule(Verdict::Deny) => Some(Stage::Refused),
                _ => None,
            },
            Stage::Waiting => match step {
                Step::Approve => Some(Stage::Cleared),
                Step::Reject => Some(Stage::Refused),
                Step::Rule(Verdict::Deny) => Some(Stage::Refused),
                _ => None,
            },
            Stage::Cleared => match step {
                Step::Start => Some(Stage::Started),
                // The policy became stricter before the start.
                Step::Rule(Verdict::Ask) => Some(Stage::Waiting),
                Step::Reject => Some(Stage::Refused),
                Step::Rule(Verdict::Deny) => Some(Stage::Refused),
                _ => None,
            },
            Stage::Started => match step {
                Step::Finish => Some(Stage::Finished),
                Step::Lose => Some(Stage::Unknown),
                _ => None,
            },
            Stage::Unknown => match step {
                Step::Approve => Some(Stage::Cleared),
                Step::Reject => Some(Stage::Refused),
                Step::Rule(Verdict::Deny) => Some(Stage::Refused),
                Step::Repeat => {
                    if is_repeatable {
                        Some(Stage::Cleared)
                    } else {
                        None
                    }
                }
                _ => None,
            },
            Stage::Refused => None,
            Stage::Finished => None,
        }
    }
}
