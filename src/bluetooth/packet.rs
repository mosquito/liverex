//! MIDI messages in Bluetooth packets, and the time at which they were played.

/// A message is sent in a later packet when it does not fit. Nothing real is longer.
const LONGEST: usize = 1 << 16;
/// The clock of a device counts milliseconds in 13 bits.
const TURN: i64 = 1 << 13;
const MS: i64 = 1_000_000;

#[derive(Default)]
pub struct Parser {
    exclusive: Option<Vec<u8>>,
}

fn data_bytes(status: u8) -> usize {
    match status {
        0xc0..=0xdf | 0xf1 | 0xf3 => 1,
        0x80..=0xef | 0xf2 => 2,
        _ => 0,
    }
}

impl Parser {
    /// Calls `found` with the clock of the device, if the packet has it, and the message.
    pub fn read(&mut self, packet: &[u8], mut found: impl FnMut(Option<i64>, &[u8])) {
        let Some((&head, mut rest)) = packet.split_first() else {
            return;
        };
        if head < 0x80 {
            return;
        }
        let mut high = i64::from(head & 0x3f);
        let mut low = None;
        let mut running = None;
        while let Some(&byte) = rest.first() {
            if byte < 0x80 {
                if let Some(message) = &mut self.exclusive {
                    let n = rest.iter().take_while(|b| **b < 0x80).count();
                    message.extend(&rest[..n]);
                    rest = &rest[n..];
                    if message.len() > LONGEST {
                        self.exclusive = None;
                    }
                } else {
                    // Data that belongs to nothing.
                    rest = &rest[1..];
                }
                continue;
            }
            // Every message starts with the low bits of its time. The high bits stand
            // only once, so a step back means that they went up by one.
            let now = i64::from(byte & 0x7f);
            if low.is_some_and(|before| now < before) {
                high += 1;
            }
            low = Some(now);
            let time = Some((high << 7 | now) % TURN);
            rest = &rest[1..];
            let mut status = match rest.first() {
                Some(&status) if status >= 0x80 => {
                    rest = &rest[1..];
                    status
                }
                Some(_) => match running {
                    Some(status) => status,
                    None => continue,
                },
                None => return,
            };
            match status {
                0xf0 => {
                    self.exclusive = Some(vec![status]);
                    continue;
                }
                0xf7 => {
                    if let Some(mut message) = self.exclusive.take() {
                        message.push(status);
                        found(time, &message);
                    }
                    continue;
                }
                // These may stand in the middle of another message.
                0xf8.. => {
                    found(time, &[status]);
                    continue;
                }
                0xf1..=0xf6 => self.exclusive = None,
                _ => {
                    self.exclusive = None;
                    running = Some(status);
                }
            }
            // Without a new time the same status may repeat.
            loop {
                let n = data_bytes(status);
                if rest.len() < n || rest[..n].iter().any(|b| *b >= 0x80) {
                    break;
                }
                let mut message = [status, 0, 0];
                message[1..=n].copy_from_slice(&rest[..n]);
                rest = &rest[n..];
                if !matches!(status, 0xf4 | 0xf5) {
                    found(time, &message[..=n]);
                }
                match running {
                    Some(again) if rest.first().is_some_and(|b| *b < 0x80) => status = again,
                    _ => break,
                }
            }
        }
    }
}

/// Splits a message into packets of at most `size` bytes. `time` is in milliseconds.
pub fn write(message: &[u8], time: i64, size: usize) -> Vec<Vec<u8>> {
    let head = 0x80 | (time >> 7 & 0x3f) as u8;
    let stamp = 0x80 | (time & 0x7f) as u8;
    let mut rest = vec![stamp];
    match message {
        // The end of a long message has a time of its own.
        [start @ .., 0xf7] => rest.extend([start, &[stamp, 0xf7]].concat()),
        _ => rest.extend(message),
    }
    let mut packets = vec![];
    while !rest.is_empty() {
        let mut n = rest.len().min(size - 1);
        // That time and the end belong together.
        if rest.len() == n + 1 {
            n -= 1;
        }
        let next = rest.split_off(n);
        packets.push([vec![head], rest].concat());
        rest = next;
    }
    packets
}

/// Finds out when a message was played.
///
/// The radio sends only every few milliseconds, and later if a packet was lost. The
/// device notes the time of each message, but by its own clock. The packets that
/// travelled the fastest show how that clock compares to ours.
#[derive(Default)]
pub struct Clock {
    /// Last time of the device in milliseconds, with the turns, and its arrival.
    last: Option<(i64, i64)>,
    offset: i64,
}

