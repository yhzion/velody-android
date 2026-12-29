//! `difflib.SequenceMatcher(None, a, b, autojunk)`, as CPython 3.14 finds its blocks.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

/// What both have in common from these places on, for so many elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub a: usize,
    pub b: usize,
    pub size: usize,
}

pub struct Matcher<'t, T> {
    a: &'t [T],
    b: &'t [T],
    /// Where each element of `b` is. With `autojunk`, what is in more than a hundredth of a long `b` starts no block; it
    /// can still make one longer.
    places: HashMap<&'t T, Vec<usize>>,
}

impl<'t, T: Eq + Hash> Matcher<'t, T> {
    pub fn new(a: &'t [T], b: &'t [T], autojunk: bool) -> Self {
        let mut places: HashMap<&T, Vec<usize>> = HashMap::new();
        for (j, one) in b.iter().enumerate() {
            places.entry(one).or_default().push(j);
        }
        if autojunk && b.len() >= 200 {
            places.retain(|_, at| at.len() <= b.len() / 100 + 1);
        }
        Self { a, b, places }
    }

    fn longest(&self, in_a: Range<usize>, in_b: Range<usize>) -> Block {
        let mut best = Block { a: in_a.start, b: in_b.start, size: 0 };
        // How long the run is that ends at each place of `b`, for the element of `a` before this one.
        let mut runs: HashMap<usize, usize> = HashMap::new();
        for i in in_a.clone() {
            let mut now = HashMap::new();
            for &j in self.places.get(&self.a[i]).into_iter().flatten().skip_while(|j| **j < in_b.start).take_while(|j| **j < in_b.end) {
                let size = j.checked_sub(1).and_then(|before| runs.get(&before)).map_or(1, |run| run + 1);
                now.insert(j, size);
                if size > best.size {
                    best = Block { a: i + 1 - size, b: j + 1 - size, size };
                }
            }
            runs = now;
        }
        while best.a > in_a.start && best.b > in_b.start && self.a[best.a - 1] == self.b[best.b - 1] {
            best = Block { a: best.a - 1, b: best.b - 1, size: best.size + 1 };
        }
        while best.a + best.size < in_a.end && best.b + best.size < in_b.end && self.a[best.a + best.size] == self.b[best.b + best.size] {
            best.size += 1;
        }
        best
    }

    /// `get_matching_blocks`, without the empty one at the end.
    pub fn blocks(&self) -> Vec<Block> {
        let mut left = vec![(0..self.a.len(), 0..self.b.len())];
        let mut found = Vec::new();
        while let Some((in_a, in_b)) = left.pop() {
            let block = self.longest(in_a.clone(), in_b.clone());
            if block.size == 0 {
                continue;
            }
            if in_a.start < block.a && in_b.start < block.b {
                left.push((in_a.start..block.a, in_b.start..block.b));
            }
            if block.a + block.size < in_a.end && block.b + block.size < in_b.end {
                left.push((block.a + block.size..in_a.end, block.b + block.size..in_b.end));
            }
            found.push(block);
        }
        found.sort_unstable_by_key(|block| (block.a, block.b));
        let mut joined: Vec<Block> = Vec::with_capacity(found.len());
        for block in found {
            match joined.last_mut() {
                Some(last) if last.a + last.size == block.a && last.b + last.size == block.b => last.size += block.size,
                _ => joined.push(block),
            }
        }
        joined
    }

    /// The places that `get_opcodes` calls "equal", or "replace" with as many on one side as on the other.
    pub fn pairs(&self) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        let (mut a, mut b) = (0, 0);
        for block in self.blocks().into_iter().chain([Block { a: self.a.len(), b: self.b.len(), size: 0 }]) {
            if block.a - a == block.b - b {
                pairs.extend((a..block.a).zip(b..block.b));
            }
            pairs.extend((block.a..block.a + block.size).zip(block.b..block.b + block.size));
            (a, b) = (block.a + block.size, block.b + block.size);
        }
        pairs
    }

    pub fn ratio(&self) -> f64 {
        let all = self.a.len() + self.b.len();
        if all == 0 {
            return 1.0;
        }
        2.0 * self.blocks().iter().map(|block| block.size).sum::<usize>() as f64 / all as f64
    }
}

/// `SequenceMatcher(None, a, b, autojunk).ratio()` of two texts.
pub fn ratio(a: &str, b: &str, autojunk: bool) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    Matcher::new(&a, &b, autojunk).ratio()
}
