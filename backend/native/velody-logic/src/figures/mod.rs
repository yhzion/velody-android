//! Figures by construction (`backend/stage/figures.py`): a model names what is drawn, code works out where it is.
//! A statement that cannot be carried out is left out and named in `Figure::faults`; it never becomes a wrong
//! picture.
//!
//! `lex` and `read` are the reader of the language, `board` the names, parts and undo, `shapes` and `value` the
//! things, `make`, `act` and `measure` what the language can do with them, `place` and `draw` the picture.

mod act;
pub mod board;
mod call;
pub mod draw;
mod lex;
mod make;
pub mod measure;
pub mod place;
pub mod read;
pub mod shapes;
pub mod value;

#[cfg(test)]
mod tests;

/// What a statement can meet: words that go back to whoever wrote it, or one of Python's own complaints, by its
/// name and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Wrong(String),
    Other(&'static str, String),
}

impl Fault {
    fn recursion() -> Self {
        Self::Other("RecursionError", "maximum recursion depth exceeded".into())
    }
    fn zero_division() -> Self {
        Self::Other("ZeroDivisionError", "division by zero".into())
    }
    fn not_fitting() -> Self {
        Self::Other("TypeError", String::new())
    }
}

fn wrong<T>(words: impl Into<String>) -> Result<T, Fault> {
    Err(Fault::Wrong(words.into()))
}
