//! The members as one video shows them: who was where, who was before whom, and which feet stand.

use super::*;

/// Frames for which a foot stays: at the top of a jump it hangs for less.
const STILL: usize = 6;
/// Standing heights by which a standing foot may shiver in the picture.
const STAYS: f64 = 0.014;
/// Share of the smaller box that lies in the other.
const TOUCH: f64 = 0.3;
const HIDES: f64 = 0.7;
/// Big toe, small toe, heel and ankle, L and R.
const FEET: [([usize; 3], usize); 2] = [([20, 21, 22], 16), ([17, 18, 19], 15)];

impl Clip {
    /// The member as this video shows them; `None`: nowhere.
    pub fn person(&self, member: &str, log: &mut Vec<Conflict>) -> Option<Person> {
        self.person_for(member, log, Policy::Parity)
    }

    pub(super) fn person_for(&self, member: &str, log: &mut Vec<Conflict>, policy: Policy) -> Option<Person> {
        let (d, n) = (&self.data, self.n);
        let (mut a, mut b, mut track) = (vec![None; n], vec![0; n], vec![0_i64; n]);
        let (mut dup, mut doubt) = (vec![false; n], vec![false; n]);
        for &(t, _) in self.named.iter().filter(|(_, m)| m == member) {
            let mut own = vec![None; self.time.len()];
            for (row, (&frame, _)) in d.frame.iter().zip(&d.track).enumerate().filter(|(_, (_, track))| **track == t) {
                put(&mut own, frame, Some(row));
            }
            for i in 0..n {
                let (part, mut one, two) = (at(&self.part, i), at(&own, at(&self.low, i)), at(&own, at(&self.high, i)));
                // For a candidate the sampler uses the same picture twice only at an exact observation.
                if policy == Policy::Candidate && (one.is_none() || two.is_none()) {
                    continue;
                }
                if one.is_none() && part > 0.5 {
                    one = two;
                }
                let Some(one) = one.filter(|_| at(&self.valid, i)) else { continue };
                let two = two.filter(|_| part != 0.0).unwrap_or(one);
                if at(&a, i).is_some() {
                    put(&mut dup, i, true);
                }
                put(&mut a, i, Some(one));
                put(&mut b, i, two);
                put(&mut track, i, t);
                let last = if policy == Policy::Candidate { two } else { one };
                if self.doubtful.get(&t).is_some_and(|&from| at(&d.frame, last) >= from) {
                    put(&mut doubt, i, true);
                }
            }
        }
        let have: Vec<bool> = a.iter().map(Option::is_some).collect();
        if !have.contains(&true) {
            return None;
        }
        let who = [member.to_owned()];
        for (s, e) in runs(&dup) {
            log.push(self.note("duplicate", s, e, &who));
        }
        // where there is nobody, the last row stands in the Python; nothing is read there
        let last = d.frame.len().saturating_sub(1);
        let a: Vec<usize> = a.into_iter().map(|a| a.unwrap_or(last)).collect();
        let b: Vec<usize> = b.into_iter().zip(&have).map(|(b, &have)| if have { b } else { last }).collect();
        let mut body = Vec::with_capacity(n);
        let mut conf = Vec::with_capacity(n);
        let mut boxes = Vec::with_capacity(n);
        let mut deep = Vec::with_capacity(n);
        for (((&a, &b), &part), &have) in a.iter().zip(&b).zip(&self.part).zip(&have) {
            let (Some(xa), Some(xb), Some(sa), Some(sb), Some(za), Some(zb)) =
                (d.xy.get(a), d.xy.get(b), d.score.get(a), d.score.get(b), d.z.get(a), d.z.get(b))
            else {
                return None;
            };
            body.push(std::array::from_fn(|k| self.middle(mix_of(at(xa, k), at(xb, k), part))));
            conf.push(std::array::from_fn(|k| minimum(at(sa, k), at(sb, k)) * f64::from(u8::from(have))));
            let q = mix_of(at(&d.boxes, a), at(&d.boxes, b), part);
            let [x, y] = self.middle([q[0], q[1]]);
            let [right, below] = self.middle([q[2], q[3]]);
            boxes.push([x, y, right, below]);
            let foot = |z: &[f64; POINTS], toes: [usize; 3]| series::mean(&toes.map(|i| at(z, i)));
            deep.push([0, 1].map(|j| {
                let toes = at(&FEET.map(|(toes, _)| Some(toes)), j).unwrap_or_default();
                mix(foot(za, toes), foot(zb, toes), part)
            }));
        }
        let tall: Vec<f64> = body.iter().zip(&conf).zip(&boxes).map(|((body, conf), b)| tall(body, conf, *b)).collect();
        Some(Person {
            member: member.to_owned(),
            a,
            b,
            track,
            have,
            dup,
            doubt,
            suspect: Vec::new(),
            hidden: vec![false; n],
            touch: vec![false; n],
            body,
            conf,
            boxes,
            deep,
            tall,
            runs: Vec::new(),
            foot: vec![[[0.0; 2]; 2]; n],
            still: vec![[false; 2]; n],
            sees: vec![[false; 2]; n],
            piece: vec![-1; n],
        })
    }

