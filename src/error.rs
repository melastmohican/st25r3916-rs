//! Error type of the driver.

/// Everything that can go wrong talking to the chip or a card. `E` is the bus error of the
/// [`Interface`](crate::Interface).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// The bus transfer failed.
    Interface(E),
    /// No ST25R3916 answered (or the identity register is wrong).
    NoChip,
    /// The crystal oscillator did not start.
    Oscillator,
    /// No response from the card.
    Timeout,
    /// More than one card answered.
    Collision,
    /// CRC, parity or framing error on receive.
    Frame,
    /// The card answered, but not with what the protocol allows.
    BadResponse,
    /// A buffer is too small or a parameter is out of range.
    Param,
    /// A Type 2 WRITE got no ACK.
    NoAck,
    /// A Type 2 WRITE was refused with a 4-bit NAK (code in the low nibble).
    Nak(u8),
}

impl<E> From<E> for Error<E> {
    fn from(e: E) -> Self {
        Error::Interface(e)
    }
}

impl<E: core::fmt::Debug> core::fmt::Display for Error<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Interface(e) => write!(f, "bus error: {e:?}"),
            Error::NoChip => f.write_str("no ST25R3916 on the bus"),
            Error::Oscillator => f.write_str("oscillator did not start"),
            Error::Timeout => f.write_str("no response from card"),
            Error::Collision => f.write_str("collision"),
            Error::Frame => f.write_str("receive error (CRC, parity or framing)"),
            Error::BadResponse => f.write_str("bad response"),
            Error::Param => f.write_str("bad parameter"),
            Error::NoAck => f.write_str("no ACK"),
            Error::Nak(code) => write!(f, "{}", nak_text(*code)),
        }
    }
}

/// Meaning of a 4-bit NAK code (NTAG21x datasheet Table 23; other Type 2 chips may add codes).
pub fn nak_text(code: u8) -> &'static str {
    match code {
        0x0 => "tag refused the write: invalid argument (bad page address)",
        0x1 => "tag refused the write: parity or CRC error in the command",
        0x4 => "tag refused the write: authentication counter overflow",
        0x5 => "tag refused the write: EEPROM write error",
        _ => "tag refused the write: unknown NAK code",
    }
}
