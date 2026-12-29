//! `torchaudio.functional.forced_align` and `merge_tokens` (2.11), and torch's mean of a few floats, to the last bit: the
//! path and the certainties decide which words are believed.

use crate::series::Fault;

const BLANK: usize = 0;

/// The token at every frame on the best path that says `targets` in order (CTC), over `frames` rows of log-likelihoods.
///
/// `cuda` is the kernel the card runs: after every frame it takes the largest value off the whole row, which rounds other
/// than the CPU's kernel and may break a tie the other way.
///
/// # Errors
/// [`Fault::Value`] where the targets cannot be said in that many frames, as torch refuses.
pub fn forced_align<'a>(frames: usize, row: impl Fn(usize) -> &'a [f32], targets: &[usize], cuda: bool) -> Result<Vec<usize>, Fault> {
    let l = targets.len();
    let repeats = targets.windows(2).filter(|w| w.first() == w.last()).count();
    if targets.is_empty() {
        return Err(Fault::Value);
    }
    let required = l.checked_add(repeats).ok_or(Fault::Overflow)?;
    let slack = frames.checked_sub(required).ok_or(Fault::Value)?;
    let last_blank = l.checked_mul(2).ok_or(Fault::Overflow)?;
    let s = last_blank.checked_add(1).ok_or(Fault::Overflow)?;
    let label = |i: usize| if i.is_multiple_of(2) { BLANK } else { targets.get(i >> 1).copied().unwrap_or(BLANK) };
    let at = |row: &[f32], i: usize| row.get(label(i)).copied().unwrap_or(f32::NAN);
    let differ = |a: usize, b: usize| targets.get(a) != targets.get(b);
    let mut prev = vec![f32::NEG_INFINITY; s];
    let mut cur = vec![f32::NEG_INFINITY; s];
    let cells = frames.checked_mul(s).ok_or(Fault::Overflow)?;
    let mut back = vec![-1_i8; cells];
    let mut start = usize::from(slack == 0);
    let mut end = 2_usize;
    let first = row(0);
    for (i, slot) in prev.iter_mut().enumerate().take(end).skip(start) {
        *slot = at(first, i);
    }
    for (t, marks) in back.chunks_exact_mut(s).enumerate().skip(1) {
        if t >= slack {
            let target = start >> 1;
            let skip = start % 2 == 1 && differ(target, target.saturating_add(1));
            start = start.saturating_add(if skip { 2 } else { 1 });
        }
        if t <= required {
            let target = end >> 1;
            let skip = end.is_multiple_of(2) && end < last_blank && differ(target.saturating_sub(1), target);
            end = end.saturating_add(if skip { 2 } else { 1 });
        }
        let now = row(t);
        cur.fill(f32::NEG_INFINITY);
        let mut largest = f32::NEG_INFINITY;
        let mut from = start;
        if start == 0 {
            if let (Some(slot), Some(&was), Some(mark)) = (cur.first_mut(), prev.first(), marks.first_mut()) {
                *slot = was + at(now, 0);
                largest = largest.max(*slot);
                *mark = 0;
            }
            from = 1;
        }
        for (i, (slot, mark)) in cur.iter_mut().zip(marks.iter_mut()).enumerate().take(end).skip(from) {
            let x0 = prev.get(i).copied().unwrap_or(f32::NEG_INFINITY);
            let x1 = i.checked_sub(1).and_then(|j| prev.get(j)).copied().unwrap_or(f32::NEG_INFINITY);
            // A blank between two different letters may be left out.
            let target = i >> 1;
            let x2 = if i % 2 != 0 && i != 1 && differ(target, target.saturating_sub(1)) {
                prev.get(i.saturating_sub(2)).copied().unwrap_or(f32::NEG_INFINITY)
            } else {
                f32::NEG_INFINITY
            };
            let (best, step) = if x2 > x1 && x2 > x0 {
                (x2, 2)
            } else if x1 > x0 && x1 > x2 {
                (x1, 1)
            } else {
                (x0, 0)
            };
            *mark = step;
            *slot = best + at(now, i);
            largest = largest.max(*slot);
        }
        if cuda {
            cur.iter_mut().for_each(|x| *x -= largest);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let last = |i: usize| prev.get(i).copied().unwrap_or(f32::NEG_INFINITY);
    let last_letter = last_blank.saturating_sub(1);
    let mut letter = if last(last_blank) > last(last_letter) { last_blank } else { last_letter };
    let mut path = vec![BLANK; frames];
    for (slot, marks) in path.iter_mut().zip(back.chunks_exact(s)).rev() {
        *slot = label(letter);
        let step = marks.get(letter).copied().ok_or(Fault::Index)?;
        letter = match step {
            -1 => letter.saturating_add(1),
            0 => letter,
            back => letter.checked_sub(usize::try_from(back).map_err(|_| Fault::Value)?).ok_or(Fault::Index)?,
        }
        .min(last_blank);
    }
    Ok(path)
}

/// A run of one token on the path, blanks left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub token: usize,
    pub start: usize,
    pub end: usize,
    /// The mean of the frames' probabilities.
    pub score: f32,
}

/// `merge_tokens`: `scores` are the probabilities of the path's token at every frame.
pub fn merge_tokens(path: &[usize], scores: &[f32]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut start = 0_usize;
    for run in path.chunk_by(|a, b| a == b) {
        let end = start.saturating_add(run.len());
        if let Some(&token) = run.first().filter(|&&token| token != BLANK) {
            out.push(Span { token, start, end, score: mean(scores.get(start..end).unwrap_or_default()) });
        }
        start = end;
    }
    out
}

/// `torch.Tensor.mean` of consecutive float32 on the CPU (its AVX2 kernel): the order of the additions is torch's.
pub fn mean(v: &[f32]) -> f32 {
    sum(v) / v.len() as f32
}

const LANES: usize = 8;

fn sum(v: &[f32]) -> f32 {
    if v.len() < LANES {
        let (rows, rest) = v.as_chunks::<4>();
        let [mut a, b, c, d] = cascade(rows);
        rest.iter().for_each(|x| a += x);
        return ((a + b) + c) + d;
    }
    let (vectors, tail) = v.as_chunks::<LANES>();
    let (rows, rest) = vectors.as_chunks::<4>();
    let [mut a, b, c, d] = cascade_of(rows);
    rest.iter().for_each(|x| add(&mut a, x));
    for other in [b, c, d] {
        add(&mut a, &other);
    }
    let total = tail.iter().fold(0.0, |sum, x| sum + x);
    a.iter().fold(total, |sum, x| sum + x)
}

fn add(into: &mut [f32; LANES], from: &[f32; LANES]) {
    into.iter_mut().zip(from).for_each(|(a, b)| *a += b);
}

/// The four partial sums of torch's cascade: levels of at least 16 rows, so that numbers of like size meet.
fn cascade(rows: &[[f32; 4]]) -> [f32; 4] {
    let mut acc = [[0.0_f32; 4]; 4];
    let (step, mask) = levels(rows.len());
    for (i, row) in rows.iter().enumerate() {
        if let Some(low) = acc.first_mut() {
            low.iter_mut().zip(row).for_each(|(a, b)| *a += b);
        }
        carry(&mut acc, i.saturating_add(1), step, mask, rows.len(), |into, from| into.iter_mut().zip(from).for_each(|(a, b)| *a += b));
    }
    let [mut low, rest @ ..] = acc;
    for level in rest {
        low.iter_mut().zip(level).for_each(|(a, b)| *a += b);
    }
    low
}

fn cascade_of(rows: &[[[f32; LANES]; 4]]) -> [[f32; LANES]; 4] {
    let mut acc = [[[0.0_f32; LANES]; 4]; 4];
    let (step, mask) = levels(rows.len());
    let plus = |into: &mut [[f32; LANES]; 4], from: &[[f32; LANES]; 4]| into.iter_mut().zip(from).for_each(|(a, b)| add(a, b));
    for (i, row) in rows.iter().enumerate() {
        if let Some(low) = acc.first_mut() {
            plus(low, row);
        }
        carry(&mut acc, i.saturating_add(1), step, mask, rows.len(), plus);
    }
    let [mut low, rest @ ..] = acc;
    for level in &rest {
        plus(&mut low, level);
    }
    low
}

/// How many rows one level takes before it is carried up, as a shift and as a mask.
fn levels(size: usize) -> (u32, usize) {
    let log = usize::BITS.saturating_sub(size.saturating_sub(1).leading_zeros());
    let power = (log >> 2).max(4);
    (power, (1_usize << power).saturating_sub(1))
}

/// Carries the full levels up after `done` rows, as torch does at the end of every level of rows.
fn carry<T: Copy + Default>(acc: &mut [T; 4], done: usize, power: u32, mask: usize, size: usize, plus: impl Fn(&mut T, &T)) {
    let step = 1_usize << power;
    // torch carries only after a whole block of rows that fits below the size; the rest is added to the lowest level.
    if !done.is_multiple_of(step) || done > size {
        return;
    }
    let mut shift = power;
    for j in 1..4 {
        let (below, above) = acc.split_at_mut(j);
        if let (Some(low), Some(high)) = (below.last_mut(), above.first_mut()) {
            plus(high, low);
            *low = T::default();
        }
        if done & (mask << shift) != 0 {
            break;
        }
        shift = shift.saturating_add(power);
    }
}
