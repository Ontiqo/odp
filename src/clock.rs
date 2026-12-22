// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! L5 clock: the receiver pings the host about once a second (`clock.ping {t1}` / `clock.pong {t1, t2, t3}`, the
//! NTP four-timestamp exchange) and keeps the offset from the samples with the shortest round trip, which are the
//! ones least bent by queueing. A sample can be wrong by at most half its round trip, plus what the clocks have
//! drifted since: the few with the least of both are used, however long ago they were, so minutes of a busy network (or
//! a busy receiver) don't move the estimate. Times are microseconds; each side uses its own monotonic clock.

/// One exchange: t1 the receiver sent, t2 the host received, t3 the host replied, t4 the receiver received.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t1: i64,
    pub t2: i64,
    pub t3: i64,
    pub t4: i64,
}

impl Sample {
    /// Host clock minus receiver clock.
    pub fn offset(&self) -> i64 {
        ((self.t2 - self.t1) + (self.t3 - self.t4)) / 2
    }
    /// Time on the network, both ways (excluding the host's own turnaround).
    pub fn rtt(&self) -> i64 {
        (self.t4 - self.t1) - (self.t3 - self.t2)
    }
}

/// The receiver's estimate of the host's clock.
#[derive(Default)]
pub struct Clock {
    samples: std::collections::VecDeque<Sample>,
    /// The surest ones, the surest first.
    best: Vec<Sample>,
}

/// How many recent samples are kept.
const KEEP: usize = 32;
/// How many of the surest are averaged.
const BEST: usize = 4;
/// How far two computers' clocks are taken to drift apart (parts per million).
const DRIFT_PPM: i64 = 50;

/// How unsure a sample is, for comparing samples only (each gets less sure with time at the same rate).
fn unsure(s: &Sample) -> i64 {
    s.rtt() / 2 - s.t4 / 1_000_000 * DRIFT_PPM
}

impl Clock {
    pub fn add(&mut self, s: Sample) {
        if s.rtt() < 0 {
            return; // impossible: a clock went backwards
        }
        // Two samples that can't both be right: one of the clocks was set, so what was known before is gone.
        let apart = |b: &Sample| (b.offset() - s.offset()).abs() > (b.rtt() + s.rtt()) / 2 + (s.t4 - b.t4).abs() / 1_000_000 * 4 * DRIFT_PPM + 1_000;
        if self.best.first().is_some_and(apart) {
            self.samples.clear();
            self.best.clear();
        }
        self.samples.push_back(s);
        if self.samples.len() > KEEP {
            self.samples.pop_front();
        }
        let at = self.best.partition_point(|b| unsure(b) < unsure(&s));
        self.best.insert(at, s);
        self.best.truncate(BEST);
    }

    /// Host clock minus this clock, from the surest samples; None before the first.
    pub fn offset(&self) -> Option<i64> {
        (!self.best.is_empty()).then(|| self.best.iter().map(Sample::offset).sum::<i64>() / self.best.len() as i64)
    }

    /// The shortest round trip seen recently.
    pub fn rtt(&self) -> Option<i64> {
        self.samples.iter().map(Sample::rtt).min()
    }

    /// A host time (a presentation time) on this clock.
    pub fn to_local(&self, host_us: i64) -> Option<i64> {
        self.offset().map(|o| host_us - o)
    }

