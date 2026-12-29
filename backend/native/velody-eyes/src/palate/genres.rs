//! The straight step from what MAEST has understood to the genres of the stage, as `tools/stage/palate/lesson.py` learnt it
//! and wrote it (`backend/stage/palate_genres.npz`).

use velody_store::npz;

const LEARNT: &[u8] = include_bytes!("../../../../stage/palate_genres.npz");

pub(crate) struct Genres {
    pub(crate) keys: Vec<String>,
    /// `weight`, one row of `keys.len()` numbers for each thing MAEST understood.
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl Genres {
    pub(crate) fn read() -> Result<Self, String> {
        let unread = |name: &str| format!("palate_genres.npz: no {name}");
        let keys = npz::texts(LEARNT, "keys").ok_or_else(|| unread("keys"))?;
        if keys.is_empty() {
            return Err(unread("keys"));
        }
        let floats = |name, shape: &[usize]| {
            npz::load(LEARNT, name)
                .filter(|array| array.kind() == 'f' && array.shape == shape)
                .map(|array| array.floats().into_iter().map(super::to_f32).collect::<Vec<_>>())
                .ok_or_else(|| unread(name))
        };
        let weight = floats("weight", &[super::SENSE, keys.len()])?;
        let bias = floats("bias", &[keys.len()])?;
        Ok(Self { keys, weight, bias })
    }

    /// `softmax(sense @ weight + bias)` of one look.
    pub(crate) fn of(&self, sense: &[f32]) -> Vec<f32> {
        let mut told = vec![0.0_f32; self.keys.len()];
        for (row, &one) in self.weight.chunks_exact(self.keys.len()).zip(sense) {
            told.iter_mut().zip(row).for_each(|(all, weight)| *all += one * weight);
        }
        told.iter_mut().zip(&self.bias).for_each(|(one, bias)| *one = (*one + bias).exp());
        let all: f32 = told.iter().sum();
        told.iter_mut().for_each(|one| *one /= all);
        told
    }
}
