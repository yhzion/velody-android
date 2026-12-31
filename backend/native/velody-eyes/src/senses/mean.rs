use tokenizers::Tokenizer;

use super::{Error, torch::Graphs};
use velody_logic::senses::DIM;

const BATCH_SIZE: usize = 32;
const MAX_TOKENS: usize = 768;
const EOS: u32 = 1;

pub(super) fn mean(graphs: &mut Graphs, tokenizer: &Tokenizer, texts: &[String], question: bool) -> Result<Vec<f32>, Error> {
    let mut vectors = Vec::new();
    if vectors.try_reserve_exact(texts.len()).is_err() {
        return Err(Error::NoMemory);
    }
    vectors.resize(texts.len(), [0.0; DIM]);
    for (batch, out) in batches(tokenizer, texts, question).zip(vectors.chunks_mut(BATCH_SIZE)) {
        let mut batch = batch?;
        let [_, columns] = batch.shape;
        graphs.mean(&mut batch.ids, &mut batch.mask, columns, out)?;
    }
    Ok(vectors.into_flattened())
}

fn prompt(text: &str, question: bool) -> String {
    if question { format!("task: search result | query: {text}") } else { format!("title: none | text: {text}") }
}

struct Batch {
    shape: [usize; 2],
    ids: Vec<i64>,
    mask: Vec<i64>,
}

fn batches(tokenizer: &Tokenizer, texts: &[String], question: bool) -> impl Iterator<Item = Result<Batch, Error>> {
    texts.chunks(BATCH_SIZE).map(move |chunk| {
        let mut rows = Vec::with_capacity(chunk.len());
        let mut seq = 0;
        for text in chunk {
            // A tokenizer error can contain the text itself.
            let Ok(encoded) = tokenizer.encode_fast(prompt(text, question), true) else {
                return Err(Error::Model);
            };
            if encoded.is_empty() {
                return Err(Error::Model);
            }
            let mut row: Vec<_> = encoded.get_ids().iter().copied().take(MAX_TOKENS).collect();
            // The post-processor has already added EOS. Keep it inside the limit.
            if encoded.len() > MAX_TOKENS {
                *row.last_mut().ok_or(Error::Model)? = EOS;
            }
            seq = seq.max(row.len());
            rows.push(row);
        }

        let size = chunk.len().saturating_mul(seq);
        let mut ids = Vec::with_capacity(size);
        let mut mask = Vec::with_capacity(size);
        for row in rows {
            let end = ids.len().saturating_add(seq);
            ids.extend(row.into_iter().map(i64::from));
            mask.resize(ids.len(), 1);
            ids.resize(end, 0);
            mask.resize(end, 0);
        }
        Ok(Batch { shape: [chunk.len(), seq], ids, mask })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenizers::models::wordlevel::WordLevel;
    use tokenizers::pre_tokenizers::whitespace::WhitespaceSplit;
    use tokenizers::processors::bert::BertProcessing;

    #[test]
    fn prompts_preserve_direction_unicode_and_whitespace() {
        let text = " 한글\ne\u{301} ";
        assert_eq!(prompt(text, true), "task: search result | query:  한글\ne\u{301} ");
        assert_eq!(prompt(text, false), "title: none | text:  한글\ne\u{301} ");
    }

    fn tokenizer() -> tokenizers::Result<Tokenizer> {
        let vocab = [("<unk>".into(), 3), ("눈".into(), 4)].into_iter().collect();
        let mut tokenizer = Tokenizer::new(WordLevel::builder().vocab(vocab).build()?);
        tokenizer.with_pre_tokenizer(Some(WhitespaceSplit));
        tokenizer.with_post_processor(Some(BertProcessing::new(("<eos>".into(), 1), ("<bos>".into(), 2))));
        Ok(tokenizer)
    }

    #[test]
    fn batches_are_nonempty_and_pad_only_to_their_own_longest_row() -> tokenizers::Result<()> {
        let tokenizer = tokenizer()?;
        assert!(batches(&tokenizer, &[], false).next().is_none());
        let mut texts = vec![String::new(); 33];
        texts.push("눈".into());
        let mut encoded = batches(&tokenizer, &texts, false);
        let (Some(Ok(full)), Some(Ok(last)), None) = (encoded.next(), encoded.next(), encoded.next()) else {
            return Err("expected exactly two batches".into());
        };
        assert_eq!(full.shape, [32, 6]);
        assert_eq!(full.ids, [2, 3, 3, 3, 3, 1].repeat(32));
        assert_eq!(full.mask, [1; 32 * 6]);
        assert_eq!(last.shape, [2, 7]);
        assert_eq!(last.ids, [2, 3, 3, 3, 3, 1, 0, 2, 3, 3, 3, 3, 4, 1]);
        assert_eq!(last.mask, [1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1]);
        Ok(())
    }

    #[test]
    fn length_limit_includes_both_special_tokens() -> tokenizers::Result<()> {
        let tokenizer = tokenizer()?;
        // Five query words and two special tokens leave room for 761 words.
        let texts = ["눈 ".repeat(761), "눈 ".repeat(762)];
        let Some(Ok(batch)) = batches(&tokenizer, &texts, true).next() else {
            return Err("expected a query batch".into());
        };
        let mut row = vec![2, 3, 3, 3, 3, 3];
        row.extend(std::iter::repeat_n(4, 761));
        row.push(1);
        assert_eq!(batch.shape, [2, 768]);
        assert_eq!(batch.ids, row.repeat(2));
        assert_eq!(batch.mask, [1; 2 * 768]);
        Ok(())
    }
}
