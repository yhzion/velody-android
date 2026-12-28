//! The cameras of one video: from marks on the floor, or from feet whose places another video knows.

use super::*;

const CONTACTS: usize = 6;
/// Frames of the shortest link that is looked at.
const LINKED: usize = 15;

impl Clip {
    /// Gives a link the camera that was found for it.
    fn see(&mut self, link: i64, a: usize, b: usize, cam: &Fit, how: &'static str) {
        let (f, r) = views(cam.seeing.f, cam.seeing.r, cam.g, self.moves.get(a..b).unwrap_or(&[]));
        self.f.iter_mut().skip(a).zip(f).for_each(|(to, v)| *to = v);
        self.r.iter_mut().skip(a).zip(r).for_each(|(to, v)| *to = v);
        let length = b.saturating_sub(a);
        self.c.iter_mut().skip(a).take(length).for_each(|c| *c = cam.seeing.c);
        self.rms.iter_mut().skip(a).take(length).for_each(|rms| *rms = cam.rms);
        set(&mut self.how, link, How { how, rms: cam.rms, contacts: cam.count });
        self.why.retain(|(k, _)| *k != link);
    }

    /// Takes the camera of a link away again.
    pub fn forget(&mut self, link: i64, why: &'static str) {
        let Some(&(_, a, b)) = self.links.iter().find(|(k, ..)| *k == link) else { return };
        let length = b.saturating_sub(a);
        self.f.iter_mut().skip(a).take(length).for_each(|f| *f = f64::NAN);
        self.r.iter_mut().skip(a).take(length).for_each(|r| *r = [[f64::NAN; 3]; 3]);
        self.c.iter_mut().skip(a).take(length).for_each(|c| *c = [f64::NAN; 3]);
        self.how.retain(|(k, _)| *k != link);
        set(&mut self.why, link, why);
    }

    pub fn calibrate(&mut self, told: &[Calibration]) {
        for one in told {
            if one.t.is_none() && self.row_shot.last().is_some_and(|&shot| shot > 1) {
                for &(link, ..) in &self.links {
                    set(&mut self.why, link, "calibration_anchor");
                }
                return;
            }
            let row = one.t.map_or(0, |t| {
                let apart: Vec<f64> = self.data.t.iter().map(|at| -(at - t).abs()).collect();
                series::argmax(&apart).unwrap_or(0)
            });
            // a camera that stands is calibrated for its whole shot, any other one for as long as its movement is known
            let own = at(&self.row_link, row);
            let creeps = self.row_moves.iter().zip(&self.row_link).any(|(m, &k)| k == own && m.iter().any(|x| *x != 0.0));
            let links: Vec<(i64, usize, usize)> = self
                .links
                .iter()
                .copied()
                .filter(|&(k, a, b)| {
                    let first = self.row_link.partition_point(|&link| link < k);
                    at(&self.row_shot, first) == at(&self.row_shot, row)
                        && (k == own
                            || (self.kind == Kind::Wide
                                && !self.moves.get(a..b).unwrap_or(&[]).iter().flatten().any(|x| *x != 0.0)
                                && !creeps))
                })
                .collect();
            let Some((p, places)) = self.marks(one) else {
                for &(link, ..) in &links {
                    set(&mut self.why, link, "calibration");
                }
                continue;
            };
            let cam = fitted(&p, &places, &vec![0; p.len()], &[[0.0; 4]], 4);
            for (link, a, b) in links {
                let time = at(&self.time, row);
                let g = index(time * FPS as f64, b.saturating_sub(1)).max(a);
                match cam {
                    Err(why) => set(&mut self.why, link, why),
                    Ok(cam) => {
                        let moving = self.moves.get(a..b).unwrap_or(&[]).iter().flatten().any(|x| *x != 0.0);
                        if moving && (g as f64 / FPS as f64 - time).abs() > 0.05 {
                            set(&mut self.why, link, "calibration_anchor");
                        } else {
                            self.see(link, a, b, &Fit { g: g.saturating_sub(a), ..cam }, "calibrated");
                        }
                    }
                }
            }
        }
    }

