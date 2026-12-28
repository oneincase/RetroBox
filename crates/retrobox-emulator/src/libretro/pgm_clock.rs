//! PGM V3021 serial calendar for the isolated MAME 457f5c7 worker.
//! Its stock driver samples localtime() on calendar latch. Use executed
//! simulation frames since 2000-01-01, independent of host date and pauses.
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
struct Clock {
    frame: u64,
    latched: u64,
    command: u8,
    bits: u8,
    reply: u8,
}

impl Clock {
    fn write(&mut self, bit: u16) {
        self.command = (self.command << 1 | (bit & 1) as u8) & 15;
        self.bits += 1;
        if self.bits != 4 {
            return;
        }
        self.bits = 0;
        if self.command == 15 {
            self.latched = self.frame / 60;
        }
        let t = self.latched;
        // The hardware exposes a two-digit year. Repeat the 2000–2099 cycle.
        let mut day = t / 86400 % 36525;
        let mut year = 0;
        while day >= if year % 4 == 0 { 366 } else { 365 } {
            day -= if year % 4 == 0 { 366 } else { 365 };
            year += 1;
        }
        let mut month = 1;
        for len in [
            31,
            if year % 4 == 0 { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ] {
            if day < len {
                break;
            }
            day -= len;
            month += 1;
        }
        let value = match self.command {
            0 => (6 + t / 86400) % 7,
            2 => t / 3600 % 24,
            4 => t % 60,
            6 => month,
            8 => 0,
            10 => day + 1,
            12 => t / 60 % 60,
            14 => year,
            15 => 1,
            _ => 2,
        } as u8;
        self.reply = (value / 10) << 4 | value % 10;
    }

    fn read(&mut self) -> u16 {
        let bit = self.reply & 1;
        self.reply >>= 1;
        bit.into()
    }
}

thread_local! {
    static CLOCK: Cell<Clock> = Cell::new(Clock::default());
}

pub(crate) fn set_frame(frame: u64) {
    CLOCK.with(|c| c.set(Clock { frame, ..c.get() }));
}

extern "C" fn read(_: u32, _: u16) -> u16 {
    CLOCK.with(|c| {
        let mut clock = c.get();
        let bit = clock.read();
        c.set(clock);
        bit
    })
}

extern "C" fn write(_: u32, data: u16, _: u16) {
    CLOCK.with(|c| {
        let mut clock = c.get();
        clock.write(data);
        c.set(clock);
    });
}

pub(super) fn install(lib: &libloading::Library) -> Result<(), String> {
    type Read = extern "C" fn(u32, u16) -> u16;
    type Write = extern "C" fn(u32, u16, u16);
    type Install<T> = unsafe extern "C" fn(i32, i32, u32, u32, u32, u32, T) -> *mut u16;
    // SAFETY: memory.h of the pinned MAME build, CPU 0 program space.
    // The PGM driver maps the 16-bit calendar here on all four board maps.
    // Both callbacks are static and run on the isolated core thread.
    unsafe {
        let r = lib
            .get::<Install<Read>>(b"memory_install_read16_handler\0")
            .map_err(|_| "MAME 缺少 PGM 时钟读接口")?;
        let w = lib
            .get::<Install<Write>>(b"memory_install_write16_handler\0")
            .map_err(|_| "MAME 缺少 PGM 时钟写接口")?;
        CLOCK.with(|c| c.set(Clock::default()));
        r(0, 0, 0xc00006, 0xc00007, 0, 0, read);
        w(0, 0, 0xc00006, 0xc00007, 0, 0, write);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query(clock: &mut Clock, command: u16) -> u16 {
        for bit in (0..4).rev() {
            clock.write(command >> bit);
        }
        (0..8).fold(0, |n, i| n | clock.read() << i)
    }
    #[test]
    fn serial_bcd_calendar_latches_only_on_request() {
        let mut clock = Clock::default();
        assert_eq!(query(&mut clock, 0), 6);
        clock.frame = (59 * 86400 + 13 * 3600 + 34 * 60 + 56) * 60;
        assert_eq!(query(&mut clock, 4), 0);
        assert_eq!(query(&mut clock, 15), 1);
        assert_eq!(query(&mut clock, 2), 0x13);
        assert_eq!(query(&mut clock, 12), 0x34);
        assert_eq!(query(&mut clock, 4), 0x56);
        assert_eq!(query(&mut clock, 6), 2);
        assert_eq!(query(&mut clock, 10), 0x29);
    }
}
