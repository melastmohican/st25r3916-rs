//! ISO 14443-A activation: WUPA, cascade-level anticollision and select (4-, 7- and 10-byte UIDs).

use embedded_hal::delay::DelayNs;

use crate::driver::{CMD_TX_WUPA, St25r3916, TxRx};
use crate::error::Error;
use crate::interface::Interface;

const CT: u8 = 0x88; // cascade tag

/// A selected ISO 14443-A card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Card {
    uid: [u8; 10],
    uid_len: u8,
    /// ATQA as received: first byte is the low byte (0x44 0x00 for a 7-byte-UID NTAG).
    pub atqa: [u8; 2],
    /// SAK of the last cascade level. Bit 0x20 set: the card speaks ISO 14443-4.
    pub sak: u8,
}

impl Card {
    /// The UID (4, 7 or 10 bytes).
    pub fn uid(&self) -> &[u8] {
        &self.uid[..self.uid_len as usize]
    }

    /// ATQA as the usual 16-bit number (0x0044 for the bytes `44 00`).
    pub fn atqa_u16(&self) -> u16 {
        u16::from_le_bytes(self.atqa)
    }

    /// True if the card speaks ISO 14443-4 (ISO-DEP): SAK bit 0x20.
    pub fn is_iso_dep(&self) -> bool {
        self.sak & 0x20 != 0
    }
}

/// ISO 14443-A CRC (CRC_A), low byte first as a number: `crc & 0xFF` is sent first.
pub fn crc_a(data: &[u8]) -> u16 {
    let mut crc: u16 = 0x6363;
    for &b in data {
        let mut ch = b ^ (crc & 0xFF) as u8;
        ch ^= ch << 4;
        crc = (crc >> 8) ^ ((ch as u16) << 8) ^ ((ch as u16) << 3) ^ ((ch >> 4) as u16);
    }
    crc
}

fn bcc(d: &[u8]) -> u8 {
    d.iter().fold(0, |a, b| a ^ b)
}

impl<I: Interface, D: DelayNs> St25r3916<I, D> {
    fn anticollision(&mut self, sel: u8) -> Result<[u8; 5], Error<I::Error>> {
        let mut resp = [0u8; 8];
        let n = self.transceive(&[sel, 0x20], &mut resp, TxRx::ANTICOLL)?;
        if n != 5 || bcc(&resp[..4]) != resp[4] {
            return Err(Error::BadResponse);
        }
        let mut cl = [0u8; 5];
        cl.copy_from_slice(&resp[..5]);
        Ok(cl)
    }

    fn select_level(&mut self, sel: u8, cl: &[u8; 5]) -> Result<u8, Error<I::Error>> {
        let cmd = [sel, 0x70, cl[0], cl[1], cl[2], cl[3], cl[4]];
        let mut resp = [0u8; 8];
        let n = self.transceive(&cmd, &mut resp, TxRx::STANDARD)?;
        if n != 1 {
            return Err(Error::BadResponse);
        }
        Ok(resp[0])
    }

    /// WUPA, then anticollision and select for each cascade level. The field has to be on (see
    /// [`session`](Self::session)).
    ///
    /// WUPA wakes cards in the IDLE and HALT states. Polling with no card present returns
    /// [`Error::Timeout`]. Run each poll in its own session: switching the field off afterwards
    /// power-cycles the card, so one that was left selected (ACTIVE) answers the next poll.
    pub fn select_card(&mut self) -> Result<Card, Error<I::Error>> {
        let mut atqa = [0u8; 4];
        // The first frame after the field comes on is often missed: try WUPA up to 4 times, as
        // the embassy `rnfc` poller does
        let mut res = Err(Error::Timeout);
        for _ in 0..4 {
            res = self.send_short(CMD_TX_WUPA, &mut atqa, 5);
            if res.is_ok() {
                break;
            }
        }
        let n = res?;
        if n != 2 {
            return Err(Error::BadResponse);
        }
        let mut card = Card {
            uid: [0; 10],
            uid_len: 0,
            atqa: [atqa[0], atqa[1]],
            sak: 0,
        };
        for sel in [0x93, 0x95, 0x97] {
            let cl = self.anticollision(sel)?;
            let sak = self.select_level(sel, &cl)?;
            let start = card.uid_len as usize;
            if cl[0] == CT && sak & 0x04 != 0 {
                // the UID continues at the next cascade level
                card.uid[start..start + 3].copy_from_slice(&cl[1..4]);
                card.uid_len += 3;
                continue;
            }
            card.uid[start..start + 4].copy_from_slice(&cl[..4]);
            card.uid_len += 4;
            card.sak = sak;
            return Ok(card);
        }
        Err(Error::BadResponse) // UID longer than 10 bytes
    }

    /// Sends HLTA, putting the selected card into the HALT state. The card does not answer, so
    /// a timeout is the normal outcome. A later [`select_card`](Self::select_card) wakes it again.
    pub fn halt_card(&mut self) -> Result<(), Error<I::Error>> {
        let mut rx = [0u8; 4];
        match self.transceive(&[0x50, 0x00], &mut rx, TxRx::STANDARD) {
            Ok(_) | Err(Error::Timeout) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_a_known_values() {
        // ISO/IEC 14443-3 annex B: CRC_A of 00 00 is A0 1E, of 12 34 is 26 CF (first byte sent first)
        assert_eq!(crc_a(&[0x00, 0x00]), 0x1EA0);
        assert_eq!(crc_a(&[0x12, 0x34]), 0xCF26);
        // HALT command 50 00 -> 57 CD
        assert_eq!(crc_a(&[0x50, 0x00]), 0xCD57);
    }

    #[test]
    fn bcc_xor() {
        assert_eq!(bcc(&[0x04, 0x64, 0x31, 0x66]), 0x04 ^ 0x64 ^ 0x31 ^ 0x66);
    }

    #[test]
    fn card_helpers() {
        let c = Card {
            uid: [4, 0x64, 0x31, 0x66, 0xD3, 0x2A, 0x81, 0, 0, 0],
            uid_len: 7,
            atqa: [0x44, 0x00],
            sak: 0x00,
        };
        assert_eq!(c.uid(), &[4, 0x64, 0x31, 0x66, 0xD3, 0x2A, 0x81]);
        assert_eq!(c.atqa_u16(), 0x0044);
        assert!(!c.is_iso_dep());
    }
}
