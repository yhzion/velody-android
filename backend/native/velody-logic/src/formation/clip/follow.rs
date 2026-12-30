//! Shots and links of one video, and what every frame of the song sees of its pictures.

use super::*;

/// Seconds between two pictures over which a movement is a straight line.
const APART_S: f64 = 0.07;
/// Roundoff in subtracting the source offset, not a window in which to borrow a picture.
const ROUND_S: f64 = 1e-9;
/// Pictures without a measured movement of the camera that may be bridged.
const PATCH: usize = 3;
/// Standing heights in one picture: nobody moves so, only a cut does.
const LEAP: f64 = 0.35;

impl Clip {
    /// Shots and links, and who may no longer be who they were.
    pub fn cut(&mut self, log: &mut Vec<Conflict>) {
        self.cut_for(log, Policy::Parity);
    }

    pub(super) fn cut_for(&mut self, log: &mut Vec<Conflict>, policy: Policy) {
        let n = self.time.len();
        let [h, w] = self.data.size;
        let d = &self.data;
        let mut cut: Vec<bool> =
            std::iter::once(true).chain(d.shot.iter().zip(d.shot.iter().skip(1)).map(|(a, b)| a != b)).take(n).collect();
        let aspect = w / h;
        let mut moves: Vec<[f64; 4]> = d.flow.iter().map(|&[x, y, grown, turn]| [x * aspect, y, grown, turn]).collect();
        let mut sure: Vec<bool> = d.camera_score.iter().map(|s| *s >= SURE).collect();
        if self.kind == Kind::Wide {
            moves.iter_mut().zip(&sure).filter(|(_, sure)| !**sure).for_each(|(m, _)| *m = [0.0; 4]);
            sure.iter_mut().for_each(|s| *s = true);
        }
        moves.iter_mut().zip(&cut).filter(|(_, cut)| **cut).for_each(|(m, _)| *m = [0.0; 4]);
        // everybody from one picture to the next they are seen in, against what the background did
        let mut order: Vec<usize> = (0..d.frame.len()).collect();
        order.sort_by_key(|&i| (at(&d.track, i), at(&d.frame, i)));
        let size: Vec<f64> = d.boxes.iter().map(|b| maximum(b[3] - b[1], 1.0) / h).collect();
        struct Step {
            a: usize,
            b: usize,
            row: usize,
            next: bool,
            leap: f64,
        }
        let seen: Vec<bool> = d.score.iter().map(|s| hips_seen(s)).collect();
        let at_hips: Vec<Z> = d.xy.iter().map(|xy| Z::of(self.middle(hips(xy)))).collect();
        let at_boxes: Vec<Z> = d.boxes.iter().map(|b| Z::of(self.middle(centre(*b)))).collect();
        let steps: Vec<Step> = order
            .iter()
            .zip(order.iter().skip(1))
            .filter(|&(&a, &b)| at(&d.track, a) == at(&d.track, b))
            .map(|(&a, &b)| {
                let (row, before) = (at(&d.frame, b), at(&d.frame, a));
                let m = at(&moves, row);
                let (grow, went) = (Z { re: m[2], im: m[3] }.exp(), Z { re: m[0], im: m[1] });
                let apart = |z: &[Z]| at_of(z, b).minus(grow.times(at_of(z, a))).minus(went).abs() / at(&size, b);
                // points that leap alone are misread
                let by_hips = if at(&seen, a) && at(&seen, b) { apart(&at_hips) } else { f64::INFINITY };
                let leap = minimum(minimum(f64::INFINITY, by_hips), apart(&at_boxes));
                Step { a, b, row, next: row == before.saturating_add(1), leap }
            })
            .collect();
        self.doubtful.clear();
        let mut broken = vec![false; n];
        let mut leaping: Vec<usize> = steps.iter().filter(|s| s.next && s.leap > LEAP).map(|s| s.row).collect();
        leaping.sort_unstable();
        leaping.dedup();
        for r in leaping {
            if at(&cut, r) {
                continue;
            }
            let here: Vec<&Step> = steps.iter().filter(|s| s.next && s.row == r).collect();
            let mut leaps: Vec<f64> = here.iter().map(|s| s.leap).collect();
            if median(&mut leaps) > LEAP {
                let mut grown: Vec<f64> = here.iter().map(|s| (at(&size, s.b) / at(&size, s.a)).ln()).collect();
                let other = median(&mut grown).abs() > 0.15;
                if at(&sure, r) || other {
                    put(&mut cut, r, true);
                    log.push(self.note("unmarked_cut", self.frame(r), self.frame(r).saturating_add(1), &[]));
                }
                put(&mut broken, r, true);
            } else {
                for step in here.iter().filter(|s| s.leap > LEAP) {
                    let track = at(&self.data.track, step.b);
                    self.suspect("track_leap", track, r, log);
                }
            }
        }
        let d = &self.data;
        let (mut many, mut stay) = (vec![0_usize; n], vec![0_usize; n]);
        let count = |of: &mut Vec<usize>, i: usize| of.iter_mut().skip(i).take(1).for_each(|x| *x = x.saturating_add(1));
        d.frame.iter().for_each(|&f| count(&mut many, f));
        steps.iter().filter(|s| s.next).for_each(|s| count(&mut stay, s.row));
        let jumps: Vec<usize> =
            (1..n).filter(|&r| at(&many, r) >= 2 && at(&many, r.saturating_sub(1)) >= 2 && at(&stay, r) == 0 && !at(&cut, r)).collect();
        for r in jumps {
            put(&mut cut, r, true);
            log.push(self.note("unmarked_cut", self.frame(r), self.frame(r).saturating_add(1), &[]));
        }
        let mut shots = 0_i64;
        let shot: Vec<i64> = cut
            .iter()
            .map(|&cut| {
                shots = shots.saturating_add(i64::from(cut));
                shots
            })
            .collect();
        let mut farthest = vec![0.0; n];
        for s in steps.iter().filter(|s| s.next) {
            let most = maximum(at(&farthest, s.row), s.leap);
            put(&mut farthest, s.row, most);
        }
        // where nobody leaps it was a flash and no cut; nobody can be followed over a cut
        let over: Vec<(i64, usize)> = steps
            .iter()
            .filter(|s| at(&shot, at(&d.frame, s.a)) != at(&shot, s.row) && !(s.next && at(&farthest, s.row) <= LEAP))
            .map(|s| (at(&d.track, s.b), s.row))
            .collect();
        for (track, row) in over {
            self.suspect("track_across_cut", track, row, log);
        }
        let mut known = vec![true; n];
        let apart = if policy == Policy::Candidate { APART_S + ROUND_S } else { APART_S };
        let mut edge: Vec<bool> = (0..n)
            .map(|r| at(&cut, r) || at(&broken, r) || r == 0 || at(&self.time, r) - at(&self.time, r.saturating_sub(1)) > apart)
            .collect();
        for ((m, &cut), &broken) in moves.iter_mut().zip(&cut).zip(&broken) {
            if cut || broken {
                *m = [0.0; 4];
            }
        }
        let unsure: Vec<bool> = sure.iter().zip(&edge).map(|(&sure, &edge)| !sure && !edge).collect();
        for (s, e) in runs(&unsure) {
            let beside: Vec<[f64; 4]> = [s.checked_sub(1), Some(e)]
                .into_iter()
                .flatten()
                .filter(|&r| r < n && at(&sure, r) && !at(&edge, r))
                .map(|r| at(&moves, r))
                .collect();
            let length = e.saturating_sub(s);
            if let Some((&first, rest)) = beside.split_first().filter(|_| length <= PATCH) {
                let mut mean = rest.iter().fold(first, |sum, m| series::add(sum, *m));
                mean.iter_mut().for_each(|x| *x /= beside.len() as f64);
                moves.iter_mut().skip(s).take(length).for_each(|m| *m = mean);
                known.iter_mut().skip(s).take(length).for_each(|k| *k = false);
            } else {
                moves.iter_mut().skip(s).take(length).for_each(|m| *m = [0.0; 4]);
                edge.iter_mut().skip(s).take(length).for_each(|k| *k = true);
            }
        }
        moves.iter_mut().zip(&edge).filter(|(_, edge)| **edge).for_each(|(m, _)| *m = [0.0; 4]);
        let mut links = 0_i64;
        let link: Vec<i64> = edge
            .iter()
            .map(|&edge| {
                links = links.saturating_add(i64::from(edge));
                links
            })
            .collect();
        if self.kind == Kind::Wide {
            let all = vec![true; n];
            for (s, e) in spans(&all, |i| at(&link, i) != at(&link, i.saturating_sub(1))) {
                let mut gone = [0.0; 4];
                let stands = moves.get(s..e).unwrap_or(&[]).iter().all(|m| {
                    gone = series::add(gone, *m);
                    gone.iter().all(|x| x.abs() < 0.01)
                });
                if stands {
                    // a camera that stands does not creep away over a whole song
                    moves.iter_mut().skip(s).take(e.saturating_sub(s)).for_each(|m| *m = [0.0; 4]);
                }
            }
        }
        (self.row_shot, self.row_link, self.row_moves, self.row_known) = (shot, link, moves, known);
        if policy == Policy::Candidate {
            self.check_tracks(&mut order, log);
        }
    }

