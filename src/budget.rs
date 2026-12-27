//! One budget for many runs, such as all those of a customer or a day.

use std::sync::{Arc, Mutex};

use cabasa_kernel::{Amount, Ledger};

use crate::agent::Limits;

/// Limits that several runs share, also of different agents. Give it to each with `Builder::budget`, and keep a
/// clone to look at.
///
/// It counts requests to models, their tokens and their cost, by the same proved core as a run's own limits. It
/// doesn't count tool calls or time. It lives in this process, so start the next one with what is left.
#[derive(Clone)]
pub struct Budget {
    ledger: Arc<Mutex<Ledger>>,
}

impl Budget {
    /// Of `limits` it takes the turns, the tokens and the cost.
    pub fn new(limits: Limits) -> Budget {
        Budget { ledger: Arc::new(Mutex::new(Ledger::new(limits.amount()))) }
    }

    /// What no run has used or holds now.
    pub fn left(&self) -> Amount {
        self.ledger.lock().unwrap().left()
    }

    /// What the runs have used, without what they hold for requests that are on their way.
    pub fn used(&self) -> Amount {
        crate::state::used_of(&self.ledger.lock().unwrap())
    }

    pub(crate) fn limits_cost(&self) -> bool {
        self.ledger.lock().unwrap().cost.limit != u64::MAX
    }

    /// What is left, and whether some request is on its way, so that more can come free. Both are of one moment, or
    /// a run could take what was left before the last request ended for all that there is.
    pub(crate) fn look(&self) -> (Amount, bool) {
        let ledger = self.ledger.lock().unwrap();
        (ledger.left(), ledger.turns.held > 0)
    }

    pub(crate) fn hold(&self, amount: Amount) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        match ledger.hold(amount) {
            Some(next) => {
                *ledger = next;
                true
            }
            None => false,
        }
    }

    pub(crate) fn settle(&self, held: Amount, used: Amount) {
        let mut ledger = self.ledger.lock().unwrap();
        *ledger = ledger.settle(held, used);
    }
}
