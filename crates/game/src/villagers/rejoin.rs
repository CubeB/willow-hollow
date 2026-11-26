//! Getting back to the day after a word with the player (#204). Where someone is comes
//! from their day and the clock alone (day.rs), so when they have stood to talk, their day
//! has them somewhere else by the time they are let go: further along their walk, or at
//! the spot they work at rather than where they turned to the player. Rather than be put
//! there at once, they walk to it: the gap between where they stood and where their day
//! has them is carried as a detour that eases out as they go, quicker than they walk, so
//! that they catch up with their day without hurrying. Nobody else's day is touched.

use glam::Vec3;
use worldgen::scale::m;

/// How fast the gap closes, in metres a second over the whole of it: for someone whose
/// day has them standing at a spot, about their walking pace; for someone walking, a
/// little less, on top of their walking, so that they lengthen their stride rather than
/// run.
const STILL_CLOSES: f32 = 1.0;
const WALKING_CLOSES: f32 = 0.6;
/// The least and the most time it takes, in seconds.
const SOONEST: f32 = 0.8;
const LONGEST: f32 = 12.0;
/// A gap less than this, in metres, is only turned through, not walked.
pub const NO_STEP: f32 = 0.3;

/// How long a gap `detour` (in voxels) takes to close, in seconds: by `walking` someone
/// whose day has them walking.
pub fn span(detour: Vec3, walking: bool) -> f32 {
    let metres = detour.length() / m(1.0);
    let closes = if walking { WALKING_CLOSES } else { STILL_CLOSES };
    (metres / closes).clamp(SOONEST, LONGEST)
}

/// How far the gap has closed at `k` (0 to 1) of its span: smoothly, setting off and
/// coming in gently.
pub fn ease(k: f32) -> f32 {
    let k = k.clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// What is left of the gap `detour` at `k` of its span, to add to where their day has
/// them.
pub fn offset(detour: Vec3, k: f32) -> Vec3 {
    detour * (1.0 - ease(k))
}

/// The way someone faces turned from `from` to `to` by `k` (0 to 1), the shorter way
/// round.
pub fn turn(from: f32, to: f32, k: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let d = (to - from + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    from + d * k.clamp(0.0, 1.0)
}

/// Which way someone faces at `k` of the span of closing `detour` from facing the player
/// (`from`), with their day facing them `to`: if their day has them `walking`, they turn
/// to the way it goes at once; if it has them still at a spot, they turn to face the way
/// they walk to it, and to the spot's own way as they come to it.
pub fn facing(detour: Vec3, from: f32, to: f32, walking: bool, k: f32) -> f32 {
    if walking || detour.length() < m(NO_STEP) {
        return turn(from, to, k * 4.0);
    }
    let towards = (-detour.z).atan2(-detour.x);
    if k < 0.85 { turn(from, towards, k * 5.0) } else { turn(towards, to, (k - 0.85) / 0.15) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gap_closes_smoothly_and_wholly() {
        let detour = Vec3::new(m(4.0), 0.0, m(-3.0));
        assert_eq!(offset(detour, 0.0), detour);
        assert!(offset(detour, 1.0).length() < 1e-5);
        assert!(offset(detour, 2.0).length() < 1e-5, "past its span it stays closed");
        // Every step closes it a little more, never jumping.
        let mut before = detour.length();
        let steps = 100;
        for i in 1..=steps {
            let now = offset(detour, i as f32 / steps as f32).length();
            assert!(now <= before + 1e-4, "the gap opened again at {i}");
            assert!(before - now < detour.length() * 0.02, "a jump at {i}: {before} to {now}");
            before = now;
        }
    }

    #[test]
    fn nobody_is_hurried_back_faster_than_a_walk() {
        // However far the day has gone on, the gap closes at no more than about a walk:
        // smoothstep's quickest is half as fast again as its mean.
        for metres in [0.1, 0.5, 2.0, 5.0, 10.0] {
            for walking in [false, true] {
                let detour = Vec3::new(m(metres), 0.0, 0.0);
                let t = span(detour, walking);
                assert!((SOONEST..=LONGEST).contains(&t));
                let fastest = metres / t * 1.5;
                assert!(fastest <= 1.6, "{metres} m closes at {fastest:.2} m/s walking {walking}");
            }
        }
        // A long way is a long walk, but never longer than LONGEST.
        assert_eq!(span(Vec3::new(m(100.0), 0.0, 0.0), false), LONGEST);
        assert!(span(Vec3::new(m(4.0), 0.0, 0.0), true) > span(Vec3::new(m(4.0), 0.0, 0.0), false));
    }

    #[test]
    fn they_turn_the_short_way_round() {
        let pi = std::f32::consts::PI;
        assert!((turn(0.1, -0.1, 1.0) - -0.1).abs() < 1e-5);
        let half = turn(pi - 0.1, -pi + 0.1, 0.5);
        assert!((half.rem_euclid(2.0 * pi) - pi).abs() < 1e-4, "{half}");
        // Walking back to a spot, they face the way they go, then the spot's own way.
        let same = |a: f32, b: f32| ((a - b + pi).rem_euclid(2.0 * pi) - pi).abs() < 1e-4;
        let detour = Vec3::new(m(3.0), 0.0, 0.0);
        assert!(same(facing(detour, 0.0, 1.0, false, 0.5), pi));
        assert!(same(facing(detour, 0.0, 1.0, false, 1.0), 1.0));
        assert!(same(facing(detour, 0.0, 1.0, true, 1.0), 1.0));
    }
}
