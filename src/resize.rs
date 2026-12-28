//! Decides when to ask the session for a new resolution.
//!
//! A request is only a proposal: servers may drop it (typically right after login), answer with
//! a different size, or not support resizing at all. Resending forever makes the desktop
//! flicker, so every target size gets a bounded number of tries.

pub type Size = (u32, u32);

const MAX_TRIES: u8 = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Send this size, then call `step` again in about a second.
    Send(Size),
    /// Nothing to do until the window changes again.
    Idle,
    /// The server never answered: let the client scale the picture instead.
    GiveUp,
}

#[derive(Debug, Default)]
pub struct Resizer {
    target: Size,
    tries: u8,
    settled: bool,
}

impl Resizer {
    /// `initial` is the size the connection was opened with, which needs no request.
    pub fn new(initial: Size) -> Self {
        Self { target: initial, tries: 0, settled: true }
    }

    pub fn step(&mut self, wanted: Size) -> Step {
        if wanted != self.target {
            *self = Self { target: wanted, tries: 0, settled: false };
        }
        if self.settled {
            return Step::Idle;
        }
        if self.tries >= MAX_TRIES {
            self.settled = true;
            return Step::GiveUp;
        }
        self.tries += 1;
        Step::Send(wanted)
    }

    /// The session reported its size. One that differs from the target is either the late
    /// answer to an older request (keep trying) or a clamp (the bounded tries end it).
    pub fn reported(&mut self, size: Size) {
        let near = |a: u32, b: u32| a.abs_diff(b) <= 1;
        if near(size.0, self.target.0) && near(size.1, self.target.1) {
            self.settled = true;
        } else if self.tries == 0 {
            // the server did not honor the size the connection was opened with
            self.settled = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_request_while_size_is_unchanged() {
        let mut r = Resizer::new((800, 600));
        assert_eq!(r.step((800, 600)), Step::Idle);
    }

    #[test]
    fn corrects_a_different_initial_size() {
        let mut r = Resizer::new((800, 600));
        r.reported((800, 600));
        assert_eq!(r.step((800, 600)), Step::Idle);
        r.reported((1024, 768));
        assert_eq!(r.step((800, 600)), Step::Send((800, 600)));
        r.reported((800, 600));
        assert_eq!(r.step((800, 600)), Step::Idle);
    }

    #[test]
    fn dropped_request_is_resent_until_confirmed() {
        let mut r = Resizer::new((800, 600));
        assert_eq!(r.step((1000, 700)), Step::Send((1000, 700)));
        assert_eq!(r.step((1000, 700)), Step::Send((1000, 700)));
        r.reported((1000, 699));
        assert_eq!(r.step((1000, 700)), Step::Idle);
    }

    #[test]
    fn clamping_server_does_not_loop_forever() {
        let mut r = Resizer::new((800, 600));
        let mut sends = 0;
        while let Step::Send(_) = r.step((1001, 700)) {
            sends += 1;
            r.reported((640, 480));
        }
        assert_eq!(sends, MAX_TRIES);
        assert_eq!(r.step((1001, 700)), Step::Idle);
        // a new window size starts over
        assert_eq!(r.step((900, 700)), Step::Send((900, 700)));
    }
}
