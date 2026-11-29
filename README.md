# st25r3916

Platform-agnostic `no_std` Rust driver for the ST25R3916 NFC reader, written for the
[M5Stack NFC Universal Unit](https://shop.m5stack.com/products/nfc-universal-unit-st25r3916)
(I2C address 0x50).

[![crates.io](https://img.shields.io/crates/v/st25r3916.svg)](https://crates.io/crates/st25r3916)
[![Docs](https://docs.rs/st25r3916/badge.svg)](https://docs.rs/st25r3916)
[![Verify publish readiness](https://github.com/melastmohican/st25r3916-rs/actions/workflows/verify-publish.yml/badge.svg)](https://github.com/melastmohican/st25r3916-rs/actions/workflows/verify-publish.yml)

## Features

- `no_std`, blocking, `embedded-hal` 1.0 traits for I2C and delays
- **Reader:** NFC-A (ISO 14443-A) select with 4-, 7- and 10-byte UIDs
- **Type 2 tags:** `READ`, `WRITE` (including the 4-bit ACK/NAK reply), the NTAG identification
  commands (`GET_VERSION`, `READ_SIG`, `READ_CNT`) and the NTAG215 memory model with write guards
- **NDEF:** text and URI records, TLV wrapping, no heap
- **Tag emulation:** the chip acts as an NTAG215 (Type 2) or an NFC Forum Type 4 NDEF tag
  (ISO-DEP), or logs every APDU a reader sends
- Works without the IRQ line: the unit has none connected, so the driver polls the interrupt
  registers

There was no usable ST25R3916 crate: the `rnfc-st25r39` name on crates.io is an empty
placeholder, and `st25r3916-rfal` wraps ST's C library over SPI only. This crate talks to the
chip directly.

## Usage

```rust,ignore
use st25r3916::{DEFAULT_I2C_ADDRESS, I2cInterface, St25r3916};

let mut nfc = St25r3916::new(I2cInterface::new(i2c, DEFAULT_I2C_ADDRESS), delay);
nfc.init()?; // identify, reset, oscillator, supply measurement, regulators; field stays off

// One session per poll: field on, work, field off
let card = nfc.session(|n| {
    let card = n.select_card()?;
    // UID [04, 64, 31, 66, d3, 2a, 81], ATQA 0x0044, SAK 0x00
    let _pages = n.t2_read(4)?; // 4 pages (16 bytes) from page 4
    Ok(card)
})?;
```

Each field-on session is the unit of work: select, do the work, and let the session end.
Switching the field off power-cycles the card, which is what makes a card that was removed and
put back (or left selected) answer WUPA again. Writes use `t2_write_checked(page, data, force,
verify)`, which guards the lock and OTP pages.

### Tag emulation

```rust,ignore
use st25r3916::emu::{apps::Type4NdefApp, isodep::IsoDepTarget, listener::Listener};

let mut app = Type4NdefApp::new();
app.set_message(&ndef_message);
let mut target = IsoDepTarget::new(app);
let mut listener = Listener::new();

// SAK 0x20: ISO-DEP, the reader sends RATS
nfc.listen_start(&mut listener, &mut target, &mut clock, &uid, 0x0044, 0x20)?;
loop {
    // a reader gives a tag about 5 ms to answer: poll back to back, do not log or sleep here
    nfc.listen_poll(&mut listener, &mut target, &mut clock);
}
```

`clock` implements `st25r3916::emu::chip::Clock` (a wrapping microsecond counter for the event
log). After a run, `listener.log_line` prints the state changes and every frame with timestamps,
and `nfc.listen_stop` turns the field off, so a phone nearby does not open Wallet.

## Hardware

- M5Stack NFC Universal Unit (ST25R3916) on a Qwiic/Grove cable, I2C address 0x50
- Wiring to a Raspberry Pi Pico 2: GND, 3.3V, SCL to GPIO5, SDA to GPIO4 (I2C0)
- Use 400 kHz or lower

## Status

The driver is ported from implementations that run on real hardware (Arduino, Python and Rust
variants in [m5nfc-st25r3916-experiments](https://github.com/melastmohican/m5nfc-st25r3916-experiments)),
where NTAG215 read/write/NDEF and Type 2 and Type 4 emulation were checked with an iPhone. This
crate's own code has host tests (I2C frame formats, CRC_A, NDEF, tag guards, the emulation
models and the listener on a fake chip). Hardware checks of the crate itself are in progress.

Not covered: the reader side of ISO-DEP (RATS), NFC-B, NFC-F, ISO 15693, Mifare Classic (the chip has no Crypto1 engine), SPI, and
an async API.

## License

Licensed under the MIT license ([LICENSE-MIT](LICENSE-MIT)). The tag-emulation code derives
from MIT-licensed work by M5Stack; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
