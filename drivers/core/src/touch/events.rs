// SPDX-License-Identifier: Apache-2.0

use super::TouchPoint;
use crate::{DeviceError, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum TouchEventKind {
    Down = 1,
    Move = 2,
    Up = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TouchEvent {
    pub kind: TouchEventKind,
    pub point: TouchPoint,
    /// Wrapping scheduler tick captured by the producer.
    pub tick: u32,
}

impl TouchEvent {
    /// Serialize into one M7 queue cell with explicit little-endian fields.
    pub fn to_message(self) -> [u8; 32] {
        let mut message = [0; 32];
        message[0] = self.kind as u8;
        message[1..3].copy_from_slice(&self.point.x.to_le_bytes());
        message[3..5].copy_from_slice(&self.point.y.to_le_bytes());
        message[5..9].copy_from_slice(&self.tick.to_le_bytes());
        message
    }

    pub fn from_message(message: [u8; 32]) -> Result<Self> {
        let kind = match message[0] {
            1 => TouchEventKind::Down,
            2 => TouchEventKind::Move,
            3 => TouchEventKind::Up,
            _ => return Err(DeviceError::InvalidArgument),
        };
        if message[9..].iter().any(|&byte| byte != 0) {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(Self {
            kind,
            point: TouchPoint {
                x: u16::from_le_bytes([message[1], message[2]]),
                y: u16::from_le_bytes([message[3], message[4]]),
            },
            tick: u32::from_le_bytes([message[5], message[6], message[7], message[8]]),
        })
    }
}

/// A nonblocking FIFO producer, normally backed by the scheduled M7 queue.
/// `WouldBlock` means full. An error must leave the event uncommitted.
pub trait EventSink {
    fn try_send(&mut self, event: TouchEvent) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactState {
    Released,
    /// No state transition can be inferred from this sample.
    Invalid,
    Pressed(TouchPoint),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EventStats {
    /// Full-queue Move attempts and the two edges of each contact that ended
    /// before its Down could be committed. Saturates at `u32::MAX`.
    pub dropped: u32,
    /// Changed positions deferred by the Move cadence. Saturates at `u32::MAX`.
    pub coalesced: u32,
}

#[derive(Clone, Copy)]
struct TimedPoint {
    point: TouchPoint,
    tick: u32,
}

impl TimedPoint {
    fn event(self, kind: TouchEventKind) -> TouchEvent {
        TouchEvent {
            kind,
            point: self.point,
            tick: self.tick,
        }
    }
}

/// Single-worker state machine for a dedicated FIFO. Once Down commits, Up is
/// retried ahead of all new contacts. An unannounced contact that ends while
/// the sink is unavailable can be discarded without leaving a consumer pressed.
pub struct TouchEvents {
    physical: Option<TimedPoint>,
    announced: Option<TimedPoint>,
    pending_up: Option<TimedPoint>,
    minimum_move_ticks: u32,
    stats: EventStats,
}

impl TouchEvents {
    pub fn new(minimum_move_ticks: u32) -> Result<Self> {
        if minimum_move_ticks > i32::MAX as u32 {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(Self {
            physical: None,
            announced: None,
            pending_up: None,
            minimum_move_ticks,
            stats: EventStats::default(),
        })
    }

    /// Feed observations in chronological order at least once per tick wrap.
    /// Call periodically even while released to give a pending Up another try.
    pub fn observe(
        &mut self,
        observation: ContactState,
        tick: u32,
        sink: &mut impl EventSink,
    ) -> Result<()> {
        let changed_position = match observation {
            ContactState::Released => {
                if let Some(last) = self.physical.take() {
                    if self.pending_up.is_none() && self.announced.is_some() {
                        self.pending_up = Some(TimedPoint { tick, ..last });
                    } else {
                        self.stats.dropped = self.stats.dropped.saturating_add(2);
                    }
                }
                false
            }
            ContactState::Invalid => false,
            ContactState::Pressed(point) => {
                let changed = self.physical.is_some_and(|last| last.point != point);
                if changed || self.physical.is_none() {
                    self.physical = Some(TimedPoint { point, tick });
                }
                changed
            }
        };
        self.flush(sink)?;

        if let (ContactState::Pressed(point), Some(last), None) =
            (observation, self.announced, self.pending_up)
            && point != last.point
        {
            if tick.wrapping_sub(last.tick) < self.minimum_move_ticks {
                if changed_position {
                    self.stats.coalesced = self.stats.coalesced.saturating_add(1);
                }
            } else {
                let sample = TimedPoint { point, tick };
                match sink.try_send(sample.event(TouchEventKind::Move)) {
                    Ok(()) => self.announced = Some(sample),
                    Err(DeviceError::WouldBlock) => {
                        self.stats.dropped = self.stats.dropped.saturating_add(1);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    /// Retry deferred edges without changing timestamps or physical state.
    pub fn flush(&mut self, sink: &mut impl EventSink) -> Result<()> {
        if let Some(release) = self.pending_up {
            match sink.try_send(release.event(TouchEventKind::Up)) {
                Ok(()) => {
                    self.pending_up = None;
                    self.announced = None;
                }
                Err(DeviceError::WouldBlock) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        if let (None, Some(contact)) = (self.announced, self.physical) {
            match sink.try_send(contact.event(TouchEventKind::Down)) {
                Ok(()) => self.announced = Some(contact),
                Err(DeviceError::WouldBlock) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub fn stats(&self) -> EventStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: TouchPoint = TouchPoint { x: 5, y: 10 };
    const B: TouchPoint = TouchPoint { x: 6, y: 10 };
    const C: TouchPoint = TouchPoint { x: 7, y: 10 };

    #[derive(Default)]
    struct OneCell(Option<TouchEvent>);

    impl EventSink for OneCell {
        fn try_send(&mut self, event: TouchEvent) -> Result<()> {
            if self.0.is_some() {
                return Err(DeviceError::WouldBlock);
            }
            self.0 = Some(event);
            Ok(())
        }
    }

    impl OneCell {
        fn expect(&mut self, kind: TouchEventKind, point: TouchPoint, tick: u32) {
            assert_eq!(self.0.take(), Some(TouchEvent { kind, point, tick }));
        }
    }

    #[test]
    fn orders_edges_and_moves_across_wrapping_ticks() {
        let mut events = TouchEvents::new(4).unwrap();
        let mut queue = OneCell::default();
        events
            .observe(ContactState::Released, u32::MAX - 3, &mut queue)
            .unwrap();
        assert_eq!(queue.0, None);
        events
            .observe(ContactState::Pressed(A), u32::MAX - 2, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Down, A, u32::MAX - 2);
        events
            .observe(ContactState::Pressed(A), u32::MAX - 1, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Pressed(B), u32::MAX, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Invalid, 0, &mut queue)
            .unwrap();
        assert_eq!(queue.0, None);
        events
            .observe(ContactState::Pressed(B), 1, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Move, B, 1);
        events
            .observe(ContactState::Released, 2, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Up, B, 2);
        events
            .observe(ContactState::Released, 3, &mut queue)
            .unwrap();
        assert_eq!(queue.0, None);
        assert_eq!(
            events.stats(),
            EventStats {
                dropped: 0,
                coalesced: 1
            }
        );
    }

    #[test]
    fn full_queue_keeps_up_ahead_of_new_down() {
        let mut events = TouchEvents::new(0).unwrap();
        let mut queue = OneCell::default();
        events
            .observe(ContactState::Pressed(A), 1, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Pressed(B), 2, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Released, 3, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Pressed(C), 4, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Down, A, 1);
        events.flush(&mut queue).unwrap();
        queue.expect(TouchEventKind::Up, B, 3);
        events.flush(&mut queue).unwrap();
        queue.expect(TouchEventKind::Down, C, 4);
        events
            .observe(ContactState::Released, 5, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Up, C, 5);
        assert_eq!(
            events.stats(),
            EventStats {
                dropped: 1,
                coalesced: 0
            }
        );
    }

    #[test]
    fn contact_that_could_not_be_announced_leaves_no_orphan_edge() {
        let mut events = TouchEvents::new(0).unwrap();
        let mut queue = OneCell::default();
        events
            .observe(ContactState::Pressed(A), 1, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Released, 2, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Pressed(B), 3, &mut queue)
            .unwrap();
        events
            .observe(ContactState::Released, 4, &mut queue)
            .unwrap();
        queue.expect(TouchEventKind::Down, A, 1);
        events.flush(&mut queue).unwrap();
        queue.expect(TouchEventKind::Up, A, 2);
        events.flush(&mut queue).unwrap();
        assert_eq!(queue.0, None);
        assert_eq!(events.stats().dropped, 2);
    }

    #[test]
    fn packet_layout_and_invalid_encoding() {
        let event = TouchEvent {
            kind: TouchEventKind::Move,
            point: TouchPoint {
                x: 0x1234,
                y: 0x5678,
            },
            tick: 0xfedc_ba98,
        };
        let mut message = event.to_message();
        assert_eq!(
            &message[..9],
            &[2, 0x34, 0x12, 0x78, 0x56, 0x98, 0xba, 0xdc, 0xfe]
        );
        assert_eq!(TouchEvent::from_message(message), Ok(event));
        message[31] = 1;
        assert_eq!(
            TouchEvent::from_message(message),
            Err(DeviceError::InvalidArgument)
        );
        assert_eq!(
            TouchEvent::from_message([0; 32]),
            Err(DeviceError::InvalidArgument)
        );
    }
}