impl Clock {
    /// Takes and returns nanoseconds. The result is never later than the arrival.
    pub fn played(&mut self, arrival: i64, stamp: i64) -> i64 {
        let Some((last, before)) = self.last else {
            self.last = Some((stamp, arrival));
            self.offset = arrival - stamp * MS;
            return arrival;
        };
        // The number of turns that agrees best with the time that has passed.
        let expected = last + (arrival - before) / MS;
        let time = expected + (stamp - expected + TURN / 2).rem_euclid(TURN) - TURN / 2;
        self.last = Some((time, arrival));
        let offset = arrival - time * MS;
        // A quartz is off by less than one part in a thousand.
        self.offset = offset.min(self.offset + (arrival - before) / 1000);
        if offset - self.offset > 100 * MS {
            // Some devices send any number as the time.
            self.offset = offset;
        }
        time * MS + self.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(parser: &mut Parser, packet: &[u8]) -> Vec<(i64, Vec<u8>)> {
        let mut found = vec![];
        parser.read(packet, |time, data| {
            found.push((time.unwrap(), data.to_vec()))
        });
        found
    }

    #[test]
    fn one_packet_has_several_messages() {
        let mut p = Parser::default();
        // Full messages, a running status with and without a time, a clock between.
        let packet = [
            0x81, 0xfe, 0x90, 60, 100, 0xff, 62, 101, 64, 102, 0xff, 0xf8, 0x81, 0xc1, 5,
        ];
        assert_eq!(
            read(&mut p, &packet),
            [
                (254, vec![0x90, 60, 100]),
                (255, vec![0x90, 62, 101]),
                (255, vec![0x90, 64, 102]),
                (255, vec![0xf8]),
                (257, vec![0xc1, 5]),
            ]
        );
        // The high bits turn as well.
        assert_eq!(
            read(&mut p, &[0xbf, 0xff, 0x80, 1, 2, 0x80, 0x80, 3, 4]),
            [(8191, vec![0x80, 1, 2]), (0, vec![0x80, 3, 4])]
        );
    }

    #[test]
    fn a_long_message_spans_packets() {
        let mut p = Parser::default();
        assert!(read(&mut p, &[0x80, 0x81, 0xf0, 1, 2]).is_empty());
        assert_eq!(read(&mut p, &[0x80, 3, 0x82, 0xfe, 4]), [(2, vec![0xfe])]);
        assert_eq!(
            read(&mut p, &[0x80, 5, 0x83, 0xf7, 0x84, 0x90, 1, 2]),
            [(3, vec![0xf0, 1, 2, 3, 4, 5, 0xf7]), (4, vec![0x90, 1, 2])]
        );
    }

    #[test]
    fn written_packets_read_the_same() {
        for size in [20, 21, 64] {
            for n in 0..100u8 {
                let long = [vec![0xf0], (0..n).collect(), vec![0xf7]].concat();
                for message in [&[0x93, 60, 100][..], &[0xc3, 5], &[0xf8], &long] {
                    let mut p = Parser::default();
                    let mut found = vec![];
                    for packet in write(message, 8191 + 300, size) {
                        assert!(packet.len() <= size);
                        found.extend(read(&mut p, &packet));
                    }
                    assert_eq!(found, [(299, message.to_vec())]);
                }
            }
        }
    }

    #[test]
    fn broken_packets_give_nothing_wrong() {
        let mut p = Parser::default();
        for packet in [
            &[][..],
            &[0x80],
            &[0x80, 0x80],
            &[0x10, 0x80, 0x90, 1, 2],
            &[0x80, 0x80, 0x90, 1],
            &[0x80, 0x80, 0x90],
            &[0x80, 0x80, 1, 2],
            &[0x80, 1, 2, 3],
            &[0x80, 0x80, 0xf7],
        ] {
            assert!(read(&mut p, packet).is_empty(), "{packet:?}");
        }
        // Whatever arrives, it ends and the status comes first.
        let mut n = 1u32;
        for len in 0..5000usize {
            let packet: Vec<u8> = (0..len % 40)
                .map(|_| {
                    n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (n >> 24) as u8
                })
                .collect();
            p.read(&packet, |time, data| {
                assert!(data[0] >= 0x80 && time.is_none_or(|t| (0..TURN).contains(&t)))
            });
        }
    }

    #[test]
    fn the_clock_removes_the_delay_of_the_radio() {
        let mut clock = Clock::default();
        let mut worst = 0;
        // A note every 50 ms for ten minutes, by a clock that is 0.02% fast.
        for i in 0..12_000i64 {
            let played = i * 50 * MS + 3 * MS;
            let delay = [2, 13, 7, 40, 5, 9, 11][i as usize % 7] * MS;
            let stamp = ((played + played / 5000) / MS + 5000) % TURN;
            let time = clock.played(played + delay, stamp);
            assert!(time <= played + delay);
            if i > 100 {
                worst = worst.max((time - played - 2 * MS).abs());
            }
        }
        assert!(worst <= 2 * MS, "{worst}");
    }

    #[test]
    fn a_pause_or_a_useless_clock_does_not_move_a_note_far() {
        let mut clock = Clock::default();
        clock.played(0, 100);
        // An hour later the turns are unknown.
        let hour = 3_600_000 * MS;
        for stamp in [100, 5000, 8191] {
            let mut clock = Clock::default();
            clock.played(0, 100);
            let time = clock.played(hour, stamp);
            assert!((0..=100 * MS).contains(&(hour - time)), "{stamp} {time}");
        }
        // A device that always sends the same time.
        for i in 1..500 {
            let arrival = i * 300 * MS;
            let time = clock.played(hour + arrival, 7);
            assert!((0..=100 * MS).contains(&(hour + arrival - time)));
        }
    }
}
