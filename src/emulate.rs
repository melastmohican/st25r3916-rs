//! Tag emulation through the driver: start the listener, poll it, stop it.

use embedded_hal::delay::DelayNs;

use crate::driver::St25r3916;
use crate::emu::Target;
use crate::emu::chip::{Clock, EmuChip};
use crate::emu::listener::{Chip, Listener};
use crate::error::Error;
use crate::interface::Interface;

const CMD_STOP: u8 = 0xC2;

impl<I: Interface, D: DelayNs> St25r3916<I, D> {
    /// Switches the chip to NFC-A passive target mode and loads the UID, ATQA and SAK. The chip
    /// then answers REQA and the whole anticollision by itself; call [`listen_poll`] back to
    /// back to serve the frames that follow.
    ///
    /// SAK `0x00` is a Type 2 tag, `0x20` an ISO-DEP (Type 4) tag. Returns `false` if the
    /// chip refused the set-up.
    ///
    /// [`listen_poll`]: St25r3916::listen_poll
    pub fn listen_start<T: Target, C: Clock>(
        &mut self,
        listener: &mut Listener,
        target: &mut T,
        clock: &mut C,
        uid: &[u8; 7],
        atqa: u16,
        sak: u8,
    ) -> Result<bool, Error<I::Error>> {
        // The chip must be in reader mode with its oscillator on; the listener takes over.
        self.configure_nfca()?;
        let mut chip = EmuChip::new(self.interface(), clock);
        Ok(listener.start(&mut chip, target, uid, atqa, sak))
    }

    /// One step of the listener. A reader gives a tag about 5 ms to answer, so call this in a
    /// tight loop and do not log or sleep between calls.
    pub fn listen_poll<T: Target, C: Clock>(
        &mut self,
        listener: &mut Listener,
        target: &mut T,
        clock: &mut C,
    ) {
        let mut chip = EmuChip::new(self.interface(), clock);
        listener.poll(&mut chip, target);
    }

    /// Leaves target mode and turns the field off, so a phone nearby does not open Wallet.
    pub fn listen_stop<C: Clock>(&mut self, clock: &mut C) -> Result<(), Error<I::Error>> {
        {
            let mut chip = EmuChip::new(self.interface(), clock);
            chip.command(CMD_STOP);
        }
        self.configure_nfca()?;
        self.field_off()
    }
}
