// SPDX-License-Identifier: Apache-2.0
//! Read-only identification of a confirmed 16-bit TFT module on the V6 header.

use anova_device::{DeviceError, Request, Resource, Result};
use anova_stm32f1::{
    fsmc,
    gpio::{Pin, Port},
};
pub use anova_stm32f1::{fsmc::RegisterReads, gpio::SavedPin};

const fn pin(port: Port, number: u8) -> Pin {
    Pin::new(port, number).unwrap()
}

const SELECT: Pin = pin(Port::G, 12);
const SIGNALS: [Pin; 19] = [
    pin(Port::G, 0),  // A10 / RS
    pin(Port::D, 5),  // NWE
    pin(Port::D, 4),  // NOE
    pin(Port::D, 14), // D0
    pin(Port::D, 15),
    pin(Port::D, 0),
    pin(Port::D, 1),
    pin(Port::E, 7),
    pin(Port::E, 8),
    pin(Port::E, 9),
    pin(Port::E, 10),
    pin(Port::E, 11),
    pin(Port::E, 12),
    pin(Port::E, 13),
    pin(Port::E, 14),
    pin(Port::E, 15),
    pin(Port::D, 8),
    pin(Port::D, 9),
    pin(Port::D, 10), // D15
];

const fn gpio_request(pin: Pin) -> Request {
    Request::exclusive(Resource::Gpio {
        port: pin.port().index(),
        pin: pin.number(),
    })
}

const fn gpio_gate(port: Port) -> Request {
    Request::shared_gate(port.index() as u16 + 2, 1)
}

const fn requests() -> [Request; 27] {
    let resources = [
        gpio_request(SELECT),
        gpio_gate(Port::D),
        gpio_gate(Port::E),
        gpio_gate(Port::G),
        Request::exclusive(Resource::Peripheral(0xa004)),
        Request::exclusive(Resource::ClockGate(0x208)),
        Request::exclusive(Resource::Mmio {
            start: fsmc::NE4_START,
            length: fsmc::NE4_LENGTH,
        }),
        Request::exclusive(Resource::Mmio {
            start: fsmc::NE4_REGISTERS,
            length: fsmc::NE4_REGISTERS_LENGTH,
        }),
    ];
    let mut requests = [gpio_request(SELECT); 27];
    let mut i = 0;
    while i < SIGNALS.len() {
        requests[i] = gpio_request(SIGNALS[i]);
        i += 1;
    }
    let mut i = 0;
    while i < resources.len() {
        requests[SIGNALS.len() + i] = resources[i];
        i += 1;
    }
    requests
}

pub const REQUESTS: &[Request] = &requests();

const BL: Pin = pin(Port::B, 0);

const fn display_requests() -> [Request; 29] {
    let mut all = [gpio_request(BL); 29];
    let probe = requests();
    let mut i = 0;
    while i < probe.len() {
        all[i] = probe[i];
        i += 1;
    }
    all[28] = gpio_gate(Port::B);
    all
}

pub const DISPLAY_REQUESTS: &[Request] = &display_requests();

/// # Safety
/// Hold DISPLAY_REQUESTS and satisfy the module and clock requirements of
/// read_ids. Verify PB0 active-high backlight and safe module power first.
pub unsafe fn with_display_bus<T>(
    operation: impl FnOnce(&mut fsmc::RegisterReads, &mut anova_stm32f1::gpio::SavedPin) -> Result<T>,
) -> Result<T> {
    use anova_stm32f1::gpio::{Mode, SavedPin, Speed};
    // SAFETY: The caller owns the entire route, including the backlight pin.
    unsafe {
        let mut backlight = SavedPin::capture(BL);
        backlight.configure(Mode::PushPull(Speed::Mhz2, false));
        let result = fsmc::with_ne4(SIGNALS, SELECT, 10, |bus| operation(bus, &mut backlight))
            .map_err(|_| DeviceError::ResourceBusy);
        backlight.set_high(false);
        result?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProbeIds {
    /// Two four-halfword reads of RDDID (0x04), including the dummy word.
    pub display_identification: [[u16; 4]; 2],
    /// Two ILI9341 RDID4 (0xd3) reads after compatible RDDID observations.
    pub read_id4: Option<[[u16; 4]; 2]>,
    pub power_mode: [u16; 2],
}

/// Capture raw identification responses. The 16-bit bus is restored before
/// returning, and the probe leaves backlight, reset and touch GPIOs alone.
///
/// # Safety
/// The caller holds all `REQUESTS` in the board's registry, keeps HCLK at
/// or below 72 MHz, and has confirmed a powered 3.3 V module on the V6
/// connector, in the 16-bit 8080 mode with readback and the documented
/// pinout. Allow initialization of the panel's power and reset circuitry
/// before this call. Do not run concurrently with any other FSMC activity.
pub unsafe fn read_ids() -> Result<ProbeIds> {
    // SAFETY: The caller holds the bus, GPIO ownership and verifies the
    // module. The V6 schematic connects RS to FSMC A10.
    unsafe {
        fsmc::with_ne4(SIGNALS, SELECT, 10, |bus| {
            let display_identification: [[u16; 4]; 2] = [bus.read(0x04), bus.read(0x04)];
            // Ilitek ILI9341 and Sitronix ST7789V use the low byte for
            // these parameters. ST7789V defaults to 85 85 52 and is
            // finished here. Allow the ILI9341 follow-up only for
            // matching all-zero or documented pre-MTP 00 80 00 values.
            let [first, second] =
                display_identification.map(|[_, a, b, c]| [a as u8, b as u8, c as u8]);
            let read_id4 = (first == second && matches!(first, [0, 0, 0] | [0, 0x80, 0]))
                .then(|| [bus.read(0xd3), bus.read(0xd3)]);
            ProbeIds {
                display_identification,
                read_id4,
                power_mode: bus.read(0x0a),
            }
        })
    }
    .map_err(|error| match error {
        fsmc::Error::InvalidAddressLine => DeviceError::InvalidArgument,
        fsmc::Error::Busy => DeviceError::ResourceBusy,
    })
}
