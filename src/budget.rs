//! One budget for many runs, such as all those of a customer or a day.

use std::sync::{Arc, Mutex};

use cabasa_kernel::{Amount, Ledger};

use crate::journal::now;
use crate::json::Json;
use crate::state::{amount_from_json, amount_to_json, used_of};

/// Limits that several runs share, also of different agents. Give it to each with `Builder::budget`, and keep a
/// clone to look at.
///
/// It counts requests to models, their tokens and their cost, by the same proved core as a run's own limits. It
/// doesn't count tool calls or time.
#[derive(Clone)]
pub struct Budget {
    limits: Amount,
    place: Arc<Place>,
}

enum Place {
    Memory(Mutex<Ledger>),
    File(String),
}

/// How long a request can hold its share without a sign of life. Then its process has crashed, and the share counts
/// as used.
const LONGEST: u64 = 5 * 60 * 1000;

const NO_LIMITS: Amount = Amount { turns: u64::MAX, calls: u64::MAX, tokens: u64::MAX, cost: u64::MAX };

const NOTHING: Amount = Amount { turns: 0, calls: 0, tokens: 0, cost: 0 };

fn sum(a: Amount, b: Amount) -> Amount {
    Amount {
        turns: a.turns.saturating_add(b.turns),
        calls: a.calls.saturating_add(b.calls),
        tokens: a.tokens.saturating_add(b.tokens),
        cost: a.cost.saturating_add(b.cost),
    }
}

/// What a file says: how much was used, and what is held, with a number and an end for each.
struct Sheet {
    /// The number for the next hold. None is used twice, or a late request could settle another's.
    next: u64,
    used: Amount,
    held: Vec<(u64, u64, Amount)>,
}

fn load(path: &str) -> Result<Sheet, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Sheet { next: 1, used: NOTHING, held: Vec::new() });
        }
        Err(error) => return Err(format!("{}: {}", path, error)),
    };
    let json = Json::parse(&text).map_err(|error| format!("{}: {}", path, error))?;
    let mut sheet =
        Sheet { next: json.count("next").max(1), used: amount_from_json(json.get("used"))?, held: Vec::new() };
    for one in json.get("held").and_then(|held| held.as_array()).unwrap_or(&Vec::new()).iter() {
        let amount = amount_from_json(one.get("amount"))?;
        if one.count("until") > now() {
            sheet.held.push((one.count("id"), one.count("until"), amount));
        } else {
            sheet.used = sum(sheet.used, amount);
        }
    }
    Ok(sheet)
}

fn save(path: &str, sheet: &Sheet) -> Result<(), String> {
    let mut held = Vec::new();
    for (id, until, amount) in sheet.held.iter() {
        held.push(Json::object(vec![
            ("id", Json::from_u64(*id)),
            ("until", Json::from_u64(*until)),
            ("amount", amount_to_json(*amount)),
        ]));
    }
    let json = Json::object(vec![
        ("next", Json::from_u64(sheet.next)),
        ("used", amount_to_json(sheet.used)),
        ("held", Json::Array(held)),
    ]);
    // As a whole or not at all, also if the power fails.
    let fresh = format!("{}.new", path);
    let fail = |error: std::io::Error| format!("{}: {}", fresh, error);
    let mut file = std::fs::File::create(&fresh).map_err(fail)?;
    std::io::Write::write_all(&mut file, format!("{}\n", json).as_bytes()).map_err(fail)?;
    file.sync_data().map_err(fail)?;
    drop(file);
    std::fs::rename(&fresh, path).map_err(|error| format!("{}: {}", path, error))
}

/// The proved ledger that a file stands for.
fn ledger_of(limits: Amount, sheet: &Sheet) -> Ledger {
    let mut ledger = Ledger::new(limits).settle(NOTHING, sheet.used);
    for (_, _, amount) in sheet.held.iter() {
        // With smaller limits than before it may not fit any more. Then it counts as used.
        ledger = match ledger.hold(*amount) {
            Some(next) => next,
            None => ledger.settle(NOTHING, *amount),
        };
    }
    ledger
}

impl Budget {
    /// For the runs of this process. It has no limits until you set some.
    pub fn new() -> Budget {
        Budget { limits: NO_LIMITS, place: Arc::new(Place::Memory(Mutex::new(Ledger::new(NO_LIMITS)))) }
    }

