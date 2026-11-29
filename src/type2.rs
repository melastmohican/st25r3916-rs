//! NFC Forum Type 2 tags (NTAG21x, Ultralight): READ, WRITE and the NTAG identification
//! commands, plus the NTAG215 memory model.

use embedded_hal::delay::DelayNs;

use crate::driver::{St25r3916, TxRx};
use crate::error::Error;
use crate::interface::Interface;

const T2_READ: u8 = 0x30;
const T2_WRITE: u8 = 0xA2;
const NTAG_GET_VERSION: u8 = 0x60;
const NTAG_READ_SIG: u8 = 0x3C;
const NTAG_READ_CNT: u8 = 0x39;
/// The 4-bit ACK a Type 2 tag sends after a WRITE (NTAG21x datasheet, section 9.3).
const T2_ACK: u8 = 0x0A;

/// NTAG215 memory model: 135 pages of 4 bytes, user memory = pages 4-129 (504 bytes).
pub mod ntag215 {
    /// Bytes per page.
    pub const PAGE_SIZE: usize = 4;
    /// Pages in the tag.
    pub const TOTAL_PAGES: usize = 135;
    /// Whole memory in bytes.
    pub const DUMP_BYTES: usize = TOTAL_PAGES * PAGE_SIZE;
    /// First user page.
    pub const USER_FIRST: u8 = 4;
    /// Last user page.
    pub const USER_LAST: u8 = 129;
    /// User memory in bytes (504).
    pub const USER_BYTES: usize = (USER_LAST as usize - USER_FIRST as usize + 1) * PAGE_SIZE;
    /// 32 READs of 16 bytes cover pages 4..131.
    pub const USER_READ_BYTES: usize = 512;
    /// Capability container page.
    pub const PAGE_CC: u8 = 3;
    /// Password page.
    pub const PAGE_PWD: u8 = 133;
    /// Password acknowledge page.
    pub const PAGE_PACK: u8 = 134;
    /// Capability container of a blank NDEF-formatted NTAG215.
    pub const CC: [u8; 4] = [0xE1, 0x10, 0x3E, 0x00];

    /// Lock/config/CC pages (outside 4..=129) need `force`, and their bits are one-way. UID
    /// pages 0-1 and out-of-range pages are never writable.
    pub fn may_write(page: u8, force: bool) -> bool {
        if page < 2 || page as usize >= TOTAL_PAGES {
            return false;
        }
        (USER_FIRST..=USER_LAST).contains(&page) || force
    }

    /// Pages that cannot be read back to verify a write: PWD/PACK read as zeros, and pages 2
    /// and 130 hold lock bits that may not match what was written.
    pub fn verifiable(page: u8) -> bool {
        !matches!(page, PAGE_PWD | PAGE_PACK | 2 | 130)
    }
}

/// NTAG family name from a `GET_VERSION` reply (NTAG21x datasheet, Table 28).
pub fn ntag_type(version: &[u8]) -> &'static str {
    match version {
        [_, 0x04, 0x04, _, _, _, 0x0F, _] => "NTAG213 (NXP)",
        [_, 0x04, 0x04, _, _, _, 0x11, _] => "NTAG215 (NXP)",
        [_, 0x04, 0x04, _, _, _, 0x13, _] => "NTAG216 (NXP)",
        [_, 0x04, 0x04, ..] => "NTAG, unknown size (NXP)",
        [_, 0x04, ..] => "NXP, not an NTAG",
        _ => "unknown",
    }
}

/// `READ_CNT` returns the 24-bit counter low byte first.
pub fn counter_value(b: &[u8]) -> Option<u32> {
    match b {
        [a, b, c] => Some(*a as u32 | (*b as u32) << 8 | (*c as u32) << 16),
        _ => None,
    }
}

impl<I: Interface, D: DelayNs> St25r3916<I, D> {
    /// READ: 4 pages (16 bytes) starting at `page`.
    pub fn t2_read(&mut self, page: u8) -> Result<[u8; 16], Error<I::Error>> {
        // the chip leaves the CRC_A in the FIFO: room for it before it is stripped
        let mut buf = [0u8; 18];
        // READ changes nothing on the tag, so a missed or garbled reply is simply asked again
        let mut res = Err(Error::Timeout);
        for _ in 0..3 {
            res = self.transceive(&[T2_READ, page], &mut buf, TxRx::STANDARD);
            if !matches!(res, Err(Error::Timeout | Error::Frame)) {
                break;
            }
        }
        let n = res?;
        if n != 16 {
            return Err(Error::BadResponse);
        }
        let mut out = [0u8; 16];
        out.copy_from_slice(&buf[..16]);
        Ok(out)
    }

