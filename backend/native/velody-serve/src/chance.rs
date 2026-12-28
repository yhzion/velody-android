//! What Python takes from `uuid`, `secrets` and `random`, handed in so that a test can say what comes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Makes the ids of connections, questions and the like. A clone counts on with the same counter.
#[derive(Clone, Debug)]
pub enum Ids {
    Random,
    /// 1, 2, 3 ... with leading zeros: the fixed form for tests.
    Counted(Arc<AtomicU64>),
}

impl Ids {
    /// So many hexadecimal digits, as `uuid4().hex[:n]` and `secrets.token_hex` give.
    pub fn hex(&self, digits: usize) -> Result<String, getrandom::Error> {
        match self {
            Self::Counted(last) => {
                let number = last.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                Ok(format!("{number:0digits$x}"))
            }
            Self::Random => {
                let mut out = String::with_capacity(digits);
                while out.len() < digits {
                    let more = format!("{:016x}", getrandom::u64()?);
                    out.extend(more.chars().take(digits.saturating_sub(out.len())));
                }
                Ok(out)
            }
        }
    }
}

/// `random.choice` and `random.sample`.
#[derive(Clone, Copy, Debug)]
pub enum Chance {
    Random,
    /// Always the first one, in order: the fixed rule of a test, which patches Python to the same.
    First,
}

impl Chance {
    /// A number under `count`; 0 when there is nothing to pick from.
    fn below(self, count: usize) -> Result<usize, getrandom::Error> {
        match self {
            Self::First => Ok(0),
            Self::Random => {
                let at = getrandom::u64()?.checked_rem(count as u64).unwrap_or(0);
                // Under `count`, so it fits.
                Ok(usize::try_from(at).unwrap_or(0))
            }
        }
    }

    /// One of them; `None` when there is none.
    pub fn choice<T>(self, from: &[T]) -> Result<Option<&T>, getrandom::Error> {
        Ok(from.get(self.below(from.len())?))
    }

    /// `count` different places of `from`, in the order drawn; all of them when it has not so many.
    pub fn sample<T>(self, from: &[T], count: usize) -> Result<Vec<&T>, getrandom::Error> {
        let mut left: Vec<&T> = from.iter().collect();
        let count = count.min(left.len());
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            let at = self.below(left.len())?;
            out.push(left.remove(at));
        }
        Ok(out)
    }
}