    /// Drift between the two clocks in parts per million, from the oldest and newest of the best samples; None until
    /// there are samples at least 10 s apart.
    pub fn drift_ppm(&self) -> Option<f64> {
        let first = self.samples.front()?;
        let last = self.samples.back()?;
        let span = (last.t4 - first.t4) as f64;
        if span < 10_000_000.0 {
            return None;
        }
        Some((last.offset() - first.offset()) as f64 / span * 1_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host clock `offset` ahead, with `out` and `back` microseconds on the wire.
    fn sample(at: i64, offset: i64, out: i64, back: i64) -> Sample {
        let t1 = at;
        let t2 = t1 + out + offset;
        let t3 = t2 + 50;
        let t4 = t3 - offset + back;
        Sample { t1, t2, t3, t4 }
    }

    #[test]
    fn a_symmetric_link_gives_the_exact_offset() {
        let s = sample(1_000, 5_000_000, 300, 300);
        assert_eq!((s.offset(), s.rtt()), (5_000_000, 600));
    }

    #[test]
    fn queueing_on_some_samples_doesnt_move_the_estimate() {
        let mut c = Clock::default();
        for i in 0..20 {
            // Most exchanges wait in a queue one way; a few get straight through.
            let (out, back) = if i % 5 == 0 { (200, 200) } else { (200 + 4_000, 200) };
            c.add(sample(i * 1_000_000, 7_000, out, back));
        }
        assert_eq!(c.offset(), Some(7_000));
        assert_eq!(c.rtt(), Some(400));
        assert_eq!(c.to_local(1_007_000), Some(1_000_000));
    }

    /// Two minutes in which every answer waits 50 ms on its way back (a busy network, a busy receiver): the good
    /// samples from before still count, and the clocks' own drift (15 ppm) is followed again afterwards.
    #[test]
    fn a_long_busy_spell_doesnt_move_the_estimate() {
        let mut c = Clock::default();
        let drifted = |i: i64| 7_000 + i * 250_000 * 15 / 1_000_000;
        for i in 0..40 {
            c.add(sample(i * 250_000, drifted(i), 1_000, 1_000));
        }
        for i in 40..520 {
            c.add(sample(i * 250_000, drifted(i), 1_000, 50_000));
            assert!((c.offset().unwrap() - drifted(i)).abs() < 2_500, "{i}: {:?}", c.offset());
        }
        for i in 520..560 {
            c.add(sample(i * 250_000, drifted(i), 1_000, 1_000));
        }
        assert!((c.offset().unwrap() - drifted(560)).abs() < 300);
    }

    /// A clock that is set to another time is followed from the next sample.
    #[test]
    fn a_clock_that_is_set_is_followed_at_once() {
        let mut c = Clock::default();
        for i in 0..40 {
            c.add(sample(i * 250_000, 7_000, 300, 300));
        }
        c.add(sample(10_250_000, 900_000, 2_000, 2_000));
        assert_eq!(c.offset(), Some(900_000));
    }

    #[test]
    fn drift_shows_once_there_is_a_long_enough_span() {
        let mut c = Clock::default();
        c.add(sample(0, 1_000, 100, 100));
        assert_eq!(c.drift_ppm(), None);
        // 20 s later the host is 400 µs further ahead: 20 ppm.
        c.add(sample(20_000_000, 1_400, 100, 100));
        let d = c.drift_ppm().unwrap();
        assert!((d - 20.0).abs() < 0.5, "{d}");
    }
}

/// Clock datagrams on the media socket: `odpk` then, sealed on the media channel with the additional data `odp clock`,
/// a ping `P t1` (receiver to host) or a pong `Q t1 t2 t3` (host to receiver), each time an i64 in microseconds
/// big-endian. Media packets start with their version byte (1), so the two never mix.
pub const MAGIC: &[u8; 4] = b"odpk";
pub const AAD: &[u8] = b"odp clock";

/// A clock datagram's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Ping { t1: i64 },
    Pong { t1: i64, t2: i64, t3: i64 },
}

impl Probe {
    fn to_bytes(self) -> Vec<u8> {
        match self {
            Probe::Ping { t1 } => [&[b'P'][..], &t1.to_be_bytes()].concat(),
            Probe::Pong { t1, t2, t3 } => [&[b'Q'][..], &t1.to_be_bytes(), &t2.to_be_bytes(), &t3.to_be_bytes()].concat(),
        }
    }

    fn parse(b: &[u8]) -> Option<Probe> {
        let at = |i: usize| b.get(1 + i * 8..9 + i * 8).map(|s| i64::from_be_bytes(s.try_into().unwrap()));
        match *b.first()? {
            b'P' if b.len() == 9 => Some(Probe::Ping { t1: at(0)? }),
            b'Q' if b.len() == 25 => Some(Probe::Pong { t1: at(0)?, t2: at(1)?, t3: at(2)? }),
            _ => None,
        }
    }

    /// The datagram, sealed with this side's media sealer.
    pub fn seal(self, sealer: &mut crate::session::Sealer) -> Vec<u8> {
        [&MAGIC[..], &sealer.seal(AAD, &self.to_bytes())].concat()
    }

    /// A clock datagram opened with this side's media opener; None for anything else (a media packet, say).
    pub fn open(datagram: &[u8], opener: &mut crate::session::Opener) -> Option<Probe> {
        if datagram.len() < 4 || &datagram[..4] != MAGIC {
            return None;
        }
        Probe::parse(&opener.open(AAD, &datagram[4..])?)
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    use crate::keys::Identity;
    use crate::session::{Channel, Handshake, Role};

    #[test]
    fn pings_and_pongs_open_on_the_other_side_only() {
        let (hi, ri) = (Identity::generate(), Identity::generate());
        let (h, r) = (Handshake::start(Role::Host, &hi), Handshake::start(Role::Receiver, &ri));
        let (ho, ro) = (h.offer(), r.offer());
        let (hs, rs) = (h.sign(&hi, &ro), r.sign(&ri, &ho));
        let (mut host, mut receiver) = (h.finish(&ro, &rs, None).unwrap(), r.finish(&ho, &hs, None).unwrap());
        let ping = Probe::Ping { t1: 1_000 }.seal(receiver.sealer(Channel::Media));
        assert_eq!(Probe::open(&ping, host.opener(Channel::Media)), Some(Probe::Ping { t1: 1_000 }));
        let pong = Probe::Pong { t1: 1_000, t2: 5_000, t3: 5_010 }.seal(host.sealer(Channel::Media));
        assert_eq!(Probe::open(&pong, receiver.opener(Channel::Media)), Some(Probe::Pong { t1: 1_000, t2: 5_000, t3: 5_010 }));
        assert_eq!(Probe::open(&pong, receiver.opener(Channel::Media)), None, "replayed");
        assert_eq!(Probe::open(&[1, 1, 0, 0], receiver.opener(Channel::Media)), None, "a media packet");
    }
}
