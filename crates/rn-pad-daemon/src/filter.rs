//! Ghost-input filter between the controller and the desktop shortcuts.
//!
//! The Vader 4 dongle can emit presses nobody made when the link drops. The
//! daemon never grabs the controller, so nothing here can affect a game: it
//! only decides what reaches rn-pad's own shortcuts.
//!
//! Mashing one button is human and always passes, and so is a fast sequence of
//! buttons. A ghost is more than `MAX_HELD` buttons down together, or
//! `FAST_COUNT` different buttons pressed within `FAST_WINDOW`, unless they
//! belong to one configured shortcut.

use crate::RawEvent;
use evdev::EventType;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Buttons wait this long, so a burst is dropped before it acts.
const SETTLE: Duration = Duration::from_millis(50);
/// The largest shortcut uses three buttons.
const MAX_HELD: usize = 3;
/// Different buttons pressed within the window that no person manages.
const FAST_COUNT: usize = 3;
const FAST_WINDOW: Duration = Duration::from_millis(20);
const QUIET_AFTER_CONNECT: Duration = Duration::from_millis(500);
const QUIET_AFTER_GHOST: Duration = Duration::from_millis(1000);
const HISTORY: Duration = Duration::from_secs(3);
const HISTORY_MAX: usize = 200;

const AXIS_GAS: u16 = 9;
const AXIS_BRAKE: u16 = 10;
const AXIS_HAT0X: u16 = 16;
const AXIS_HAT0Y: u16 = 17;
/// The whole d-pad counts as one button, so diagonals are not a combination.
const DPAD: u16 = 0xffff;

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Deliver now (sticks: no added latency).
    Now,
    /// Queued or ignored.
    Wait,
    /// Ghost burst: the caller must reset its input state.
    Ghost,
}

pub struct GhostFilter {
    queue: VecDeque<(Instant, RawEvent)>,
    held: HashSet<u16>,
    hat: (i32, i32),
    /// Last few press edges, for the speed rule.
    presses: VecDeque<(Instant, u16)>,
    /// Shortcuts pressed on purpose all at once.
    chords: Vec<HashSet<u16>>,
    /// Buttons that only count after being held for `hold`.
    hold_codes: HashSet<u16>,
    hold: Duration,
    holding: HashMap<u16, (Instant, RawEvent)>,
    /// Quiet time still required before input is trusted again.
    blocked: Option<Duration>,
    last_button: Instant,
    history: VecDeque<(Instant, RawEvent)>,
}

impl GhostFilter {
    pub fn new(
        now: Instant,
        hold_codes: HashSet<u16>,
        hold: Duration,
        chords: Vec<HashSet<u16>>,
    ) -> Self {
        Self {
            queue: VecDeque::new(),
            held: HashSet::new(),
            hat: (0, 0),
            presses: VecDeque::new(),
            chords,
            hold_codes,
            hold,
            holding: HashMap::new(),
            blocked: None,
            last_button: now,
            history: VecDeque::new(),
        }
    }

    /// Call on connect and on loss: nothing counts until the pad is at rest.
    pub fn restart(&mut self, now: Instant) {
        self.held.clear();
        self.hat = (0, 0);
        self.block(now, QUIET_AFTER_CONNECT);
    }

    fn block(&mut self, now: Instant, quiet: Duration) {
        self.queue.clear();
        self.holding.clear();
        self.presses.clear();
        self.blocked = Some(quiet);
        self.last_button = now;
    }

    pub fn push(&mut self, now: Instant, ev: RawEvent) -> Verdict {
        let is_key = ev.event_type == EventType::KEY.0;
        let is_abs = ev.event_type == EventType::ABSOLUTE.0;
        let is_hat = is_abs && matches!(ev.code, AXIS_HAT0X | AXIS_HAT0Y);
        let is_trigger = is_abs && matches!(ev.code, AXIS_GAS | AXIS_BRAKE);

        if is_key || is_hat {
            self.track(now, ev, is_key);
            if self.blocked.is_none() && (self.held.len() > MAX_HELD || self.too_fast(now)) {
                self.block(now, QUIET_AFTER_GHOST);
                return Verdict::Ghost;
            }
        }
        if self.blocked.is_some() {
            return Verdict::Wait;
        }
        if is_key || is_hat || is_trigger {
            self.queue.push_back((now, ev));
            return Verdict::Wait;
        }
        Verdict::Now
    }

