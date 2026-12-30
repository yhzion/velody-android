//! Beat This! removes six frames of context on either side of each prediction.

pub(crate) const BORDER: usize = 6;
const STEP: usize = 1500 - 2 * BORDER;

/// One chunk of the full mel spectrogram to feed to the model.
///
/// `input` holds the real rows of the full spectrogram; the caller pads
/// them with `left` and `right` zero rows before inference. After
/// removing 6 rows on both sides of the prediction, the caller discards
/// `skip` already-owned rows and appends the rest, so earlier
/// predictions are never overwritten.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub(crate) input: std::ops::Range<usize>,
    pub(crate) left: usize,
    pub(crate) right: usize,
    pub(crate) skip: usize,
}

/// Shift the last window back to full length. In the overlap the earlier predictions win.
pub(crate) fn chunks(frames: usize) -> impl Iterator<Item = Chunk> {
    (0..frames).step_by(STEP).map(move |owned| {
        let first = owned.min(frames.saturating_sub(STEP));
        let end = first.saturating_add(STEP).min(frames);
        let context = BORDER.min(frames.saturating_sub(end));
        Chunk {
            input: first.saturating_sub(BORDER)..end.saturating_add(context),
            left: BORDER.saturating_sub(first),
            right: BORDER.saturating_sub(context),
            skip: owned.saturating_sub(first),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Chunk, chunks};

    fn plan(frames: usize) -> Vec<Chunk> {
        chunks(frames).collect()
    }

    fn chunk(input: std::ops::Range<usize>, left: usize, right: usize, skip: usize) -> Chunk {
        Chunk { input, left, right, skip }
    }

    #[test]
    fn empty_has_no_chunks() {
        assert_eq!(plan(0), Vec::new());
    }

    #[test]
    fn single_frame_is_one_short_chunk() {
        assert_eq!(plan(1), vec![chunk(0..1, 6, 6, 0)]);
    }

    #[test]
    fn one_full_step_is_one_chunk() {
        assert_eq!(plan(1488), vec![chunk(0..1488, 6, 6, 0)]);
    }

    #[test]
    fn first_frame_past_one_step_shifts_last_chunk_to_minus_five() {
        // Reference starts are [-6, 1482]; the last becomes 1489 - 1494.
        assert_eq!(plan(1489), vec![chunk(0..1489, 6, 5, 0), chunk(0..1489, 5, 6, 1487)]);
    }

    #[test]
    fn shift_to_zero_when_frames_is_1494() {
        assert_eq!(plan(1494), vec![chunk(0..1494, 6, 0, 0), chunk(0..1494, 0, 6, 1482)]);
    }

    #[test]
    fn two_steps_share_no_post_crop_rows() {
        assert_eq!(plan(2976), vec![chunk(0..1494, 6, 0, 0), chunk(1482..2976, 0, 6, 0)]);
    }

    #[test]
    fn first_frame_past_two_steps_shifts_last_chunk_by_one() {
        // Reference starts are [-6, 1482, 2970]; the last becomes 2977 - 1494.
        assert_eq!(plan(2977), vec![chunk(0..1494, 6, 0, 0), chunk(1482..2977, 0, 5, 0), chunk(1483..2977, 0, 6, 1487),]);
    }

    #[test]
    fn shifted_last_chunk_overlaps_previous_by_all_but_24_rows() {
        assert_eq!(plan(3000), vec![chunk(0..1494, 6, 0, 0), chunk(1482..2982, 0, 0, 0), chunk(1506..3000, 0, 6, 1464),]);
    }
}
