// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When a receiver shows and plays what came: at the group's delay (`sync.target`), its sound moved by what the host
//! measured (`sync.offset`) and by what the person at the screen chose (`sync.trim`), or as soon as it comes when they
//! took the screen out of step.

/// The furthest the person can move the sound, either way, and the steps it moves in (ms).
pub const LATER_MOST: i64 = 200;
pub const LATER_STEP: i64 = 5;

/// What a player needs to have waiting (microseconds).
const HAND: i64 = 45_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// How much later the sound plays (ms; below zero: earlier).
    pub later_ms: i64,
    /// As soon as it comes, out of step with other screens.
    pub live: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    /// The group's delay from capture to picture (sync.target).
    pub target: i64,
    /// How much later than the group's time the sound plays (sync.offset).
    pub offset: i64,
    pub choice: Choice,
    /// The host said a delay in this session: other screens show the same.
    pub grouped: bool,
    /// The longest a sound frame has taken to come, forgotten slowly.
    took: i64,
}

impl Timing {
    pub fn new(choice: Choice) -> Timing {
        Timing { choice, ..Default::default() }
    }

    pub fn set_target(&mut self, us: i64) {
        self.target = us;
        self.grouped |= us > 0;
    }

    fn delay(&self) -> i64 {
        if self.choice.live { 0 } else { self.target }
    }

    /// When to show a picture captured at `captured` (this computer's clock; 0: not measured yet, show it now).
    pub fn show(&self, captured: i64) -> i64 {
        if captured > 0 { captured + self.delay() } else { 0 }
    }

    /// When to play sound captured at `captured` that came at `now`.
    pub fn play(&mut self, captured: i64, now: i64) -> i64 {
        if captured <= 0 {
            return 0;
        }
        self.took = (now - captured).clamp(0, 1_000_000).max(self.took - 50);
        let offset = if self.choice.live { 0 } else { self.offset };
        captured + self.delay() + offset + (self.choice.later_ms * 1000).max(self.earliest_us())
    }

    /// Sound can't play before it has come.
    fn earliest_us(&self) -> i64 {
        -(self.delay() - self.took - HAND).max(0)
    }

    /// The earliest the sound can be moved to now (ms, 0 or less, in steps).
    pub fn earliest_ms(&self) -> i64 {
        (self.earliest_us() / 1000 / LATER_STEP * LATER_STEP).max(-LATER_MOST)
    }

    /// The person moves the sound: what is kept (in steps, no earlier than it can play).
    pub fn set_later(&mut self, ms: i64) -> i64 {
        self.choice.later_ms = (ms / LATER_STEP * LATER_STEP).clamp(self.earliest_ms(), LATER_MOST);
        self.choice.later_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_moves_and_the_picture_stays() {
        let mut t = Timing { offset: 10_000, ..Default::default() };
        t.set_target(200_000);
        assert_eq!(t.play(1_000_000, 1_020_000), 1_210_000);
        assert_eq!(t.set_later(37), 35);
        assert_eq!(t.play(1_000_000, 1_020_000), 1_245_000);
        assert_eq!(t.show(1_000_000), 1_200_000);
        assert_eq!((t.play(0, 5), t.show(0)), (0, 0));
    }

    #[test]
    fn no_earlier_than_it_has_come() {
        let mut t = Timing::default();
        t.set_target(150_000);
        t.play(1_000_000, 1_030_000);
        // 150 ms, less 30 on the way and 45 in hand.
        assert_eq!(t.earliest_ms(), -75);
        assert_eq!(t.set_later(-200), -75);
        assert_eq!(t.set_later(900), 200);
        // Alone, with no delay to use up, it can only be later.
        let mut t = Timing::default();
        t.play(1_000_000, 1_030_000);
        assert_eq!(t.set_later(-50), 0);
    }

    #[test]
    fn out_of_step_it_comes_as_soon_as_it_can() {
        let mut t = Timing { offset: 10_000, ..Default::default() };
        t.set_target(200_000);
        t.choice.live = true;
        assert!(t.grouped);
        assert_eq!((t.show(1_000_000), t.play(1_000_000, 1_020_000)), (1_000_000, 1_000_000));
    }
}