    /// Two who are before each other: whose points are those of the other, and whether they came out as they went in.
    pub fn untangle(&mut self, log: &mut Vec<Conflict>) {
        self.untangle_for(log, Policy::Parity);
    }

    pub(in crate::formation) fn untangle_for(&mut self, log: &mut Vec<Conflict>, policy: Policy) {
        let mut people = std::mem::take(&mut self.people);
        let mut rest = people.as_mut_slice();
        while let Some((p, others)) = rest.split_first_mut() {
            for q in others.iter_mut() {
                self.cross(p, q, log, policy);
            }
            rest = others;
        }
        if policy == Policy::Candidate {
            // Do not let two uncertain views vouch for each other, or smooth their rows into a measured run.
            for p in &mut people {
                p.hidden.clone_from(&p.doubt);
            }
        }
        self.people = people;
    }

    fn cross(&self, p: &mut Person, q: &mut Person, log: &mut Vec<Conflict>, policy: Policy) {
        let n = self.n;
        let both: Vec<bool> = (0..n).map(|i| at(&p.have, i) && at(&q.have, i) && !at(&p.dup, i) && !at(&q.dup, i)).collect();
        if !both.contains(&true) {
            return;
        }
        let mut touch = vec![false; n];
        for (i, &both) in both.iter().enumerate() {
            let (bp, bq) = (at_of(&p.boxes, i), at_of(&q.boxes, i));
            let part = if both { share(bp, bq) } else { 0.0 };
            if policy == Policy::Candidate {
                // Identity was checked on the original joints, including unnamed neighbours. A box overlap alone
                // can prompt a check for a swap, but it cannot hide a measured dancer or extend an entrance.
                put(&mut touch, i, part > TOUCH && !at(&p.doubt, i) && !at(&q.doubt, i));
                continue;
            }
            let size = (at(&p.tall, i) + at(&q.tall, i)) / 2.0;
            let (mine, theirs) = (at_of(&p.body, i), at_of(&q.body, i));
            let (cp, cq) = (at_of(&p.conf, i), at_of(&q.conf, i));
            let shown: [bool; 17] = std::array::from_fn(|k| minimum(at(&cp, k), at(&cq, k)) > SEEN && both);
            let apart: [f64; 17] =
                std::array::from_fn(|k| series::norm(series::sub(at(&mine, k), at(&theirs, k))) * f64::from(u8::from(at(&shown, k))));
            let count = shown.iter().filter(|s| **s).count();
            let apart = series::sum(&apart) / count.max(1) as f64;
            let merged = count >= 6 && apart < 0.12 * size;
            let (lost, lower) = (both && (part > HIDES || merged), bp[3] - bq[3]);
            // who stands lower in the picture is in front; when nobody does, neither is known
            if lost && lower < 0.02 {
                put(&mut p.hidden, i, true);
            }
            if lost && lower > -0.02 {
                put(&mut q.hidden, i, true);
            }
            if both && part > TOUCH {
                put(&mut touch, i, true);
                put(&mut p.touch, i, true);
                put(&mut q.touch, i, true);
            }
        }
        let free: Vec<bool> = both.iter().zip(&touch).map(|(&both, &touch)| both && !touch).collect();
        let centres = |k: &Person| {
            (
                self.held(k.body.iter().map(|body| hips(body))),
                k.conf.iter().map(|conf| hips_seen(conf)).collect::<Vec<bool>>(),
                self.held(k.boxes.iter().map(|b| centre(*b))),
            )
        };
        let (one_hips, one_good, one_boxes) = centres(p);
        let (two_hips, two_good, two_boxes) = centres(q);
        let size: Vec<f64> = (0..n).map(|i| (at(&p.tall, i) + at(&q.tall, i)) / 2.0 * (-at_of(&self.turn, i).re).exp()).collect();
        let tied: Vec<bool> = free.iter().map(|free| !free).collect();
        for (s, e) in runs(&tied) {
            let Some(i) = s.checked_sub(1) else { continue };
            if e >= n || !touch.get(s..e).is_some_and(|t| t.contains(&true)) || at(&self.link, i) != at(&self.link, e) {
                continue;
            }
            let (k, j) = (e.saturating_sub(i).min(30), i.saturating_sub(5));
            let steady = j < i && (j..i).all(|t| at(&free, t) && at(&self.link, t) == at(&self.link, i));
            let pick = |good: &[bool], hips: &[Z], boxes: &[Z]| {
                let v = if [j, i, e].into_iter().all(|t| at(good, t)) { hips } else { boxes };
                let ahead = if steady {
                    at_of(v, i).minus(at_of(v, j)).scale(1.0 / i.saturating_sub(j) as f64).scale(k as f64)
                } else {
                    Z::default()
                };
                (at_of(v, i).plus(ahead), at_of(v, e))
            };
            let (x, one) = pick(&one_good, &one_hips, &one_boxes);
            let (y, two) = pick(&two_good, &two_hips, &two_boxes);
            let keep = one.minus(x).abs() + two.minus(y).abs();
            let swap = one.minus(y).abs() + two.minus(x).abs();
            if swap + 0.25 * at(&size, i) < keep {
                for v in [&mut *p, &mut *q] {
                    let after = at(&v.track, e);
                    for t in s..n {
                        if at(&v.have, t) && (at(&v.track, t) == after || t < e) {
                            put(&mut v.doubt, t, true);
                        }
                    }
                }
                log.push(self.note("crossing", s, e, &[p.member.clone(), q.member.clone()]));
            }
        }
    }

