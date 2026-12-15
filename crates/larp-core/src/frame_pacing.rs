//! Platform-independent frame scheduling extracted from AURA's GPU module.
//! GPL-3.0-or-later. Original pacing credits: SHADDER and MrEikka/jaxe.
use std::time::{Duration, Instant};

/// Compute wait and following deadline; preserve the existing late-frame policy.
pub fn plan_with(next: Option<Instant>, now: Instant, interval: Duration, even: bool) -> (Duration, Instant) {
    match next {
        Some(slot) if slot >= now => (slot - now, slot + interval),
        // Late by less than half an interval, catching up: no wait, the grid holds.
        Some(slot) if !even && now - slot < interval / 2 => (Duration::ZERO, slot + interval),
        // Late by more (a load, a hitch): the grid starts again from now.
        _ => (Duration::ZERO, now + interval),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_early_and_exact() {
        let t = Instant::now();
        let i = Duration::from_millis(50);
        assert_eq!(plan_with(None, t, i, true), (Duration::ZERO, t + i));
        assert_eq!(plan_with(Some(t + i), t, i, true), (i, t + i + i));
        assert_eq!(plan_with(Some(t), t, i, true), (Duration::ZERO, t + i));
    }

    #[test]
    fn late_frames_and_boundary() {
        let t = Instant::now();
        let i = Duration::from_millis(50);
        let late = t + Duration::from_millis(6);
        assert_eq!(plan_with(Some(t), late, i, true), (Duration::ZERO, late + i));
        assert_eq!(plan_with(Some(t), late, i, false), (Duration::ZERO, t + i));
        let boundary = t + i / 2;
        assert_eq!(plan_with(Some(t), boundary, i, false), (Duration::ZERO, boundary + i));
    }
}