    pub(super) fn suspect(&mut self, kind: &str, track: i64, row: usize, log: &mut Vec<Conflict>) {
        if row < self.doubtful.get(&track).copied().unwrap_or(self.time.len()) {
            self.doubtful.insert(track, row);
            let who: Vec<String> = self.named.iter().filter(|(t, _)| *t == track).map(|(_, m)| m.clone()).collect();
            log.push(Conflict { track: Some(track), ..self.note(kind, self.frame(row), self.frame(row).saturating_add(1), &who) });
        }
    }

    /// What every frame of the song sees of the pictures.
    pub(super) fn sample(&mut self, policy: Policy) {
        let (s, n) = (&self.time, self.n);
        let link = &self.row_link;
        let (mut valid, mut low, mut high, mut part) =
            (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
        let (snap, hold, apart) = match policy {
            Policy::Parity => (0.004, 0.045, APART_S),
            Policy::Candidate => (ROUND_S, ROUND_S, APART_S + ROUND_S),
        };
        for frame in 0..n {
            let now = frame as f64 / FPS as f64;
            let below = series::place_of(s, now + snap, true).checked_sub(1);
            let lo = below.unwrap_or(0);
            let exact = (now - at(s, lo)).abs() <= hold;
            let hi = if policy == Policy::Candidate && exact { lo } else { lo.saturating_add(1).min(s.len().saturating_sub(1)) };
            let far = at(s, hi) - at(s, lo);
            let inside = hi > lo && at(link, hi) == at(link, lo) && far <= apart;
            valid.push(below.is_some() && (inside || exact));
            low.push(lo);
            high.push(hi);
            part.push(if inside { series::clip((now - at(s, lo)) / maximum(far, 1e-9), 0.0, 1.0) } else { 0.0 });
        }
        let of = |k: &[i64]| -> Vec<i64> { valid.iter().zip(&low).map(|(&v, &lo)| if v { at(k, lo) } else { -1 }).collect() };
        (self.link, self.shot) = (of(link), of(&self.row_shot));
        let mut gone = [0.0; 4];
        let sums: Vec<[f64; 4]> = self
            .row_moves
            .iter()
            .enumerate()
            .map(|(i, m)| {
                gone = if i == 0 { *m } else { series::add(gone, *m) };
                gone
            })
            .collect();
        let way: Vec<[f64; 4]> =
            low.iter().zip(&high).zip(&part).map(|((&lo, &hi), &part)| mix_of(at(&sums, lo), at(&sums, hi), part)).collect();
        let link = &self.link;
        self.moves = (0..n)
            .map(|i| {
                let before = i.saturating_sub(1);
                if i == 0 || at(link, i) != at(link, before) || !at(&valid, i) {
                    [0.0; 4]
                } else {
                    series::sub(at(&way, i), at(&way, before))
                }
            })
            .collect();
        let known = &self.row_known;
        self.known = valid.iter().zip(&low).zip(&high).map(|((&v, &lo), &hi)| v && at(known, lo) && at(known, hi)).collect();
        let mut stray = vec![false; s.len()];
        for (&frame, track) in self.data.frame.iter().zip(&self.data.track) {
            if !self.named.iter().any(|(t, _)| t == track) {
                put(&mut stray, frame, true);
            }
        }
        self.stray = low.iter().zip(&high).map(|(&lo, &hi)| at(&stray, lo) || at(&stray, hi)).collect();
        self.links.clear();
        for (a, b) in spans(&valid, |i| at(link, i) != at(link, i.saturating_sub(1))) {
            let key = at(link, a);
            match self.links.iter_mut().find(|(k, ..)| *k == key) {
                Some(entry) => (entry.1, entry.2) = (a, b),
                None => self.links.push((key, a, b)),
            }
        }
        self.turn = vec![Z::default(); n];
        self.back = vec![Z::default(); n];
        for &(_, a, b) in &self.links {
            let (turn, back) = held(self.moves.get(a..b).unwrap_or(&[]));
            self.turn.iter_mut().skip(a).zip(turn).for_each(|(to, v)| *to = v);
            self.back.iter_mut().skip(a).zip(back).for_each(|(to, v)| *to = v);
        }
        (self.valid, self.low, self.high, self.part) = (valid, low, high, part);
    }

    /// Points of every frame, where they would be if the camera of this link had not moved.
    pub(super) fn held(&self, p: impl Iterator<Item = [f64; 2]>) -> Vec<Z> {
        p.zip(self.turn.iter().zip(&self.back)).map(|(p, (&turn, &back))| Z::of(p).times(turn.negated().exp()).minus(back)).collect()
    }
}
