# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial driver for the ST25R3916 over I2C (M5Stack NFC Universal Unit, address 0x50): chip bring-up, NFC-A select with 4-, 7- and 10-byte UIDs, Type 2 `READ`/`WRITE` with the 4-bit ACK/NAK reply, the NTAG identification commands and the NTAG215 memory model, NDEF text and URI records, and tag emulation (Type 2 NTAG215, Type 4 NDEF over ISO-DEP, and an APDU logger). The reader follows the session model of the Embassy `rnfc` driver: `init` leaves the field off and each poll runs in `session`, which switches the field on and off again. Commands the chip loses when sent back to back are paced and resent, `t2_read` retries, and the field stays off for 100 ms between sessions so the card falls back to IDLE. `Type4NdefApp::set_message`, and the emulation chip paces commands like the reader core.
