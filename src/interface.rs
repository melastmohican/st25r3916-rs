//! Bus access to the chip. [`I2cInterface`] covers the M5Stack NFC unit (I2C address 0x50).
//!
//! I2C frame formats:
//!
//! | Operation | Frame |
//! |---|---|
//! | register read | write `[reg \| 0x40]`, then read N bytes (auto-increment) |
//! | register write | write `[reg, val]` |
//! | space-B read | write `[0xFB, (reg & 0x3F) \| 0x40]`, then read 1 |
//! | space-B write | write `[0xFB, reg & 0x3F, val]` |
//! | direct command | write `[cmd]` (optionally followed by a payload) |
//! | FIFO load | write `[0x80, data...]` |
//! | FIFO read | write `[0x9F]`, then read N bytes |
//! | passive target memory A | write `[0xA0, data...]` |
//!
//! Register numbers are unified: space A is `0x00..=0x3F`, space B is `0x40 + its own address`.

use embedded_hal::i2c::I2c;

/// Default 7-bit I2C address of the M5Stack NFC Universal Unit.
pub const DEFAULT_I2C_ADDRESS: u8 = 0x50;

const OP_READ: u8 = 0x40;
const CMD_SPACE_B: u8 = 0xFB;
const OP_FIFO_LOAD: u8 = 0x80;
const OP_FIFO_READ: u8 = 0x9F;
const OP_LOAD_PT_A: u8 = 0xA0;

/// Largest FIFO load: a 256-byte ISO-DEP frame.
const FIFO_LOAD_MAX: usize = 256;

/// The operations the driver needs from the bus.
pub trait Interface {
    /// Bus error type.
    type Error: core::fmt::Debug;

    /// Sends a direct command, optionally with a payload.
    fn command(&mut self, cmd: u8, payload: &[u8]) -> Result<(), Self::Error>;
    /// Reads consecutive registers starting at `reg`.
    fn read_regs(&mut self, reg: u8, out: &mut [u8]) -> Result<(), Self::Error>;
    /// Writes one register.
    fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), Self::Error>;
    /// Loads bytes into the FIFO.
    fn write_fifo(&mut self, data: &[u8]) -> Result<(), Self::Error>;
    /// Reads bytes out of the FIFO.
    fn read_fifo(&mut self, out: &mut [u8]) -> Result<(), Self::Error>;
    /// Loads the passive target memory A: UID (10), ATQA (2), SAK (3).
    fn write_pt_memory_a(&mut self, data: &[u8]) -> Result<(), Self::Error>;

    /// Reads one register.
    fn read_reg(&mut self, reg: u8) -> Result<u8, Self::Error> {
        let mut v = [0u8];
        self.read_regs(reg, &mut v)?;
        Ok(v[0])
    }
}

/// [`Interface`] over an `embedded-hal` I2C bus.
pub struct I2cInterface<I2C> {
    i2c: I2C,
    address: u8,
}

impl<I2C: I2c> I2cInterface<I2C> {
    /// Uses the bus `i2c` to talk to the chip at 7-bit address `address`.
    pub fn new(i2c: I2C, address: u8) -> Self {
        Self { i2c, address }
    }

    /// Returns the bus.
    pub fn release(self) -> I2C {
        self.i2c
    }
}

impl<I2C: I2c> Interface for I2cInterface<I2C> {
    type Error = I2C::Error;

    fn command(&mut self, cmd: u8, payload: &[u8]) -> Result<(), Self::Error> {
        let mut b = [0u8; 8];
        let n = payload.len().min(b.len() - 1);
        b[0] = cmd;
        b[1..1 + n].copy_from_slice(&payload[..n]);
        self.i2c.write(self.address, &b[..1 + n])
    }

    fn read_regs(&mut self, reg: u8, out: &mut [u8]) -> Result<(), Self::Error> {
        if let Some(b) = reg.checked_sub(0x40) {
            // space B: only single-register reads exist
            for (i, o) in out.iter_mut().enumerate() {
                let r = [CMD_SPACE_B, ((b + i as u8) & 0x3F) | OP_READ];
                let mut v = [0u8];
                self.i2c.write_read(self.address, &r, &mut v)?;
                *o = v[0];
            }
            Ok(())
        } else {
            self.i2c.write_read(self.address, &[reg | OP_READ], out)
        }
    }

    fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), Self::Error> {
        if let Some(b) = reg.checked_sub(0x40) {
            self.i2c.write(self.address, &[CMD_SPACE_B, b & 0x3F, val])
        } else {
            self.i2c.write(self.address, &[reg, val])
        }
    }

    fn write_fifo(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let mut b = [0u8; FIFO_LOAD_MAX + 1];
        let n = data.len().min(FIFO_LOAD_MAX);
        b[0] = OP_FIFO_LOAD;
        b[1..1 + n].copy_from_slice(&data[..n]);
        self.i2c.write(self.address, &b[..1 + n])
    }

    fn read_fifo(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        for chunk in out.chunks_mut(64) {
            self.i2c.write_read(self.address, &[OP_FIFO_READ], chunk)?;
        }
        Ok(())
    }

    fn write_pt_memory_a(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let mut b = [0u8; 17];
        let n = data.len().min(16);
        b[0] = OP_LOAD_PT_A;
        b[1..1 + n].copy_from_slice(&data[..n]);
        self.i2c.write(self.address, &b[..1 + n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_mock::eh1::i2c::{Mock, Transaction};

    #[test]
    fn register_frames() {
        let expectations = [
            Transaction::write_read(0x50, vec![0x3F | 0x40], vec![0x2A]),
            Transaction::write(0x50, vec![0x02, 0x83]),
            Transaction::write_read(0x50, vec![0xFB, 0x05 | 0x40], vec![0x40]),
            Transaction::write(0x50, vec![0xFB, 0x05, 0x40]),
            Transaction::write(0x50, vec![0xC2]),
            Transaction::write(0x50, vec![0xFC, 0x04, 0x10]),
            Transaction::write(0x50, vec![0x80, 1, 2, 3]),
            Transaction::write_read(0x50, vec![0x9F], vec![9, 8]),
            Transaction::write(0x50, vec![0xA0, 4, 0x11]),
        ];
        let mut i = I2cInterface::new(Mock::new(&expectations), DEFAULT_I2C_ADDRESS);
        assert_eq!(i.read_reg(0x3F).unwrap(), 0x2A);
        i.write_reg(0x02, 0x83).unwrap();
        // space B registers are 0x40 + address
        assert_eq!(i.read_reg(0x40 + 0x05).unwrap(), 0x40);
        i.write_reg(0x40 + 0x05, 0x40).unwrap();
        i.command(0xC2, &[]).unwrap();
        i.command(0xFC, &[0x04, 0x10]).unwrap();
        i.write_fifo(&[1, 2, 3]).unwrap();
        let mut out = [0u8; 2];
        i.read_fifo(&mut out).unwrap();
        assert_eq!(out, [9, 8]);
        i.write_pt_memory_a(&[4, 0x11]).unwrap();
        i.release().done();
    }
}
