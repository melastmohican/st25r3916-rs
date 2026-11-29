//! The chip driver: bring-up, field sessions and framed transfers.
//!
//! The register setup and the flow follow the `rnfc-st25r39` driver of the embassy project
//! (<https://github.com/embassy-rs/rnfc>), which is known to work with the M5Stack NFC Universal
//! Unit. The important points are that the field is only on during a *session* (the oscillator,
//! transmitter and receiver are switched off again afterwards, so every card is power-cycled between
//! polls) and that the radio settings are written again for every frame.

use embedded_hal::delay::DelayNs;

use crate::error::Error;
use crate::interface::Interface;

// Direct commands
const CMD_SET_DEFAULT: u8 = 0xC1;
const CMD_STOP: u8 = 0xC2;
const CMD_TX_WITH_CRC: u8 = 0xC4;
const CMD_TX_WITHOUT_CRC: u8 = 0xC5;
const CMD_INITIAL_RF_COLLISION: u8 = 0xC8;
/// Transmit REQA (ISO 14443-A request).
pub const CMD_TX_REQA: u8 = 0xC6;
/// Transmit WUPA (ISO 14443-A wake-up).
pub const CMD_TX_WUPA: u8 = 0xC7;
const CMD_RESET_RX_GAIN: u8 = 0xD5;
const CMD_ADJUST_REGULATORS: u8 = 0xD6;
const CMD_CLEAR_FIFO: u8 = 0xDB;
const CMD_MEASURE_VDD: u8 = 0xDF;
const CMD_STOP_NRT: u8 = 0xE8;
const CMD_TEST_ACCESS: u8 = 0xFC;

// Registers. Space A is 0x00..=0x3F, space B is 0x40 + its own address.
const REG_IO_CONF1: u8 = 0x00;
const REG_IO_CONF2: u8 = 0x01;
const REG_OP_CTRL: u8 = 0x02;
const REG_MODE: u8 = 0x03;
const REG_BIT_RATE: u8 = 0x04;
const REG_ISO14443A: u8 = 0x05;
const REG_AUX: u8 = 0x0A;
const REG_RX_CONF2: u8 = 0x0C;
const REG_NRT1: u8 = 0x10;
const REG_NRT2: u8 = 0x11;
const REG_TIMER_EMV: u8 = 0x12;
const REG_IRQ_MASK: u8 = 0x16; // 0x16..0x19
const REG_IRQ_MAIN: u8 = 0x1A; // 0x1A..0x1D, read clears
const REG_FIFO_STATUS1: u8 = 0x1E;
const REG_NUM_TX1: u8 = 0x22;
const REG_NUM_TX2: u8 = 0x23;
const REG_AD_RESULT: u8 = 0x25;
const REG_TX_DRIVER: u8 = 0x28;
const REG_REGULATOR_CTRL: u8 = 0x2C;
const REG_AUX_DISPLAY: u8 = 0x31;
const REG_IC_IDENTITY: u8 = 0x3F;
const REG_CORR_CONF1: u8 = 0x40 + 0x0C;
const REG_FIELD_ON_GT: u8 = 0x40 + 0x15;
const REG_AUX_MOD: u8 = 0x40 + 0x28;
const REG_OVERSHOOT: u8 = 0x40 + 0x30; // four registers: over 1, over 2, under 1, under 2

/// Oscillator running, field detector in automatic mode.
const OP_CTRL_OSC: u8 = 0x83;
/// Plus receiver (0x40) and transmitter (0x08): the field is on.
const OP_CTRL_FIELD: u8 = OP_CTRL_OSC | 0x40 | 0x08;
const AUX_NO_CRC_RX: u8 = 0x80;
const AUX_DISPLAY_OSC_OK: u8 = 0x10;

// IRQ bits, combined as main | timer << 8 | error << 16 | passive target << 24
const IRQ_COL: u32 = 1 << 2;
const IRQ_RXE: u32 = 1 << 4;
const IRQ_NRE: u32 = 1 << (8 + 6);
const IRQ_CAC: u32 = 1 << (8 + 2);
const IRQ_DCT: u32 = 1 << (8 + 7);
const IRQ_ERR1: u32 = 1 << (16 + 4);
const IRQ_PAR: u32 = 1 << (16 + 6);
const IRQ_CRC: u32 = 1 << (16 + 7);
const IRQ_APON: u32 = 1 << (24 + 5);

/// Frame timing margins in carrier clocks (13.56 MHz): NRT jitter after the end of transmission,
/// plus half a bit and the 4-bit length of an ISO 14443-A frame.
const FWT_ADJUSTMENT: u32 = 64 + 512 + 64;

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
    /// An anticollision frame: automatic gain control is switched off (it hides collisions).
    pub anticoll: bool,
}

