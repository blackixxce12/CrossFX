//! The time the microphone is paced by, and the frame number its answers carry.
//!
//! There is no bus: the moment an answer leaves the server is the moment the samples "arrive", so
//! the server's clock is the microphone's clock. It is the performance counter, the one WASAPI
//! stamps packets with.

use std::str::FromStr;

/// A time or a duration in units of 100 nanoseconds: WASAPI's, and the interrupt time's.
pub type Hns = i64;
/// One millisecond: one frame of the bus, one isochronous packet.
pub const MILLISECOND: Hns = 10_000;
/// One second.
pub const SECOND: Hns = 1000 * MILLISECOND;

/// The clocks of the machine; a fake in the tests.
pub trait Clock: Send + Sync {
    /// The performance counter.
    fn now(&self) -> Hns;
    /// The time since the start of Windows, exact.
    fn interrupt_time(&self) -> Hns;
    /// The same time as the last timer interrupt left it: up to a tick behind (15.6 ms, or 1 ms
    /// while a program asks for a fine timer), and what the driver's `QueryBusTime` answers with.
    fn coarse_interrupt_time(&self) -> Hns;
}

/// The machine's own clocks.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

#[cfg(windows)]
impl Clock for SystemClock {
    fn now(&self) -> Hns {
        crate::os::performance_counter()
    }

    fn interrupt_time(&self) -> Hns {
        crate::os::interrupt_time()
    }

    fn coarse_interrupt_time(&self) -> Hns {
        crate::os::coarse_interrupt_time()
    }
}

/// Elsewhere the server only runs in the tests: one clock for all three.
#[cfg(not(windows))]
impl Clock for SystemClock {
    fn now(&self) -> Hns {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        let elapsed = START.get_or_init(Instant::now).elapsed().as_nanos() / 100;
        // From a second on, so that nothing is ever stamped before zero.
        SECOND + Hns::try_from(elapsed).unwrap_or(Hns::MAX - SECOND)
    }

    fn interrupt_time(&self) -> Hns {
        self.now()
    }

    fn coarse_interrupt_time(&self) -> Hns {
        self.now()
    }
}

/// What the `start_frame` of an isochronous answer says.
///
/// `usbaudio.sys` takes it for the bus frame the transfer began in and sets it against the bus
/// time the driver reports, to work out when the samples were recorded. usbip-win2 0.9.8.1 reports
/// the interrupt time in milliseconds, and answers with zeros gave recordings of no length
/// (its issue 200); the next release is to count from zero instead. Which value is right for which
/// driver is settled by measurement, so all the candidates are here, and the probe takes one by
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartFrame {
    /// The interrupt time in milliseconds at the transfer's first packet. The answers' numbers
    /// follow on from each other exactly: the clocks are compared once, where a stream begins.
    #[default]
    Bus,
    /// The same at the transfer's end, the moment of the answer.
    BusEnd,
    /// The driver's own arithmetic at the moment of the answer, the timer tick's coarseness
    /// included, less the transfer's packets.
    BusLive,
    /// Milliseconds since the stream began.
    Stream,
    /// What the request said.
    Echo,
    /// Always zero.
    Zero,
}

impl StartFrame {
    /// Every variant, the default first.
    pub const ALL: [Self; 6] = [
        Self::Bus,
        Self::BusEnd,
        Self::BusLive,
        Self::Stream,
        Self::Echo,
        Self::Zero,
    ];

    /// The name the probe takes and prints.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bus => "bus",
            Self::BusEnd => "bus-end",
            Self::BusLive => "bus-live",
            Self::Stream => "stream",
            Self::Echo => "echo",
            Self::Zero => "zero",
        }
    }

    /// The number for a transfer.
    #[must_use]
    pub fn of(self, transfer: &Timing, clock: &dyn Clock) -> i32 {
        let frame = |time: Hns| {
            // The bus's frame counter is 32 bits wide and wraps, after 49 days.
            #[allow(clippy::cast_possible_truncation)]
            let wrapped = time.div_euclid(MILLISECOND) as i32;
            wrapped
        };
        match self {
            Self::Bus => frame(transfer.start + transfer.bus_offset),
            Self::BusEnd => frame(transfer.due + transfer.bus_offset),
            Self::BusLive => frame(clock.coarse_interrupt_time() - (transfer.due - transfer.start)),
            Self::Stream => frame(transfer.start - transfer.stream_start),
            Self::Echo => transfer.requested,
            Self::Zero => 0,
        }
    }
}

