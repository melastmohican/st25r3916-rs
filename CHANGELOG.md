# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-11-29

### Added

- Driver for the ST25R3916 over I2C (M5Stack NFC Universal Unit, address 0x50) that works without the IRQ line.
- NFC-A reader following the session model of the Embassy `rnfc` driver: `init` leaves the field off and each poll runs in `session`, which switches the field on, runs the work and switches the field off again.
- ISO 14443-A select with 4-, 7- and 10-byte UIDs, and HLTA.
- Type 2 `READ` and `WRITE` with the 4-bit ACK/NAK reply, a guarded and verified `t2_write_checked`, the NTAG identification commands (`GET_VERSION`, `READ_SIG`, `READ_CNT`) and the NTAG215 memory model.
- NDEF text and URI records, TLV wrapping and message decoding.
- Tag emulation: Type 2 (NTAG215), Type 4 NDEF over ISO-DEP (`Type4NdefApp`, with `set_message`), and an APDU logger.

### Fixed

- Commands the chip loses when sent back to back are paced (300 us) and resent, `t2_read` retries, and the field stays off for 100 ms between sessions so a card that was selected falls back to IDLE and is seen again.

[Unreleased]: https://github.com/melastmohican/st25r3916-rs/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/melastmohican/st25r3916-rs/releases/tag/v0.1.0