    /// Keeps what was used in a file. So it holds across restarts, and for all processes and machines that use the
    /// same file. For a budget of each day, put the day into the file's name.
    pub fn file(path: &str) -> Budget {
        Budget { limits: NO_LIMITS, place: Arc::new(Place::File(path.to_string())) }
    }

    /// The most that all runs together may cost. Every model then needs a price.
    pub fn dollars(self, dollars: f64) -> Budget {
        let cost = (dollars * 1_000_000.0) as u64;
        self.limited(|limits| limits.cost = cost)
    }

    /// The most tokens, read and written.
    pub fn tokens(self, tokens: u64) -> Budget {
        self.limited(|limits| limits.tokens = tokens)
    }

    /// The most requests to models.
    pub fn turns(self, turns: u64) -> Budget {
        self.limited(|limits| limits.turns = turns)
    }

    fn limited(mut self, change: impl FnOnce(&mut Amount)) -> Budget {
        change(&mut self.limits);
        if let Place::Memory(_) = &*self.place {
            self.place = Arc::new(Place::Memory(Mutex::new(Ledger::new(self.limits))));
        }
        self
    }

    fn ledger(&self) -> Result<Ledger, String> {
        match &*self.place {
            Place::Memory(ledger) => Ok(*ledger.lock().unwrap()),
            Place::File(path) => {
                let _lock = crate::lock::wait(path)?;
                Ok(ledger_of(self.limits, &load(path)?))
            }
        }
    }

    /// What no run has used or holds now.
    pub fn left(&self) -> Result<Amount, String> {
        Ok(self.ledger()?.left())
    }

    /// What the runs have used, without what they hold for requests that are on their way.
    pub fn used(&self) -> Result<Amount, String> {
        Ok(used_of(&self.ledger()?))
    }

    pub(crate) fn limits_cost(&self) -> bool {
        self.limits.cost != u64::MAX
    }

    /// What is left, and whether some request is on its way, so that more can come free. Both are of one moment, or
    /// a run could take what was left before the last request ended for all that there is.
    pub(crate) fn look(&self) -> Result<(Amount, bool), String> {
        let ledger = self.ledger()?;
        Ok((ledger.left(), ledger.turns.held > 0))
    }

    /// Gives a number to settle with, or `None` if there isn't so much.
    pub(crate) fn hold(&self, amount: Amount) -> Result<Option<u64>, String> {
        match &*self.place {
            Place::Memory(ledger) => {
                let mut ledger = ledger.lock().unwrap();
                Ok(ledger.hold(amount).map(|next| {
                    *ledger = next;
                    0
                }))
            }
            Place::File(path) => {
                let _lock = crate::lock::wait(path)?;
                let mut sheet = load(path)?;
                if ledger_of(self.limits, &sheet).hold(amount).is_none() {
                    return Ok(None);
                }
                let id = sheet.next;
                sheet.next += 1;
                sheet.held.push((id, now() + LONGEST, amount));
                save(path, &sheet)?;
                Ok(Some(id))
            }
        }
    }

    /// Says that a request is still on its way.
    pub(crate) fn renew(&self, id: u64) -> Result<(), String> {
        if let Place::File(path) = &*self.place {
            let _lock = crate::lock::wait(path)?;
            let mut sheet = load(path)?;
            if let Some(one) = sheet.held.iter_mut().find(|(other, _, _)| *other == id) {
                one.1 = now() + LONGEST;
            }
            save(path, &sheet)?;
        }
        Ok(())
    }

    pub(crate) fn settle(&self, id: u64, held: Amount, used: Amount) -> Result<(), String> {
        match &*self.place {
            Place::Memory(ledger) => {
                let mut ledger = ledger.lock().unwrap();
                *ledger = ledger.settle(held, used);
                Ok(())
            }
            Place::File(path) => {
                let _lock = crate::lock::wait(path)?;
                let mut sheet = load(path)?;
                // One that isn't there any more took too long, and was counted in full.
                if let Some(at) = sheet.held.iter().position(|(other, _, _)| *other == id) {
                    sheet.held.remove(at);
                    sheet.used = sum(sheet.used, used);
                    save(path, &sheet)?;
                }
                Ok(())
            }
        }
    }
}
