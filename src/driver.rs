//! The chip driver: bring-up, field control and framed transfers.
//!
//! Ported from a working Arduino/Python/Rust implementation for the M5Stack NFC Universal Unit
//! (the init sequence follows M5Stack's M5Unit-NFC driver and ST's DS12484).

use embedded_hal::delay::DelayNs;

use crate::error::Error;
use crate::interface::Interface;

// Direct commands
const CMD_SET_DEFAULT: u8 = 0xC1;
const CMD_STOP: u8 = 0xC2;
const CMD_TX_WITH_CRC: u8 = 0xC4;
const CMD_TX_WITHOUT_CRC: u8 = 0xC5;
const CMD_INITIAL_FIELD_ON: u8 = 0xC8;
/// Transmit REQA (ISO 14443-A request).
pub const CMD_TX_REQA: u8 = 0xC6;
/// Transmit WUPA (ISO 14443-A wake-up).
pub const CMD_TX_WUPA: u8 = 0xC7;
const CMD_RESET_RX_GAIN: u8 = 0xD5;
const CMD_ADJUST_REGULATORS: u8 = 0xD6;
const CMD_CLEAR_FIFO: u8 = 0xDB;
const CMD_TEST_ACCESS: u8 = 0xFC;

// Registers (space A unless noted)
const REG_OP_CTRL: u8 = 0x02;
const REG_MODE: u8 = 0x03;
const REG_BIT_RATE: u8 = 0x04;
const REG_ISO14443A: u8 = 0x05;
const REG_AUX: u8 = 0x0A;
const REG_NRT1: u8 = 0x10;
const REG_NRT2: u8 = 0x11;
const REG_TIMER_EMV: u8 = 0x12;
const REG_IRQ_MASK: u8 = 0x16; // 0x16..0x19
const REG_IRQ_MAIN: u8 = 0x1A; // 0x1A..0x1D, read clears
const REG_FIFO_STATUS1: u8 = 0x1E;
const REG_NUM_TX1: u8 = 0x22;
const REG_NUM_TX2: u8 = 0x23;
const REG_AUX_DISPLAY: u8 = 0x31;
const REG_IC_IDENTITY: u8 = 0x3F;
/// Register number of space-B address `a`.
const fn space_b(a: u8) -> u8 {
    0x40 + a
}

const OP_CTRL_EN: u8 = 0x80;
const OP_CTRL_RX_EN: u8 = 0x40;
const OP_CTRL_TX_EN: u8 = 0x08;
const AUX_NO_CRC_RX: u8 = 0x80;
const AUX_DISPLAY_OSC_OK: u8 = 0x10;

// IRQ bits, combined as main | timer << 8 | error << 16 | passive target << 24
const IRQ_OSC: u32 = 1 << 7;
const IRQ_RXE: u32 = 1 << 4;
const IRQ_RXS: u32 = 1 << 5;
const IRQ_COL: u32 = 1 << 2;
const IRQ_NRE: u32 = 1 << (8 + 6);
const IRQ_CRC: u32 = 1 << (16 + 7);
const IRQ_PAR: u32 = 1 << (16 + 6);
const IRQ_ERR2: u32 = 1 << (16 + 5);
const IRQ_ERR1: u32 = 1 << (16 + 4);
const IRQ_ERRORS: u32 = IRQ_CRC | IRQ_PAR | IRQ_ERR2 | IRQ_ERR1;

/// How the chip is asked to send and receive one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxRx {
    /// The chip appends CRC_A to the frame it sends.
    pub tx_crc: bool,
    /// The chip checks CRC_A on the reply (and it is stripped from the returned bytes).
    pub rx_crc: bool,
    /// How long to wait for the reply, in milliseconds.
    pub timeout_ms: u32,
    /// The reply is a 4-bit frame (the Type 2 WRITE ACK). CRC and parity flags are ignored, but
    /// only a one-byte frame ending in an incomplete byte is accepted.
    pub short_rx: bool,
}

impl TxRx {
    /// CRC both ways, 10 ms: ordinary framed commands (READ, SELECT).
    pub const STANDARD: Self = Self {
        tx_crc: true,
        rx_crc: true,
        timeout_ms: 10,
        short_rx: false,
    };
    /// No CRC either way: anticollision.
    pub const RAW: Self = Self {
        tx_crc: false,
        rx_crc: false,
        timeout_ms: 10,
        short_rx: false,
    };
    /// CRC on send, a 4-bit reply: Type 2 WRITE.
    pub const T2_WRITE: Self = Self {
        tx_crc: true,
        rx_crc: false,
        timeout_ms: 10,
        short_rx: true,
    };
}

