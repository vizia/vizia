/// Unapplied wheel distance on one axis, in physical pixels.
#[derive(Default)]
pub(super) struct WheelScroll {
    remaining: f32,
}

impl WheelScroll {
    pub(super) fn push(&mut self, pixels: f32, position: f32, overflow: f32) {
        // Reversals start at the displayed offset, not the previous destination.
        if self.remaining * pixels < 0.0 {
            self.remaining = 0.0;
        }
        self.remaining = (self.remaining + pixels).clamp(-position, overflow - position);
    }

    pub(super) fn pending(&self) -> bool {
        self.remaining != 0.0
    }

    pub(super) fn advance(&mut self, seconds: f32) -> f32 {
        // Exponential decay keeps the response independent of the timer frequency.
        let before = self.remaining;
        self.remaining *= (-seconds / 0.03).exp();
        if self.remaining.abs() < 0.05 {
            self.remaining = 0.0;
        }
        before - self.remaining
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_notch_keeps_moving_and_settles() {
        let mut wheel = WheelScroll::default();
        let mut position = 0.0;
        for _ in 0..8 {
            wheel.push(0.125 * 60.0, position, 900.0);
            let step = wheel.advance(0.008);
            assert!(step > 0.0 && step < 7.5);
            position += step;
        }
        for _ in 0..30 {
            position += wheel.advance(0.016);
        }
        assert!(!wheel.pending());
        assert!((position - 60.0).abs() < 1e-4);
    }

    #[test]
    fn reversals_discard_pending_motion_and_edges_hold_no_excess() {
        let mut wheel = WheelScroll::default();
        wheel.push(60.0, 90.0, 100.0);
        assert_eq!(wheel.advance(1.0), 10.0);
        wheel.push(60.0, 100.0, 100.0);
        assert!(!wheel.pending());
        wheel.push(-60.0, 100.0, 100.0);
        let position = 100.0 + wheel.advance(0.016);
        wheel.push(0.25, position, 100.0);
        assert_eq!(wheel.advance(1.0), 0.25);
        wheel.push(-60.0, 0.0, 100.0);
        assert!(!wheel.pending());
    }

    #[test]
    fn elapsed_time_controls_motion() {
        let mut wheel = WheelScroll::default();
        wheel.push(40.0, 0.0, 900.0);
        let first = wheel.advance(0.016);
        assert!(first > 0.0 && first < 40.0);
        let mut split = WheelScroll::default();
        split.push(40.0, 0.0, 900.0);
        assert!((split.advance(0.008) + split.advance(0.008) - first).abs() < 1e-5);
    }
}