impl FromStr for StartFrame {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|variant| variant.name() == name)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::name).join(", ");
                format!("no start-frame variant \"{name}\"; there are: {names}")
            })
    }
}

/// When a transfer takes place, on the performance counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Its first packet's beginning.
    pub start: Hns,
    /// Its last packet's end: when it is answered.
    pub due: Hns,
    /// The beginning of the stream it belongs to.
    pub stream_start: Hns,
    /// What to add to the performance counter for the interrupt time.
    pub bus_offset: Hns,
    /// The start frame the request named.
    pub requested: i32,
}

/// What to add to the performance counter for the interrupt time, now.
#[must_use]
pub fn bus_offset(clock: &dyn Clock) -> Hns {
    // The counter on both sides of the reading: a thread switched out in between is off by half
    // of the time it lost, not by all of it.
    let before = clock.now();
    let bus = clock.interrupt_time();
    let after = clock.now();
    bus - (before + (after - before) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl Clock for Fixed {
        fn now(&self) -> Hns {
            1_000 * MILLISECOND
        }
        fn interrupt_time(&self) -> Hns {
            5_000 * MILLISECOND + 7
        }
        fn coarse_interrupt_time(&self) -> Hns {
            4_990 * MILLISECOND
        }
    }

    #[test]
    fn every_variant_has_its_number() {
        let timing = Timing {
            start: 1_020 * MILLISECOND,
            due: 1_030 * MILLISECOND,
            stream_start: 1_000 * MILLISECOND,
            bus_offset: bus_offset(&Fixed),
            requested: 42,
        };
        let of = |variant: StartFrame| variant.of(&timing, &Fixed);
        assert_eq!(of(StartFrame::Bus), 5_020);
        assert_eq!(of(StartFrame::BusEnd), 5_030);
        assert_eq!(of(StartFrame::BusLive), 4_980);
        assert_eq!(of(StartFrame::Stream), 20);
        assert_eq!(of(StartFrame::Echo), 42);
        assert_eq!(of(StartFrame::Zero), 0);
    }

    /// The driver casts the interrupt time to 32 bits, so the number wraps where the driver's
    /// does.
    #[test]
    fn the_frame_number_wraps_as_the_drivers_does() {
        let at = |milliseconds: Hns| {
            let timing = Timing {
                start: milliseconds * MILLISECOND,
                due: 0,
                stream_start: 0,
                bus_offset: 0,
                requested: 0,
            };
            StartFrame::Bus.of(&timing, &Fixed).cast_unsigned()
        };
        assert_eq!(at(Hns::from(u32::MAX)), u32::MAX);
        assert_eq!(at(Hns::from(u32::MAX) + 1), 0);
        assert_eq!(at(3_000_000_000), 3_000_000_000);
    }

    #[test]
    fn the_names_lead_back_to_the_variants() {
        for variant in StartFrame::ALL {
            assert_eq!(variant.name().parse(), Ok(variant));
        }
        assert!("frame".parse::<StartFrame>().is_err());
        assert_eq!(StartFrame::ALL[0], StartFrame::default());
    }

    #[test]
    fn the_system_clocks_run() {
        let clock = SystemClock;
        let (now, bus) = (clock.now(), clock.interrupt_time());
        std::thread::sleep(std::time::Duration::from_millis(20));
        let (now, bus) = (clock.now() - now, clock.interrupt_time() - bus);
        assert!(now >= 15 * MILLISECOND, "{now}");
        assert!((now - bus).abs() < 20 * MILLISECOND, "{now} {bus}");
    }
}