    /// Points without their shiver, and the feet that stand.
    pub fn settle(&mut self) {
        let mut people = std::mem::take(&mut self.people);
        for p in &mut people {
            self.steady(p);
            self.stand(p);
        }
        self.people = people;
    }

    fn steady(&self, p: &mut Person) {
        let [h, w] = self.data.size;
        p.suspect.clone_from(&p.doubt); // whom another video has cleared since does not vouch for others
        let used: Vec<bool> = (0..self.n).map(|i| at(&p.have, i) && !at(&p.hidden, i) && !at(&p.dup, i)).collect();
        p.runs = spans(&used, |i| {
            let before = i.saturating_sub(1);
            at(&self.link, i) != at(&self.link, before) || at(&p.track, i) != at(&p.track, before)
        });
        for (k, &(s, e)) in p.runs.iter().enumerate() {
            let length = e.saturating_sub(s);
            let good: Vec<[bool; BODY]> = p.conf.iter().skip(s).take(length).map(|c| c.map(|c| c > SEEN)).collect();
            p.piece.iter_mut().skip(s).take(length).for_each(|piece| *piece = i64::try_from(k).unwrap_or(-1));
            let Some(body) = p.body.get_mut(s..e) else { continue };
            for point in 0..BODY {
                let good: Vec<bool> = good.iter().map(|g| at(g, point)).collect();
                for c in 0..2 {
                    let mut column: Vec<f64> = body.iter().map(|row| at(&at(row, point), c)).collect();
                    skeleton::filled(&mut column, &good);
                    let soft = skeleton::soft(&column, 0.7).unwrap_or(column);
                    for (row, v) in body.iter_mut().zip(soft) {
                        row.iter_mut().skip(point).take(1).flat_map(|xy| xy.iter_mut().skip(c).take(1)).for_each(|x| *x = v);
                    }
                }
            }
            let wide = series::pad_edge(p.tall.get(s..e).unwrap_or(&[]), 15).unwrap_or_default();
            let mut window = [0.0; 31];
            for (tall, part) in p.tall.iter_mut().skip(s).take(length).zip(wide.windows(31)) {
                window.iter_mut().zip(part).for_each(|(to, v)| *to = *v);
                *tall = series::percentile(&mut window, 80.0).unwrap_or(f64::NAN);
            }
            let body = p.body.get(s..e).unwrap_or(&[]);
            for (j, (toes, ankle)) in FEET.into_iter().enumerate() {
                let used: Vec<usize> =
                    toes.into_iter().filter(|&i| good.iter().filter(|g| at(*g, i)).count().saturating_mul(2) > good.len()).collect();
                for (t, ((body, good), &tall)) in body.iter().zip(&good).zip(p.tall.get(s..e).unwrap_or(&[])).enumerate() {
                    let (foot, sees) = if let Some((&first, rest)) = used.split_first() {
                        let mut sum = rest.iter().fold(at(body, first), |sum, &i| series::add(sum, at(body, i)));
                        sum.iter_mut().for_each(|x| *x /= used.len() as f64);
                        (sum, used.iter().any(|&i| at(good, i)))
                    } else {
                        let [x, y] = at(body, ankle);
                        ([x + tall * 0.0, y + tall * 0.045], at(good, ankle))
                    };
                    let sees = sees && foot[0].abs() <= w / h / 2.0 && foot[1].abs() <= 0.5;
                    let row = s.saturating_add(t);
                    p.foot.iter_mut().skip(row).take(1).flat_map(|f| f.iter_mut().skip(j).take(1)).for_each(|f| *f = foot);
                    p.sees.iter_mut().skip(row).take(1).flat_map(|f| f.iter_mut().skip(j).take(1)).for_each(|f| *f = sees);
                }
            }
        }
    }

