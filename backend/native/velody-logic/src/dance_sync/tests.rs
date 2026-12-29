use super::*;

#[test]
fn over_keeps_the_first_maximum_after_rounding_each_band() -> Result<(), Fault> {
    // NumPy 2.3.5. Both direct dot products are equal, but the first inverse rounds down at lag 1.
    let a = Table { width: 2, data: vec![0.35, 0.0, 0.4, 0.1, 0.4, 0.1] };
    let b = Table { width: 2, data: vec![1.0, 1.0] };
    assert_eq!(over(&a, &b)?, (2, 0.5198752284049988));

    // The two copies still tie after a 32-point transform. The first lag wins.
    let a = Table { width: 1, data: vec![0.0, 0.3, 0.4, -0.1, 0.0, 0.0, 0.0, 0.0, 0.3, 0.4, -0.1, 0.0, 0.0, 0.0, 0.0] };
    let b = Table { width: 1, data: vec![0.3, 0.4, -0.1] };
    assert_eq!(over(&a, &b)?, (1, 0.7071068286895752));
    Ok(())
}

#[test]
fn an_untied_peak_can_precede_the_start() {
    let a = Table { width: 1, data: vec![0.0, 2.0, -1.0] };
    let b = Table { width: 1, data: vec![0.0, 0.0, 2.0, -1.0] };
    assert_eq!(over(&a, &b), Ok((-1, 1.0)));
}

#[test]
fn lay_uses_the_rounded_whole_lag_and_confirms_a_matching_piece() -> Result<(), Fault> {
    let a = Table { width: 1, data: vec![1.0, 1e-9, -1e-9] };
    let b = Table { width: 1, data: vec![1.0; 3] };
    assert_eq!(lay(&a, &b)?, (0.0, 0.0, vec![]));

    let song = Table { width: 1, data: (0..806).map(|i| if i == 71 { 1.0 } else { 0.0 }).collect() };
    let video = Table { width: 1, data: std::iter::repeat_n(0.0, 9).chain(song.data.iter().copied()).collect() };
    assert_eq!(lay(&video, &song)?, (0.08979591836734693, 1.0, vec![[0.0, 8.04172335600907]]));
    Ok(())
}

#[test]
fn later_distinguishes_a_tie_from_a_stronger_first_peak() -> Result<(), Unlaid> {
    let sound = |middle| Table { width: 2, data: [0.35, middle, 0.4].into_iter().flat_map(|v| [v; 4]).collect() };
    assert_eq!(later(&sound(0.4), "AQ==:1")?, Some(0.039909297052154194));
    assert_eq!(later(&sound(0.41), "AQ==:1")?, Some(0.019954648526077097));
    Ok(())
}

#[test]
fn later_normalizes_in_float32_before_testing_clarity() -> Result<(), Unlaid> {
    // Adding one more value of 2/3 raises the float32 norm just above five. The unit peak falls below 0.2.
    let sound = |count| {
        let tail = (1..64).map(|i| if i <= count { 2.0 / 3.0 } else { 0.0 });
        Table { width: 2, data: std::iter::once(1.0).chain(tail).flat_map(|v| [v; 4]).collect() }
    };
    assert_eq!(later(&sound(53), "AQ==:1")?, Some(0.0));
    assert_eq!(later(&sound(54), "AQ==:1")?, None);
    Ok(())
}

#[test]
fn no_visible_frames_leave_motion_without_a_variance() -> Result<(), Fault> {
    let body = Danced { t: &[0.0, 0.15], way: &[[0.0; 3]; 2], turns: &[[[0.0; 3]; 17]; 2], lengths: Lengths::default() };
    let t = std::array::from_fn::<_, 60, _>(|i| i as f64 / 50.0);
    let (y, there) = motion(&body, &t)?;
    assert_eq!(there, [false; 60]);
    assert_eq!((y.rows(), y.width), (60, 22));
    assert!(y.data.iter().all(|v| v.is_nan()));
    Ok(())
}

#[test]
fn still_heights_keep_their_leave_one_out_fit() -> Result<(), Unlearned> {
    // Subtracting the long moving average leaves only roundoff in these two stationary poses.
    let t = std::array::from_fn::<_, 6, _>(|i| i as f64 * 0.15);
    let sound = Table { width: 6, data: vec![0.0; 18] };
    let song = |name, way| Song {
        name,
        body: Danced { t: &t, way, turns: &[[[0.0; 3]; 17]; 6], lengths: Lengths::default() },
        sound: &sound,
        beats: Beats { duration: 3.1, beats: &[0.1, 0.45, 0.8, 1.5, 2.2], downbeats: &[0] },
    };
    let (_, fits) = learn(&[song("low", &[[0.0, 0.625, 0.0]; 6]), song("high", &[[0.0, 0.75, 0.0]; 6])])?;
    let center = fits.first().and_then(|(_, fit)| fit.get(300)).ok_or(Fault::Index)?;
    assert!((center - 1.9652195839076134e-5).abs() < 1e-12, "static pose fit at zero lag: {center}");
    Ok(())
}