    /// WRITE one 4-byte page. The tag answers with a 4-bit ACK; a NAK is returned as
    /// [`Error::Nak`].
    pub fn t2_write(&mut self, page: u8, data: [u8; 4]) -> Result<(), Error<I::Error>> {
        let cmd = [T2_WRITE, page, data[0], data[1], data[2], data[3]];
        let mut resp = [0u8; 4];
        let n = self.transceive(&cmd, &mut resp, TxRx::T2_WRITE)?;
        if n == 0 {
            return Err(Error::NoAck);
        }
        match resp[0] & 0x0F {
            T2_ACK => Ok(()),
            code => Err(Error::Nak(code)),
        }
    }

    /// WRITE one page, guarded by the NTAG215 memory rules, with a read-back where the page
    /// can be read back. Returns `Error::Param` for a protected page.
    pub fn t2_write_checked(
        &mut self,
        page: u8,
        data: [u8; 4],
        force: bool,
        verify: bool,
    ) -> Result<(), Error<I::Error>> {
        if !ntag215::may_write(page, force) {
            return Err(Error::Param);
        }
        self.t2_write(page, data)?;
        if verify && ntag215::verifiable(page) {
            let got = self.t2_read(page)?;
            if got[..4] != data {
                return Err(Error::BadResponse);
            }
        }
        Ok(())
    }

    /// NTAG `GET_VERSION` (8 bytes).
    pub fn ntag_version(&mut self) -> Result<[u8; 8], Error<I::Error>> {
        let mut buf = [0u8; 16];
        let n = self.transceive(&[NTAG_GET_VERSION], &mut buf, TxRx::STANDARD)?;
        if n != 8 {
            return Err(Error::BadResponse);
        }
        let mut out = [0u8; 8];
        out.copy_from_slice(&buf[..8]);
        Ok(out)
    }

    /// NTAG `READ_SIG` (32-byte ECC signature, not verified here).
    pub fn ntag_signature(&mut self) -> Result<[u8; 32], Error<I::Error>> {
        let mut buf = [0u8; 40];
        let n = self.transceive(&[NTAG_READ_SIG, 0x00], &mut buf, TxRx::STANDARD)?;
        if n != 32 {
            return Err(Error::BadResponse);
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&buf[..32]);
        Ok(out)
    }

    /// NTAG `READ_CNT` (the NFC counter). A tag with the counter disabled answers with a NAK,
    /// which shows up as a receive error ([`Error::Frame`]) or [`Error::Timeout`]. Run each
    /// identification command in its own field-on session: a tag that refused one command stays
    /// unresponsive until the field is cycled.
    pub fn ntag_counter(&mut self) -> Result<u32, Error<I::Error>> {
        let mut buf = [0u8; 8];
        let n = self.transceive(&[NTAG_READ_CNT, 0x02], &mut buf, TxRx::STANDARD)?;
        counter_value(&buf[..n]).ok_or(Error::BadResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::ntag215::*;
    use super::*;

    #[test]
    fn ntag_names_and_counter() {
        assert_eq!(ntag_type(&[0, 4, 4, 2, 1, 0, 0x11, 3]), "NTAG215 (NXP)");
        assert_eq!(ntag_type(&[0, 4, 4, 2, 1, 0, 0x0F, 3]), "NTAG213 (NXP)");
        assert_eq!(ntag_type(&[0, 4, 4, 2, 1, 0, 0x13, 3]), "NTAG216 (NXP)");
        assert_eq!(
            ntag_type(&[0, 4, 4, 2, 1, 0, 0x55, 3]),
            "NTAG, unknown size (NXP)"
        );
        assert_eq!(ntag_type(&[0, 4, 1, 1, 1, 0, 0x18, 5]), "NXP, not an NTAG");
        assert_eq!(ntag_type(&[1, 2]), "unknown");
        assert_eq!(counter_value(&[0x01, 0x02, 0x03]), Some(0x030201));
        assert_eq!(counter_value(&[1, 2]), None);
    }

    #[test]
    fn write_guards() {
        assert!(!may_write(0, true));
        assert!(!may_write(1, true));
        assert!(!may_write(3, false));
        assert!(may_write(3, true));
        assert!(may_write(4, false));
        assert!(may_write(129, false));
        assert!(!may_write(130, false));
        assert!(!may_write(135, true));
        assert!(!verifiable(133));
        assert!(verifiable(20));
    }
}
