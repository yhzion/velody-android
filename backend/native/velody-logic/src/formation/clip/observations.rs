//! A point travelling ten pixels a second on different source clocks, before calibration.

use super::{Clip, Footage, POINTS, Policy, Source, at};

fn pictures(t: &[f64], rows: &[(usize, f64)]) -> Footage {
    Footage {
        t: t.to_vec(),
        size: [100.0; 2],
        shot: vec![0.0; t.len()],
        flow: vec![[0.0; 4]; t.len()],
        camera_score: vec![1.0; t.len()],
        frame: rows.iter().map(|&(frame, _)| frame as f64).collect(),
        track: rows.iter().map(|&(_, track)| track).collect(),
        xy: rows.iter().map(|&(i, _)| [[50.0 + 10.0 * at(t, i), 50.0]; POINTS]).collect(),
        z: vec![[0.0; POINTS]; rows.len()],
        score: vec![[1.0; POINTS]; rows.len()],
        boxes: vec![[25.0, 10.0, 75.0, 90.0]; rows.len()],
    }
}

fn sample(data: Footage, frames: usize, policy: Policy) -> Result<Clip, &'static str> {
    let source = Source {
        kind: Some("wide".to_owned()),
        tracks: Some(vec![(1, "a".to_owned()), (2, "a".to_owned())]),
        offset: Some(0.0),
        data: Some(data),
        ..Source::default()
    };
    let mut clip = Clip::read(source, &["a".to_owned()], frames, &mut Vec::new(), policy)?;
    clip.untangle_for(&mut Vec::new(), policy);
    Ok(clip)
}

#[test]
fn resamples_the_original_clock_only_between_observations() -> Result<(), &'static str> {
    for hz in [24.0, 30000.0 / 1001.0, 30.0, 60.0] {
        let t: Vec<_> = (0..=60).map(|i| f64::from(i) / hz).collect();
        let rows: Vec<_> = (0..t.len()).map(|i| (i, 1.0)).collect();
        let clip = sample(pictures(&t, &rows), 31, Policy::Candidate)?;
        let person = clip.people.first().ok_or("missing member")?;
        assert_eq!(person.have, [true; 31]);
        assert_eq!(person.hidden, [false; 31]);
        for (i, body) in person.body.iter().enumerate() {
            let [x, _] = at(body, 0);
            assert!((x - i as f64 / 300.0).abs() < 1e-10, "{hz} Hz key {i}");
        }
    }
    Ok(())
}

#[test]
fn no_holds_at_boundaries_or_across_a_missing_row() -> Result<(), &'static str> {
    let rows = [(0, 1.0), (1, 1.0)];
    let keys = |data, policy| sample(data, 3, policy).map(|clip| clip.people.first().map(|p| p.have.clone()));
    let short = pictures(&[0.003, 1.0 / 30.0], &rows);
    assert_eq!(keys(short.clone(), Policy::Parity)?, Some(vec![true; 3]));
    assert_eq!(keys(short, Policy::Candidate)?, Some(vec![false, true, false]));
    assert_eq!(keys(pictures(&[0.0, 0.070], &rows), Policy::Candidate)?, Some(vec![true; 3]));
    assert_eq!(keys(pictures(&[0.0, 0.071], &rows), Policy::Candidate)?, Some(vec![true, false, false]));
    let missing = pictures(&[0.0, 0.04, 0.08], &[(0, 1.0), (2, 1.0)]);
    assert_eq!(keys(missing.clone(), Policy::Parity)?, Some(vec![true; 3]));
    assert_eq!(keys(missing, Policy::Candidate)?, Some(vec![true, false, false]));
    Ok(())
}

#[test]
fn a_fresh_track_requires_a_real_cut() -> Result<(), &'static str> {
    let mut data = pictures(&[0.0, 1.0 / 30.0], &[(0, 1.0), (1, 2.0)]);
    let hidden = |data| sample(data, 2, Policy::Candidate).map(|clip| clip.people.first().map(|p| p.hidden.clone()));
    assert_eq!(hidden(data.clone())?, Some(vec![false, true]));
    data.shot = vec![0.0, 1.0];
    assert_eq!(hidden(data.clone())?, Some(vec![false, false]));
    data.track.fill(1.0);
    assert_eq!(hidden(data)?, Some(vec![false, true]));
    Ok(())
}

#[test]
fn an_unnamed_copy_between_keys_is_not_a_second_dancer() -> Result<(), &'static str> {
    let mut data = pictures(&[0.0, 1.0 / 60.0, 1.0 / 30.0], &[(0, 1.0), (1, 9.0), (1, 1.0), (2, 1.0)]);
    let hidden = |data| sample(data, 2, Policy::Candidate).map(|clip| clip.people.first().map(|p| p.hidden.clone()));
    data.xy.get_mut(1).ok_or("neighbour")?.fill([60.0, 50.0]);
    assert_eq!(hidden(data.clone())?, Some(vec![false, false]));
    data.boxes.get_mut(1).ok_or("box")?.copy_from_slice(&[65.0, 10.0, 95.0, 90.0]);
    data.xy.get_mut(1).ok_or("neighbour")?.fill([50.5, 50.5]);
    assert_eq!(hidden(data)?, Some(vec![false, true]));
    Ok(())
}