/// Chip type and revision from the identity register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Chip type, 0x05 for the ST25R3916.
    pub ic_type: u8,
    /// Silicon revision.
    pub revision: u8,
}

/// ST25R3916 driver.
pub struct St25r3916<I, D> {
    iface: I,
    delay: D,
    rx_crc: Option<bool>,
    nrt: Option<u32>,
    fifo_status2: u8,
}

type Res<T, I> = Result<T, Error<<I as Interface>::Error>>;

impl<I: Interface, D: DelayNs> St25r3916<I, D> {
    /// Wraps the bus `iface`; `delay` is used for the short waits the chip needs.
    pub fn new(iface: I, delay: D) -> Self {
        Self {
            iface,
            delay,
            rx_crc: None,
            nrt: None,
            fifo_status2: 0,
        }
    }

    /// Returns the bus and the delay.
    pub fn release(self) -> (I, D) {
        (self.iface, self.delay)
    }

    /// The bus, for code that drives the chip directly (tag emulation).
    pub fn interface(&mut self) -> &mut I {
        &mut self.iface
    }

    /// The delay.
    pub fn delay(&mut self) -> &mut D {
        &mut self.delay
    }

    // ---- raw access ---------------------------------------------------------

    /// Reads one register.
    pub fn read_reg(&mut self, reg: u8) -> Res<u8, I> {
        Ok(self.iface.read_reg(reg)?)
    }

    /// Writes one register.
    pub fn write_reg(&mut self, reg: u8, val: u8) -> Res<(), I> {
        Ok(self.iface.write_reg(reg, val)?)
    }

    /// Sets bits in a register.
    pub fn set_bits(&mut self, reg: u8, mask: u8) -> Res<(), I> {
        let v = self.read_reg(reg)?;
        self.write_reg(reg, v | mask)
    }

    /// Clears bits in a register.
    pub fn clear_bits(&mut self, reg: u8, mask: u8) -> Res<(), I> {
        let v = self.read_reg(reg)?;
        self.write_reg(reg, v & !mask)
    }

    /// Sends a direct command.
    pub fn command(&mut self, cmd: u8) -> Res<(), I> {
        Ok(self.iface.command(cmd, &[])?)
    }

    /// Reads and clears the interrupts: main | timer << 8 | error << 16 | passive target << 24.
    pub fn read_irqs(&mut self) -> Res<u32, I> {
        let mut r = [0u8; 4];
        self.iface.read_regs(REG_IRQ_MAIN, &mut r)?;
        Ok(u32::from_le_bytes(r))
    }

    /// Writes the interrupt mask. The main mask is in the top byte (the reverse of `read_irqs`).
    pub fn write_mask(&mut self, value: u32) -> Res<(), I> {
        for i in 0..4 {
            self.write_reg(REG_IRQ_MASK + i, (value >> (24 - 8 * i)) as u8)?;
        }
        Ok(())
    }

    /// Number of bytes in the FIFO. The partial-byte bits are kept for `short_rx` checks.
    pub fn fifo_count(&mut self) -> Res<usize, I> {
        let mut s = [0u8; 2];
        self.iface.read_regs(REG_FIFO_STATUS1, &mut s)?;
        self.fifo_status2 = s[1];
        Ok(s[0] as usize | ((s[1] as usize & 0xC0) << 2))
    }

    // ---- bring-up -----------------------------------------------------------

    /// Reads the identity register and checks it is an ST25R3916.
    pub fn identify(&mut self) -> Res<Identity, I> {
        let raw = self.read_reg(REG_IC_IDENTITY)?;
        if raw == 0xFF || raw == 0x00 {
            return Err(Error::NoChip);
        }
        let (ic_type, revision) = ((raw >> 3) & 0x1F, raw & 0x07);
        if ic_type != 0x05 || revision == 0 {
            return Err(Error::NoChip);
        }
        Ok(Identity { ic_type, revision })
    }