    fn stand(&self, p: &mut Person) {
        let tall: Vec<f64> = p.tall.iter().zip(&self.turn).map(|(tall, turn)| tall * (-turn.re).exp()).collect();
        for j in 0..2 {
            let z = self.held(p.foot.iter().map(|foot| at(foot, j)));
            let sees: Vec<bool> = p.sees.iter().map(|sees| at(sees, j)).collect();
            let changed = |i: usize| at(&p.piece, i) != at(&p.piece, i.saturating_sub(1));
            for (s, e) in spans(&sees, changed) {
                let Some(z) = z.get(s..e).filter(|z| z.len() >= STILL) else { continue };
                for still in p.still.iter_mut().skip(s).take(z.len()) {
                    still.iter_mut().skip(j).take(1).for_each(|still| *still = false);
                }
                for (w, window) in z.windows(STILL).enumerate() {
                    let ptp = |of: fn(&Z) -> f64| {
                        let (low, high) = window
                            .iter()
                            .map(of)
                            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| (minimum(low, v), maximum(high, v)));
                        high - low
                    };
                    let start = s.saturating_add(w);
                    if maximum(ptp(|z| z.re), ptp(|z| z.im)) <= STAYS * at(&tall, start) {
                        for still in p.still.iter_mut().skip(start).take(STILL) {
                            still.iter_mut().skip(j).take(1).for_each(|still| *still = true);
                        }
                    }
                }
            }
        }
    }
}
