//! Several models in place of one, for when a provider is down.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::model::{Model, ModelError, Price, Reply, Request, Usage};

/// For how many seconds a model that failed is passed over.
const PAUSE: u64 = 60;

/// Asks the first model, and the next ones where that fails. One that failed is passed over for a minute.
///
/// The first model reads what others wrote, but not their reasoning. A limit on cost counts the dearest price
/// of them all, so that it holds whoever answers.
pub struct Backup {
    models: Vec<Arc<dyn Model>>,
    failed: Mutex<Vec<Option<Instant>>>,
}

impl Backup {
    /// The model to use as long as it works.
    pub fn new<M: Model + 'static>(first: M) -> Backup {
        Backup { models: vec![Arc::new(first)], failed: Mutex::new(vec![None]) }
    }

    /// The model to use where those before it fail.
    pub fn then<M: Model + 'static>(mut self, next: M) -> Backup {
        self.models.push(Arc::new(next));
        self.failed.lock().unwrap().push(None);
        self
    }

    /// The order to try them in: those that work, and then the others.
    fn order(&self) -> Vec<usize> {
        let failed = self.failed.lock().unwrap();
        let (mut good, mut bad) = (Vec::new(), Vec::new());
        for (i, when) in failed.iter().enumerate() {
            match when {
                Some(when) if when.elapsed().as_secs() < PAUSE => bad.push(i),
                _ => good.push(i),
            }
        }
        good.extend(bad);
        good
    }
}

impl Model for Backup {
    fn name(&self) -> String {
        let mut name = String::new();
        for model in self.models.iter() {
            if !name.is_empty() {
                name.push_str(" or ");
            }
            name.push_str(&model.name());
        }
        name
    }

    fn provider(&self) -> String {
        self.models[0].provider()
    }

    fn price(&self, context: u64) -> Option<Price> {
        let mut most = Price { input: 0, output: 0, cache_read: 0, cache_write: 0 };
        for model in self.models.iter() {
            let price = model.price(context)?;
            most = Price {
                input: most.input.max(price.input),
                output: most.output.max(price.output),
                cache_read: most.cache_read.max(price.cache_read),
                cache_write: most.cache_write.max(price.cache_write),
            };
        }
        Some(most)
    }

    fn extra(&self) -> Usage {
        let mut most = Usage::default();
        for model in self.models.iter() {
            let extra = model.extra();
            most.input = most.input.max(extra.input);
            most.fees = most.fees.max(extra.fees);
        }
        most
    }

    fn send(&self, request: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        let mut last = None;
        for i in self.order() {
            let mut is_wanted = true;
            let reply = self.models[i].send(request, &mut |text| {
                is_wanted = on_text(text);
                is_wanted
            });
            let mut error = match reply {
                Ok(reply) => {
                    self.failed.lock().unwrap()[i] = None;
                    return Ok(reply);
                }
                Err(error) => error,
            };
            if !is_wanted {
                return Err(error);
            }
            self.failed.lock().unwrap()[i] = Some(Instant::now());
            error.message = format!("{}: {}", self.models[i].name(), error.message);
            if error.may_cost {
                // This request's share of the budget is used, so the next model needs a request of its own.
                error.is_temporary = true;
                error.wait_seconds = Some(0);
                return Err(error);
            }
            last = Some(error);
        }
        Err(last.unwrap_or(super::strange("there is no model")))
    }
}