    /// Resets the chip, starts the oscillator, configures NFC-A reader mode and turns the
    /// field on.
    pub fn init(&mut self) -> Res<Identity, I> {
        let id = self.identify()?;
        self.iface.command(CMD_SET_DEFAULT, &[])?;
        self.delay.delay_ms(10);
        self.iface.command(CMD_TEST_ACCESS, &[0x04, 0x10])?;
        // Init sequence follows the M5Unit-NFC driver and DS12484.
        self.write_reg(0x00, 0x10)?;
        self.write_reg(0x01, 0x84)?;
        self.write_reg(0x28, 0xD0)?;
        let v = self.read_reg(0x00)?;
        self.write_reg(0x00, (v & !0x07) | 0x07)?;
        self.write_reg(space_b(0x2A), 0x80)?;
        self.set_bits(0x01, 0x20)?;
        self.write_reg(space_b(0x2A), 0x00)?;
        self.write_reg(0x2A, 0x13)?;
        self.write_reg(0x2B, 0x02)?;
        let v = self.read_reg(0x08)?;
        self.write_reg(0x08, (v & 0x0F) | 0x50)?;
        self.write_reg(0x29, 0x5F)?;
        self.write_reg(space_b(0x05), 0x40)?;
        self.write_reg(0x26, 0x82)?;
        self.write_reg(0x27, 0x82)?;
        self.set_bits(0x02, 0x03)?;
        self.command(CMD_CLEAR_FIFO)?;
        self.write_mask(0xFFFF_00FF)?;
        self.read_irqs()?;
        self.enable_oscillator()?;
        self.write_mask(0)?;
        self.iface.command(CMD_ADJUST_REGULATORS, &[])?;
        self.delay.delay_ms(5);
        self.configure_nfca()?;
        Ok(id)
    }

    fn enable_oscillator(&mut self) -> Res<(), I> {
        if self.read_reg(REG_OP_CTRL)? & OP_CTRL_EN != 0 {
            return Ok(());
        }
        self.read_irqs()?;
        self.set_bits(REG_OP_CTRL, OP_CTRL_EN)?;
        let mut seen = false;
        for _ in 0..25 {
            if self.read_reg(REG_IRQ_MAIN)? as u32 & IRQ_OSC != 0 {
                seen = true;
                break;
            }
            self.delay.delay_ms(1);
        }
        if !seen || self.read_reg(REG_AUX_DISPLAY)? & AUX_DISPLAY_OSC_OK == 0 {
            return Err(Error::Oscillator);
        }
        Ok(())
    }

    /// Puts the chip back into NFC-A reader mode with the field on. `init` does this; call it
    /// again after tag emulation, which changes the mode registers.
    pub fn configure_nfca(&mut self) -> Res<(), I> {
        self.command(CMD_STOP)?;
        self.clear_bits(REG_OP_CTRL, OP_CTRL_TX_EN | OP_CTRL_RX_EN)?;
        self.write_reg(REG_MODE, 0x09)?;
        self.write_reg(REG_BIT_RATE, 0x00)?;
        self.write_reg(REG_ISO14443A, 0x00)?;
        self.clear_bits(REG_AUX, 0x04)?;
        for (r, v) in [
            (0x30, 0x40),
            (0x31, 0x03),
            (0x32, 0x40),
            (0x33, 0x03),
            (0x0C, 0x47),
            (0x0D, 0x00),
        ] {
            self.write_reg(space_b(r), v)?;
        }
        for (r, v) in [(0x0B, 0x08), (0x0C, 0x2D), (0x0D, 0xD8), (0x0E, 0x22)] {
            self.write_reg(r, v)?;
        }
        self.write_mask(0)?;
        self.command(CMD_RESET_RX_GAIN)?;
        self.rx_crc = None;
        self.nrt = None;
        self.field_on()
    }

    /// Turns the RF field on.
    pub fn field_on(&mut self) -> Res<(), I> {
        self.iface.command(CMD_INITIAL_FIELD_ON, &[])?;
        self.delay.delay_ms(5);
        self.set_bits(REG_OP_CTRL, OP_CTRL_TX_EN | OP_CTRL_RX_EN)
    }

    /// Turns the RF field off.
    pub fn field_off(&mut self) -> Res<(), I> {
        self.iface.command(CMD_STOP, &[])?;
        self.delay.delay_ms(5);
        self.clear_bits(REG_OP_CTRL, OP_CTRL_TX_EN | OP_CTRL_RX_EN)
    }

    /// Power-cycles the field so cards restart. A card left in the ACTIVE state ignores WUPA
    /// until this happens.
    pub fn field_reset(&mut self, off_ms: u32) -> Res<(), I> {
        self.field_off()?;
        self.delay.delay_ms(off_ms);
        self.field_on()?;
        self.delay.delay_ms(10);
        Ok(())
    }

    // ---- transfers ----------------------------------------------------------

    fn set_rx_crc(&mut self, check: bool) -> Res<(), I> {
        if self.rx_crc == Some(check) {
            return Ok(());
        }
        if check {
            self.clear_bits(REG_AUX, AUX_NO_CRC_RX)?;
        } else {
            self.set_bits(REG_AUX, AUX_NO_CRC_RX)?;
        }
        self.rx_crc = Some(check);
        Ok(())
    }