    fn too_fast(&mut self, now: Instant) -> bool {
        while self
            .presses
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > FAST_WINDOW)
        {
            self.presses.pop_front();
        }
        let codes: HashSet<u16> = self.presses.iter().map(|(_, code)| *code).collect();
        codes.len() >= FAST_COUNT && !self.chords.iter().any(|chord| codes.is_subset(chord))
    }

    fn track(&mut self, now: Instant, ev: RawEvent, is_key: bool) {
        self.last_button = now;
        let (code, down) = if is_key {
            (ev.code, ev.value != 0)
        } else {
            if ev.code == AXIS_HAT0X {
                self.hat.0 = ev.value;
            } else {
                self.hat.1 = ev.value;
            }
            (DPAD, self.hat != (0, 0))
        };
        if down {
            if self.held.insert(code) {
                self.presses.push_back((now, code));
            }
        } else {
            self.held.remove(&code);
        }
        self.history.push_back((now, ev));
        while self.history.len() > HISTORY_MAX
            || self
                .history
                .front()
                .is_some_and(|(t, _)| now.duration_since(*t) > HISTORY)
        {
            self.history.pop_front();
        }
    }

    /// Events that have waited long enough. Call on every loop turn.
    pub fn due(&mut self, now: Instant) -> Vec<RawEvent> {
        if let Some(quiet) = self.blocked {
            if self.held.is_empty() && now.duration_since(self.last_button) >= quiet {
                self.blocked = None;
            }
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some((at, ev)) = self.queue.front().copied() {
            if now.duration_since(at) < SETTLE {
                break;
            }
            self.queue.pop_front();
            if ev.event_type == EventType::KEY.0 && self.hold_codes.contains(&ev.code) {
                if ev.value != 0 {
                    self.holding.entry(ev.code).or_insert((at, ev));
                    continue;
                }
                if self.holding.remove(&ev.code).is_some() {
                    continue; // Released too early: neither edge is delivered.
                }
            }
            out.push(ev);
        }
        let hold = self.hold;
        self.holding.retain(|_, (at, ev)| {
            let ready = now.duration_since(*at) >= hold;
            if ready {
                out.push(*ev);
            }
            !ready
        });
        out
    }

    /// Recent button edges with their age in ms, for the log.
    pub fn history(&self, now: Instant) -> String {
        self.history
            .iter()
            .filter(|(t, _)| now.duration_since(*t) <= HISTORY)
            .map(|(t, ev)| {
                let kind = if ev.event_type == EventType::KEY.0 {
                    "b"
                } else {
                    "hat"
                };
                let ms = now.duration_since(*t).as_millis();
                format!("-{ms}ms:{kind}{}={}", ev.code, ev.value)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: u16 = 398;

    fn key(code: u16, value: i32) -> RawEvent {
        RawEvent {
            event_type: EventType::KEY.0,
            code,
            value,
        }
    }
    fn abs(code: u16, value: i32) -> RawEvent {
        RawEvent {
            event_type: EventType::ABSOLUTE.0,
            code,
            value,
        }
    }
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn filter(t: Instant) -> GhostFilter {
        GhostFilter::new(
            t,
            HashSet::from([HOME]),
            ms(400),
            vec![HashSet::from([310, 311, 318])],
        )
    }

    #[test]
    fn mashing_one_button_passes_whole() {
        let t = Instant::now();
        let mut f = filter(t);
        let mut got = 0;
        for i in 0..40 {
            // 20 presses per second, faster than people manage.
            assert_eq!(f.push(t + ms(i * 50), key(304, 1)), Verdict::Wait);
            assert_eq!(f.push(t + ms(i * 50 + 25), key(304, 0)), Verdict::Wait);
            got += f.due(t + ms(i * 50 + 25)).len();
        }
        got += f.due(t + ms(5000)).len();
        assert_eq!(got, 80);
    }

    #[test]
    fn fast_sequence_of_different_buttons_passes() {
        let t = Instant::now();
        let mut f = filter(t);
        for (i, code) in [304, 305, 307, 308, 310, 311, 317, 318].iter().enumerate() {
            let at = t + ms(i as u64 * 30);
            assert_eq!(f.push(at, key(*code, 1)), Verdict::Wait);
            assert_eq!(f.push(at + ms(20), key(*code, 0)), Verdict::Wait);
        }
        assert_eq!(f.due(t + ms(1000)).len(), 16);
    }

    #[test]
    fn three_button_chord_and_diagonal_pass() {
        let t = Instant::now();
        let mut f = filter(t);
        for code in [310, 311, 318] {
            assert_eq!(f.push(t, key(code, 1)), Verdict::Wait);
        }
        assert_eq!(f.due(t + ms(60)).len(), 3);
        for code in [310, 311, 318] {
            f.push(t + ms(70), key(code, 0));
        }
        f.push(t + ms(80), abs(AXIS_HAT0X, 1));
        f.push(t + ms(80), abs(AXIS_HAT0Y, -1));
        assert_eq!(f.held.len(), 1);
    }

    #[test]
    fn three_different_buttons_at_once_are_a_ghost() {
        let t = Instant::now();
        let mut f = filter(t);
        f.push(t, key(304, 1));
        f.push(t + ms(10), key(305, 1));
        assert_eq!(f.push(t + ms(20), key(307, 1)), Verdict::Ghost);
        // Same buttons at a human pace.
        let mut f = filter(t);
        f.push(t, key(304, 1));
        f.push(t + ms(15), key(305, 1));
        assert_eq!(f.push(t + ms(30), key(307, 1)), Verdict::Wait);
    }

    #[test]
    fn one_button_bouncing_is_not_a_ghost() {
        let t = Instant::now();
        let mut f = filter(t);
        for i in 0..20 {
            assert_eq!(
                f.push(t + ms(i), key(304, (i % 2 == 0) as i32)),
                Verdict::Wait
            );
        }
    }

    #[test]
    fn burst_is_dropped_and_blocks_until_quiet() {
        let t = Instant::now();
        let mut f = filter(t);
        f.push(t, abs(AXIS_HAT0X, 1));
        f.push(t, key(319, 1));
        assert_eq!(f.push(t + ms(5), key(318, 1)), Verdict::Ghost);
        assert_eq!(f.push(t + ms(9), key(704, 1)), Verdict::Wait);
        assert!(f.due(t + ms(5000)).is_empty(), "still held");
        for code in [319, 318, 704] {
            f.push(t + ms(5000), key(code, 0));
        }
        f.push(t + ms(5000), abs(AXIS_HAT0X, 0));
        f.due(t + ms(5900));
        assert!(f.blocked.is_some());
        f.due(t + ms(6000));
        assert!(f.blocked.is_none());
        f.push(t + ms(6100), key(304, 1));
        assert_eq!(f.due(t + ms(6150)).len(), 1);
    }

    #[test]
    fn reconnect_ignores_input_until_rest() {
        let t = Instant::now();
        let mut f = filter(t);
        f.push(t, key(304, 1));
        f.restart(t + ms(10));
        f.push(t + ms(20), key(HOME, 1));
        assert_eq!(f.push(t + ms(20), abs(0, 255)), Verdict::Wait);
        assert!(f.due(t + ms(2000)).is_empty());
        f.push(t + ms(2000), key(HOME, 0));
        f.due(t + ms(2500));
        assert_eq!(f.push(t + ms(2501), abs(0, 255)), Verdict::Now);
    }

    #[test]
    fn hold_button_needs_the_hold() {
        let t = Instant::now();
        let mut f = filter(t);
        f.push(t, key(HOME, 1));
        f.push(t + ms(100), key(HOME, 0));
        assert!(f.due(t + ms(1000)).is_empty(), "a tap does nothing");
        f.push(t + ms(2000), key(HOME, 1));
        assert!(f.due(t + ms(2399)).is_empty());
        assert_eq!(f.due(t + ms(2400)).len(), 1);
        f.push(t + ms(2500), key(HOME, 0));
        assert_eq!(f.due(t + ms(2550)).len(), 1);
    }
}
