//! # st25r3916
//!
//! Platform-agnostic `no_std` driver for the ST25R3916 NFC reader, written for the
//! [M5Stack NFC Universal Unit](https://shop.m5stack.com/products/nfc-universal-unit-st25r3916)
//! (I2C address 0x50, no IRQ line: the driver polls the interrupt registers).
//!
//! - **Reader:** NFC-A (ISO 14443-A) select with 4-, 7- and 10-byte UIDs, [`Card`] info.
//! - **Type 2 tags:** `READ`, `WRITE` (with the 4-bit ACK/NAK reply), the NTAG identification
//!   commands and the NTAG215 memory model ([`type2`]).
//! - **NDEF:** text and URI records, TLV wrapping ([`ndef`]).
//! - **Tag emulation:** the chip acts as an NTAG215 (Type 2) or an NFC Forum Type 4 NDEF tag
//!   (ISO-DEP), or logs the APDUs a reader sends ([`emu`], [`St25r3916::listen_start`]).
//!
//! The driver is blocking and uses `embedded-hal` 1.0 traits for I2C and delays.
//!
//! ```no_run
//! # use embedded_hal::{delay::DelayNs, i2c::I2c};
//! use st25r3916::{DEFAULT_I2C_ADDRESS, I2cInterface, St25r3916};
//!
//! # fn demo<I: I2c, D: DelayNs>(i2c: I, delay: D) {
//! let mut nfc = St25r3916::new(I2cInterface::new(i2c, DEFAULT_I2C_ADDRESS), delay);
//! nfc.init().unwrap();
//! // One session per poll: field on, work, field off
//! let card = nfc.session(|n| n.select_card()).unwrap();
//! let _uid = card.uid();
//! # }
//! ```

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

pub mod driver;
pub mod emu;
mod emulate;
pub mod error;
pub mod interface;
pub mod ndef;
pub mod nfca;
pub mod type2;

pub use driver::{CMD_TX_REQA, CMD_TX_WUPA, Identity, St25r3916, TxRx};
pub use error::Error;
pub use interface::{DEFAULT_I2C_ADDRESS, I2cInterface, Interface};
pub use nfca::{Card, crc_a};
