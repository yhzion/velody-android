//! The tokenizer of the model, read by the library the Python binding wraps (`tokenizers`, with Oniguruma).

use std::ops::Deref;
use std::path::Path;

use tokenizers::Tokenizer;

use crate::recognizer::Words;

/// `tokenizer.json` of a model.
///
/// # Errors
/// What the library says.
pub fn read(model: &Path) -> Result<Tokenizer, String> {
    let file = model.join("tokenizer.json");
    Tokenizer::from_file(&file).map_err(|error| format!("{}: {error}", file.display()))
}

impl Words for Tokenizer {
    fn id(&self, token: &str) -> Option<u32> {
        self.token_to_id(token)
    }

    fn encode(&self, text: &str) -> Result<Vec<u32>, String> {
        self.deref().encode(text, false).map(|encoding| encoding.get_ids().to_vec()).map_err(|error| error.to_string())
    }

    fn decode(&self, ids: &[u32]) -> Result<String, String> {
        self.deref().decode(ids, true).map_err(|error| error.to_string())
    }
}
