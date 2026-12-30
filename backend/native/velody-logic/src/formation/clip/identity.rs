//! Candidate evidence in source pictures, before a 30 Hz sample can hide a missing or duplicated detection.

use super::{BTreeMap, Clip, Conflict, Data, at, centre, series, share};

/// Shoulders, hips, knees and ankles. A different predicted hand is not a second body.
const SUPPORT: [usize; 8] = [5, 6, 11, 12, 13, 14, 15, 16];

fn ambiguous(d: &Data, a: usize, b: usize) -> bool {
    let (Some(x), Some(y), Some(left), Some(right)) = (d.xy.get(a), d.xy.get(b), d.score.get(a), d.score.get(b)) else {
        return true;
    };
    let (p, q) = (at(&d.boxes, a), at(&d.boxes, b));
    let height = (p[3] - p[1]).min(q[3] - q[1]).max(1.0);
    let mut together = 0_usize;
    let mut apart = 0_usize;
    for k in SUPPORT {
        if at(left, k).min(at(right, k)) >= 0.4 {
            if series::norm(series::sub(at(x, k), at(y, k))) > 0.035 * height {
                apart = apart.saturating_add(1);
                if apart >= 4 {
                    return false;
                }
            } else {
                together = together.saturating_add(1);
            }
        }
    }
    // Pose copies can have different boxes. In a close pair require four independently separated joints.
    together >= 4 || x.get(5..17) == y.get(5..17) || share(p, q) > 0.7 || series::norm(series::sub(centre(p), centre(q))) < 0.12 * height
}

impl Clip {
    /// A track number only vouches for one continuous run. A cut needs a fresh named track; another calibrated
    /// view may still cover a loss. Keep the first doubtful picture, including at source rates above 30 Hz.
    pub(super) fn check_tracks(&mut self, order: &mut [usize], log: &mut Vec<Conflict>) {
        let d = &self.data;
        let named: BTreeMap<_, _> = self.named.iter().map(|(track, member)| (*track, member.as_str())).collect();
        let mut previous = BTreeMap::new();
        let mut last = BTreeMap::new();
        let mut lost = BTreeMap::new();
        order.sort_unstable_by_key(|&i| (at(&d.frame, i), at(&d.track, i)));
        for picture in order.chunk_by(|&a, &b| at(&d.frame, a) == at(&d.frame, b)) {
            for &a in picture {
                let track = at(&d.track, a);
                let Some(&member) = named.get(&track) else { continue };
                let frame = at(&d.frame, a);
                for &b in picture {
                    let other = at(&d.track, b);
                    if other == track || (other < track && named.contains_key(&other)) {
                        continue;
                    }
                    if named.get(&other) == Some(&member) || ambiguous(d, a, b) {
                        for id in [track, other] {
                            lost.entry(id).or_insert((frame, "duplicate"));
                        }
                    }
                }
                if let Some(before) = previous.insert(track, frame)
                    && (frame.checked_sub(1) != Some(before) || self.row_link.get(before) != self.row_link.get(frame))
                {
                    lost.entry(track).or_insert((frame, "crossing"));
                }
                if let Some((before, other)) = last.insert(member, (frame, track))
                    && track != other
                    && d.shot.get(before) == d.shot.get(frame)
                {
                    // Even a wholesale change of tracker IDs can look like an inferred cut. Only an actual shot
                    // change separates adjacent assignments for one member.
                    lost.entry(track).or_insert((frame, "crossing"));
                }
            }
        }
        for (track, (frame, reason)) in lost {
            self.suspect(reason, track, frame, log);
        }
    }
}