    /// Pixels from the middle and the places on the stage they show; `None`: what was told cannot be read.
    pub fn marks(&self, told: &Calibration) -> Option<(Vec<[f64; 2]>, Vec<V3>)> {
        let [h, w] = self.data.size;
        let (mut px, places): (Vec<[f64; 2]>, Vec<[f64; 2]>) = if let Some(points) = told.points.as_ref().filter(|p| !p.is_null()) {
            let marks = numbers(points)?;
            let (rows, rest) = marks.as_chunks::<4>();
            if !rest.is_empty() {
                return None;
            }
            rows.iter().map(|&[x, y, sx, sz]| ([x, y], [sx, sz])).unzip()
        } else {
            let nine = numbers(told.homography.as_ref()?)?;
            let &[a, b, c, d, e, f, g, i, k] = nine.as_slice() else { return None };
            let through = [0.6, 0.8, 1.0]
                .into_iter()
                .flat_map(|y| [0.2, 0.5, 0.8].map(|x| [x * w, y * h]))
                .map(|[x, y]| ([x, y], series::apply([[a, b, c], [d, e, f], [g, i, k]], [x, y, 1.0])))
                .collect::<Vec<_>>();
            let side = through.get(7).map_or(f64::NAN, |(_, q)| q[2]);
            // on the side of the horizon on which the floor is
            through.into_iter().filter(|(_, q)| q[2] * side > 0.0).map(|(px, q)| (px, [q[0] / q[2], q[1] / q[2]])).unzip()
        };
        if !px.iter().chain(&places).flatten().all(|x| x.is_finite()) {
            return None;
        }
        if self.mirrored {
            px.iter_mut().for_each(|p| *p = [-p[0] + w, p[1] + 0.0]);
        }
        Some((px.into_iter().map(|p| self.middle(p)).collect(), places.into_iter().map(|[x, z]| [x, 0.0, z]).collect()))
    }

    /// The cameras nobody has calibrated, from feet that stand at places known from another video.
    pub fn fit(&mut self, known: Option<&[(String, Merged)]>) {
        for (link, a, b) in self.links.clone() {
            if self.how.iter().any(|(k, _)| *k == link) || self.why_of(link).is_some() {
                continue;
            }
            if b.saturating_sub(a) < LINKED {
                let lost = self.kind != Kind::Wide && at(&self.data.camera_score, at(&self.low, a)) < SURE;
                set(&mut self.why, link, if lost { "camera_motion" } else { "short_shot" });
                continue;
            }
            let Contacts { px, places, rows, count } = self.contacts(known, a, b);
            if count < CONTACTS {
                set(&mut self.why, link, if known.is_some_and(|k| !k.is_empty()) { "few_contacts" } else { "missing_calibration" });
                continue;
            }
            match fitted(&px, &places, &rows, self.moves.get(a..b).unwrap_or(&[]), CONTACTS) {
                Err(why) => set(&mut self.why, link, why),
                Ok(cam) => self.see(link, a, b, &Fit { count, ..cam }, "fitted"),
            }
        }
    }

    /// The feet that stand, between frames `a` and `b`, at places another video knows.
    pub fn contacts(&self, known: Option<&[(String, Merged)]>, a: usize, b: usize) -> Contacts {
        let mut out = Contacts::default();
        for p in &self.people {
            let Some((_, k)) = known.and_then(|known| known.iter().find(|(member, _)| *member == p.member)) else { continue };
            for j in 0..2 {
                let both: Vec<bool> = (a..b)
                    .map(|t| at(&at_of(&p.still, t), j) && at(&at_of(&k.planted, t), j) && at(&k.ok, t) && !at(&p.doubt, t))
                    .collect();
                for (s, e) in runs(&both) {
                    if e.saturating_sub(s) < 4 {
                        continue;
                    }
                    out.count = out.count.saturating_add(1);
                    // who stands for long also tells how the camera moves
                    for i in (s.saturating_add((e.saturating_sub(s) >> 1).min(15))..e).step_by(30) {
                        let t = a.saturating_add(i);
                        out.px.push(at(&at_of(&p.foot, t), j));
                        out.places.push(at(&at_of(&k.feet, t), j));
                        out.rows.push(i);
                    }
                }
            }
        }
        out
    }

    pub fn place(&self) -> Vec<Placed> {
        self.people.iter().map(|p| placed(self, p)).collect()
    }
}

/// The numbers of a value that `numpy` can make floats of, in their order; `None`: it cannot.
fn numbers(value: &Value) -> Option<Vec<f64>> {
    fn walk(value: &Value, out: &mut Vec<f64>) -> Option<Vec<usize>> {
        match value {
            Value::Array(items) => {
                let mut shape: Option<Vec<usize>> = None;
                for item in items {
                    let inner = walk(item, out)?;
                    if shape.as_ref().is_some_and(|s| *s != inner) {
                        return None;
                    }
                    shape = Some(inner);
                }
                let mut full = vec![items.len()];
                full.extend(shape.unwrap_or_default());
                return Some(full);
            }
            Value::Null => out.push(f64::NAN),
            Value::Bool(b) => out.push(f64::from(u8::from(*b))),
            Value::Number(n) => out.push(n.as_f64()?),
            Value::String(text) => out.push(num::float_of(text).ok()?),
            Value::Object(_) => return None,
        }
        Some(Vec::new())
    }
    let mut out = Vec::new();
    walk(value, &mut out)?;
    Some(out)
}