    /// No-response timer: 64/fc steps up to 0xFFFF steps, else 4096/fc steps (fc = 13.56 MHz).
    fn set_nrt(&mut self, ms: u32) -> Res<(), I> {
        let fine = (ms.saturating_mul(13_560) + 32) / 64;
        let (steps, coarse) = if fine <= 0xFFFF {
            (fine.max(1), false)
        } else {
            (
                ((ms.saturating_mul(13_560) + 2048) / 4096).min(0xFFFF),
                true,
            )
        };
        let key = (steps << 1) | coarse as u32;
        if self.nrt == Some(key) {
            return Ok(());
        }
        let timer = self.read_reg(REG_TIMER_EMV)?;
        self.write_reg(
            REG_TIMER_EMV,
            if coarse { timer | 0x01 } else { timer & !0x01 },
        )?;
        self.write_reg(REG_NRT1, (steps >> 8) as u8)?;
        self.write_reg(REG_NRT2, steps as u8)?;
        self.nrt = Some(key);
        Ok(())
    }

    fn prepare(&mut self, rx_crc: bool, timeout_ms: u32) -> Res<(), I> {
        self.command(CMD_CLEAR_FIFO)?;
        self.read_irqs()?; // clear stale flags
        self.set_rx_crc(rx_crc)?;
        self.set_nrt(timeout_ms)
    }

    fn collect(
        &mut self,
        timeout_ms: u32,
        ignore: u32,
        rx: &mut [u8],
        short_rx: bool,
    ) -> Res<usize, I> {
        // Host-side limit in case the chip's own no-response timer never fires: each pass
        // costs at least 250 us.
        let mut passes = (timeout_ms + 50) * 4;
        let mut irq = 0u32;
        loop {
            irq |= self.read_irqs()?;
            if irq & IRQ_RXE != 0 {
                break;
            }
            if irq & IRQ_NRE != 0 && irq & IRQ_RXS == 0 {
                return Err(Error::Timeout);
            }
            if passes == 0 {
                return Err(Error::Timeout);
            }
            passes -= 1;
            self.delay.delay_us(250);
        }
        irq |= self.read_irqs()?; // late error flags
        if irq & IRQ_COL != 0 {
            return Err(Error::Collision);
        }
        if irq & IRQ_ERRORS & !ignore != 0 {
            return Err(Error::Frame);
        }
        let n = self.fifo_count()?;
        if short_rx && (n != 1 || (self.fifo_status2 >> 1) & 0x07 == 0) {
            return Err(Error::Frame); // not a 4-bit frame
        }
        if n > rx.len() {
            return Err(Error::Param);
        }
        self.iface.read_fifo(&mut rx[..n])?;
        Ok(n)
    }

    /// Sends REQA or WUPA (`cmd` is [`CMD_TX_REQA`] or [`CMD_TX_WUPA`]) and returns the length
    /// of the answer (the 2-byte ATQA) in `rx`.
    pub fn send_short(&mut self, cmd: u8, rx: &mut [u8], timeout_ms: u32) -> Res<usize, I> {
        self.prepare(false, timeout_ms)?;
        self.command(cmd)?;
        self.collect(timeout_ms, 0, rx, false)
    }

    /// Sends whole bytes and returns the card's reply in `rx` and its length.
    ///
    /// With `opts.rx_crc` the chip checks CRC_A and it is stripped here. `rx` then needs two
    /// spare bytes: the chip leaves the CRC in the FIFO and it is only removed after the whole
    /// frame has been read.
    pub fn transceive(&mut self, tx: &[u8], rx: &mut [u8], opts: TxRx) -> Res<usize, I> {
        if tx.is_empty() || tx.len() > 64 {
            return Err(Error::Param);
        }
        self.prepare(opts.rx_crc, opts.timeout_ms)?;
        let bits = (tx.len() as u32) << 3;
        self.write_reg(REG_NUM_TX1, (bits >> 8) as u8)?;
        self.write_reg(REG_NUM_TX2, bits as u8)?;
        self.iface.write_fifo(tx)?;
        self.command(if opts.tx_crc {
            CMD_TX_WITH_CRC
        } else {
            CMD_TX_WITHOUT_CRC
        })?;
        // 4-bit ACK frames trip the CRC and parity flags; ignore them for short_rx.
        let ignore = if opts.short_rx { IRQ_CRC | IRQ_PAR } else { 0 };
        let mut n = self.collect(opts.timeout_ms, ignore, rx, opts.short_rx)?;
        if opts.rx_crc && n >= 3 {
            // Real silicon leaves the (already checked) CRC_A in the FIFO.
            let crc = crate::nfca::crc_a(&rx[..n - 2]);
            if rx[n - 2] == (crc & 0xFF) as u8 && rx[n - 1] == (crc >> 8) as u8 {
                n -= 2;
            }
        }
        Ok(n)
    }
}
