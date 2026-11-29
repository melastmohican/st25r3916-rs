//! Connects the listener to the driver: [`EmuChip`] implements the listener's `Chip` trait over
//! an [`Interface`], and [`Clock`] supplies the timestamps for its event log.

use super::listener::Chip;
use crate::interface::Interface;

/// A free-running microsecond counter (wrapping) for the listener's event log.
pub trait Clock {
    /// Microseconds, wrapping.
    fn now_us(&mut self) -> u32;
}

/// The listener's view of the chip: an [`Interface`] with errors turned into a flag (the
/// listener cannot stop to handle errors: a reader gives a tag about 5 ms to answer).
pub struct EmuChip<'a, I: Interface, C: Clock> {
    pub(crate) iface: &'a mut I,
    pub(crate) clock: &'a mut C,
    pub(crate) error: bool,
}

impl<'a, I: Interface, C: Clock> EmuChip<'a, I, C> {
    /// Wraps `iface` and `clock`.
    pub fn new(iface: &'a mut I, clock: &'a mut C) -> Self {
        Self {
            iface,
            clock,
            error: false,
        }
    }

    fn note<T>(&mut self, r: Result<T, I::Error>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(_) => {
                self.error = true;
                None
            }
        }
    }
}

impl<I: Interface, C: Clock> Chip for EmuChip<'_, I, C> {
    fn command(&mut self, cmd: u8) {
        let r = self.iface.command(cmd, &[]);
        self.note(r);
        // The chip needs a moment to take a command in: a register access right after it can
        // read back garbage or be lost (the reader core waits the same 300 us)
        let t0 = self.clock.now_us();
        while self.clock.now_us().wrapping_sub(t0) < 300 {}
    }
    fn read_reg(&mut self, reg: u8) -> u8 {
        let r = self.iface.read_reg(reg);
        self.note(r).unwrap_or(0)
    }
    fn read_regs(&mut self, reg: u8, out: &mut [u8]) {
        let r = self.iface.read_regs(reg, out);
        if self.note(r).is_none() {
            out.fill(0);
        }
    }
    fn write_reg(&mut self, reg: u8, val: u8) {
        let r = self.iface.write_reg(reg, val);
        self.note(r);
    }
    fn read_fifo(&mut self, out: &mut [u8]) {
        let r = self.iface.read_fifo(out);
        if self.note(r).is_none() {
            out.fill(0);
        }
    }
    fn write_fifo(&mut self, data: &[u8]) {
        let r = self.iface.write_fifo(data);
        self.note(r);
    }
    fn write_pt_memory_a(&mut self, data: &[u8]) {
        let r = self.iface.write_pt_memory_a(data);
        self.note(r);
    }
    fn now_us(&mut self) -> u32 {
        self.clock.now_us()
    }
    fn take_io_error(&mut self) -> bool {
        core::mem::take(&mut self.error)
    }
}