impl TxRx {
    /// CRC both ways, 10 ms: ordinary framed commands (READ, SELECT).
    pub const STANDARD: Self = Self {
        tx_crc: true,
        rx_crc: true,
        timeout_ms: 10,
        short_rx: false,
        anticoll: false,
    };
    /// No CRC either way, anticollision settings: the anticollision frames.
    pub const ANTICOLL: Self = Self {
        tx_crc: false,
        rx_crc: false,
        timeout_ms: 10,
        short_rx: false,
        anticoll: true,
    };
    /// CRC on send, a 4-bit reply: Type 2 WRITE.
    pub const T2_WRITE: Self = Self {
        tx_crc: true,
        rx_crc: false,
        timeout_ms: 10,
        short_rx: true,
        anticoll: false,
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
    nrt: Option<(bool, u32)>,
    fifo_status2: u8,
    /// The last `collect` ended without the chip ever starting the frame.
    stalled: bool,
}

type Res<T, I> = Result<T, Error<<I as Interface>::Error>>;

impl<I: Interface, D: DelayNs> St25r3916<I, D> {
    /// Wraps the bus `iface`; `delay` is used for the short waits the chip needs.
    pub fn new(iface: I, delay: D) -> Self {
        Self {
            iface,
            delay,
            nrt: None,
            fifo_status2: 0,
            stalled: false,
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

    /// Sends a direct command.
    pub fn command(&mut self, cmd: u8) -> Res<(), I> {
        self.iface.command(cmd, &[])?;
        // The chip needs a moment to take a command in: sent back to back, the next command or
        // register write can be lost
        self.delay.delay_us(300);
        Ok(())
    }

    /// Reads and clears the interrupts: main | timer << 8 | error << 16 | passive target << 24.
    pub fn read_irqs(&mut self) -> Res<u32, I> {
        let mut r = [0u8; 4];
        // all ones is not a real interrupt state: the chip answers like that while it is busy
        for _ in 0..3 {
            self.iface.read_regs(REG_IRQ_MAIN, &mut r)?;
            if r != [0xFF; 4] {
                break;
            }
        }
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

    /// Sends `cmd` and waits until the chip reports it done (the DCT interrupt). A command sent
    /// right after another one is sometimes ignored, so it is sent again if nothing happens.
    fn command_wait(&mut self, cmd: u8) -> Res<(), I> {
        for _ in 0..3 {
            self.read_irqs()?; // clear stale flags
            self.iface.command(cmd, &[])?;
            let mut irq = 0u32;
            for _ in 0..10 {
                irq |= self.read_irqs()?;
                if irq & IRQ_DCT != 0 {
                    return Ok(());
                }
                self.delay.delay_ms(1);
            }
        }
        Err(Error::Timeout)
    }

    fn start_oscillator(&mut self) -> Res<(), I> {
        // After the control register was cleared the chip can drop the first write (it
        // acknowledges it, but the register keeps reading back 0), so write until it sticks.
        for _ in 0..3 {
            self.write_reg(REG_OP_CTRL, 0x80)?;
            if self.read_reg(REG_OP_CTRL)? & 0x80 != 0 {
                break;
            }
            self.delay.delay_ms(1);
        }
        for _ in 0..50 {
            if self.read_reg(REG_AUX_DISPLAY)? & AUX_DISPLAY_OSC_OK != 0 {
                return Ok(());
            }
            self.delay.delay_ms(1);
        }
        Err(Error::Oscillator)
    }

    /// Resets the chip, starts the oscillator, measures the supply voltage and adjusts the
    /// regulators. The field is left off: use [`field_on`](Self::field_on) and
    /// [`field_off`](Self::field_off) around card access, or [`session`](Self::session).
    pub fn init(&mut self) -> Res<Identity, I> {
        let id = self.identify()?;
        self.command(CMD_SET_DEFAULT)?;
        self.delay.delay_ms(10);
        // unmask every interrupt: masked ones are not latched in the status registers either
        self.write_mask(0)?;
        // disable the overheat protection (test register 0x04, bit 4), as the embassy driver does
        self.iface.command(CMD_TEST_ACCESS, &[0x04, 0x10])?;
        self.start_oscillator()?;

        // Supply: 3.3 V or 5 V mode from a measurement of VDD (result is in units of 23.4 mV)
        self.write_reg(REG_REGULATOR_CTRL, 0x00)?;
        self.command_wait(CMD_MEASURE_VDD)?;
        let vdd_mv = (self.read_reg(REG_AD_RESULT)? as u32 * 234 + 5) / 10;
        self.write_reg(REG_IO_CONF2, if vdd_mv < 3600 { 0x80 } else { 0x00 })?;
        // MCU clock output off, low-frequency clock off
        self.write_reg(REG_IO_CONF1, 0x07)?;
        self.write_reg(REG_OP_CTRL, OP_CTRL_OSC)?;

        // Adjust the regulators: the bit reg_s has to be toggled 1 then 0 first
        self.write_reg(REG_REGULATOR_CTRL, 0x80)?;
        self.write_reg(REG_REGULATOR_CTRL, 0x00)?;
        self.command_wait(CMD_ADJUST_REGULATORS)?;
        self.nrt = None;
        Ok(id)
    }

    /// Starts a session: oscillator on, NFC-A reader mode set up, field on (after the initial RF
    /// collision avoidance), then a 5 ms guard time. [`field_off`](Self::field_off) ends it.
    pub fn field_on(&mut self) -> Res<(), I> {
        self.start_oscillator()?;
        self.delay.delay_ms(5);
        self.write_reg(REG_OP_CTRL, OP_CTRL_OSC)?;
        self.delay.delay_ms(2);

        self.write_reg(REG_MODE, 0x08)?; // initiator, ISO 14443-A, OOK
        self.write_reg(REG_TX_DRIVER, 0x70)?; // 12 % modulation, 1 ohm driver
        self.write_reg(REG_AUX_MOD, 0x10)?; // internal load modulation, regulator-based AM
        for (i, v) in [0x40, 0x03, 0x40, 0x03].into_iter().enumerate() {
            self.write_reg(REG_OVERSHOOT + i as u8, v)?; // default over/undershoot protection
        }
        self.write_reg(REG_AUX, 0x00)?; // correlator reception on
        self.write_reg(REG_BIT_RATE, 0x00)?; // 106 kbit/s both ways
        self.write_reg(REG_ISO14443A, 0x00)?;
        self.write_reg(REG_FIELD_ON_GT, 0x00)?; // the guard time is done in software

        // The chip can ignore a command that follows the oscillator start too closely, so the
        // command is sent again when it has not completed after 12 ms.
        let mut done = false;
        'tries: for _ in 0..3 {
            self.read_irqs()?; // clear
            self.command(CMD_INITIAL_RF_COLLISION)?;
            let mut irq = 0u32;
            for _ in 0..12 {
                irq |= self.read_irqs()?;
                if irq & IRQ_CAC != 0 {
                    let _ = self.field_off();
                    return Err(Error::Collision);
                }
                if irq & IRQ_APON != 0 {
                    done = true;
                    break 'tries;
                }
                self.delay.delay_ms(1);
            }
        }
        let _ = done; // when the chip never finishes, the field is switched on without it
        self.write_reg(REG_OP_CTRL, OP_CTRL_FIELD)?;
        self.delay.delay_ms(5); // field-on guard time

        Ok(())
    }

    /// Ends a session: stops everything and switches the oscillator, transmitter and receiver
    /// off, so a card in the field is power-cycled.
    pub fn field_off(&mut self) -> Res<(), I> {
        self.nrt = None;
        self.command(CMD_STOP)?;
        self.write_reg(REG_OP_CTRL, OP_CTRL_OSC)?; // oscillator stays on, transmitter off
        // long enough for the card to lose power and fall back to IDLE before the next session
        self.delay.delay_ms(100);
        Ok(())
    }

    /// Power-cycles the field: ends the session, waits `off_ms`, starts a new one.
    pub fn field_reset(&mut self, off_ms: u32) -> Res<(), I> {
        self.field_off()?;
        self.delay.delay_ms(off_ms);
        self.field_on()
    }

    /// Runs `f` with the field on and switches it off again afterwards, also when `f` fails.
    /// Dropping the session power-cycles a card that an earlier select left in the ACTIVE
    /// state, which is why one session per poll is how a reader should run.
    pub fn session<R>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<R, Error<I::Error>>,
    ) -> Result<R, Error<I::Error>> {
        self.field_on()?;
        let r = f(self);
        let off = self.field_off();
        let v = r?;
        off?;
        Ok(v)
    }

    // ---- transfers ----------------------------------------------------------

    /// No-response timer in carrier clocks: 64/fc steps up to 0xFFFF steps, else 4096/fc steps.
    fn set_nrt(&mut self, nrt_1fc: u32) -> Res<(), I> {
        let fine = nrt_1fc.div_ceil(64);
        let (steps, coarse) = if fine <= 0xFFFF {
            (fine, false)
        } else {
            (nrt_1fc.div_ceil(4096).min(0xFFFF), true)
        };
        if self.nrt == Some((coarse, steps)) {
            return Ok(());
        }
        self.write_reg(REG_TIMER_EMV, coarse as u8)?;
        self.write_reg(REG_NRT1, (steps >> 8) as u8)?;
        self.write_reg(REG_NRT2, steps as u8)?;
        self.nrt = Some((coarse, steps));
        Ok(())
    }

    /// The per-frame radio settings the embassy driver writes before every transfer.
    fn prepare(&mut self, opts: TxRx, raw_rx: bool) -> Res<(), I> {
        self.command(CMD_STOP)?;
        self.command(CMD_RESET_RX_GAIN)?;
        // correlator: 0x11, plus 0x40 except for anticollision
        let corr = if opts.anticoll { 0x11 } else { 0x51 };
        self.write_reg(REG_CORR_CONF1, corr)?;
        self.write_reg(REG_ISO14443A, opts.anticoll as u8)?; // bit 0: antcl
        self.write_reg(REG_AUX, if raw_rx { AUX_NO_CRC_RX } else { 0 })?;
        // AGC on (off for anticollision), AGC over the whole frame, ratio 3, dynamic squelch
        self.write_reg(REG_RX_CONF2, if opts.anticoll { 0x25 } else { 0x2D })?;
        self.set_nrt(opts.timeout_ms.saturating_mul(13_560) + FWT_ADJUSTMENT)?;
        self.read_irqs()?; // clear stale flags
        Ok(())
    }

    fn collect(&mut self, opts: TxRx, rx: &mut [u8]) -> Res<usize, I> {
        let ignore_parity_crc = opts.short_rx;
        // Host-side limit in case the chip's own no-response timer never fires: each pass
        // costs at least 250 us.
        let mut passes = (opts.timeout_ms + 50) * 4;
        let mut irq = 0u32;
        loop {
            irq |= self.read_irqs()?;
            if irq & IRQ_NRE != 0 {
                let _ = self.command(CMD_STOP_NRT);
                return Err(Error::Timeout);
            }
            if irq & IRQ_ERR1 != 0 {
                let _ = self.command(CMD_STOP_NRT);
                return Err(Error::Frame);
            }
            if !ignore_parity_crc && irq & (IRQ_PAR | IRQ_CRC) != 0 {
                let _ = self.command(CMD_STOP_NRT);
                return Err(Error::Frame);
            }
            if irq & IRQ_COL != 0 {
                let _ = self.command(CMD_STOP_NRT);
                return Err(Error::Collision);
            }
            if irq & IRQ_RXE != 0 {
                break;
            }
            if passes == 0 {
                self.stalled = true;
                return Err(Error::Timeout);
            }
            passes -= 1;
            self.delay.delay_us(250);
        }
        self.command(CMD_STOP_NRT)?;
        let n = self.fifo_count()?;
        if opts.short_rx && (n != 1 || (self.fifo_status2 >> 1) & 0x07 == 0) {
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
        let opts = TxRx {
            tx_crc: false,
            rx_crc: false,
            timeout_ms,
            short_rx: false,
            anticoll: false,
        };
        // The chip sometimes ignores a command that follows the setup writes too closely, which
        // shows as a frame that never started, so it is sent again.
        let mut r = Err(Error::Timeout);
        for _ in 0..3 {
            self.stalled = false;
            self.prepare(opts, true)?;
            self.command(cmd)?;
            r = self.collect(opts, rx);
            if !self.stalled {
                break;
            }
        }
        r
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
        let bits = (tx.len() as u32) << 3;
        // A frame the chip never started (command lost) is sent again; nothing went on the air
        let mut res = Err(Error::Timeout);
        for _ in 0..3 {
            self.stalled = false;
            self.prepare(opts, !opts.rx_crc)?;
            self.write_reg(REG_NUM_TX1, (bits >> 8) as u8)?;
            self.write_reg(REG_NUM_TX2, bits as u8)?;
            self.iface.write_fifo(tx)?;
            self.command(if opts.tx_crc {
                CMD_TX_WITH_CRC
            } else {
                CMD_TX_WITHOUT_CRC
            })?;
            res = self.collect(opts, rx);
            if !self.stalled {
                break;
            }
        }
        let mut n = res?;
        if opts.rx_crc && n >= 3 {
            // The chip leaves the (already checked) CRC_A in the FIFO.
            let crc = crate::nfca::crc_a(&rx[..n - 2]);
            if rx[n - 2] == (crc & 0xFF) as u8 && rx[n - 1] == (crc >> 8) as u8 {
                n -= 2;
            }
        }
        Ok(n)
    }

    /// Clears the FIFO and all interrupt flags.
    pub fn clear_fifo(&mut self) -> Res<(), I> {
        self.command(CMD_CLEAR_FIFO)
    }
}
