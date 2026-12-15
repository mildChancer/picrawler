//! Section 6: the Robot HAT driver from `robot_hat` 2.5.x: `I2C` (bus
//! scan, address choice, write with retry), `PWM`, `Servo`, and the MCU
//! reset in `device.reset_mcu`. Only the paths the motion code uses are
//! ported; the register writes are byte-for-byte those of Python.

use crate::platform::Platform;
use crate::py::math::sqrt;
use crate::py::text::{int_from_str_base16, strip};
use crate::py::{n, py_min, Float, Int, Num, PyErr, PyExc, PyResult};

/// `I2C.RETRY`.
pub const RETRY: usize = 5;
/// `PWM.REG_CHN`, `REG_PSC`, `REG_ARR`, `REG_PSC2`, `REG_ARR2`.
pub const REG_CHN: i64 = 0x20;
pub const REG_PSC: i64 = 0x40;
pub const REG_ARR: i64 = 0x44;
pub const REG_PSC2: i64 = 0x50;
pub const REG_ARR2: i64 = 0x54;
/// `PWM.ADDR`: the addresses the HAT's MCU can have.
pub const ADDR: [i64; 3] = [0x14, 0x15, 0x16];
/// `PWM.CLOCK`.
pub const CLOCK: f64 = 72_000_000.0;
/// `Servo.MAX_PW`, `MIN_PW`, `FREQ`, `PERIOD`.
pub const MAX_PW: i64 = 2500;
pub const MIN_PW: i64 = 500;
pub const FREQ: i64 = 50;
pub const PERIOD: i64 = 4095;
/// `device.PIN["MCURST"]`.
pub const MCURST: i64 = 5;

/// `robot_hat.I2C`.
#[derive(Clone, Debug)]
pub struct I2c {
    pub bus: i64,
    /// The `SMBus` object (platform handle).
    pub handle: usize,
    pub address: i64,
}

impl I2c {
    /// `I2C(address=[...], bus=1)`: open the bus, scan it, and use the first
    /// listed address that is present (else the first one).
    pub fn new(p: &mut dyn Platform, address: &[i64], bus: i64) -> PyResult<I2c> {
        let handle = p.smbus_open(bus)?;
        let mut i2c = I2c {
            bus,
            handle,
            address: 0,
        };
        let connected = i2c.scan(p)?;
        i2c.address = match address.iter().find(|a| connected.contains(a)) {
            Some(&a) => a,
            None => *address.first().ok_or_else(PyErr::list_index)?,
        };
        Ok(i2c)
    }

    /// `I2C.scan()`: run `i2cdetect -y <bus>` and parse its table.
    pub fn scan(&self, p: &mut dyn Platform) -> PyResult<Vec<i64>> {
        let path = p.command_path("i2cdetect")?;
        let prog = if path.is_empty() {
            "i2cdetect"
        } else {
            path.as_str()
        };
        let cmd = format!("{} -y {}", prog, self.bus);
        let output = p.run_command(&cmd)?;
        parse_i2cdetect(&output)
    }

    /// `I2C._write_word_data(reg, data)`: up to `RETRY` attempts; `OSError`s
    /// are swallowed and the result is `False` (PLAN.md Q21).
    pub fn write_word_data(&self, p: &mut dyn Platform, reg: i64, data: i128) -> PyResult<bool> {
        for _ in 0..RETRY {
            match p.smbus_write_word_data(self.handle, self.address, reg, data) {
                Ok(()) => return Ok(true),
                Err(e) if e.exc.is_os_error() => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// `I2C.write([reg, b1, b2])`: three bytes go out as one SMBus word
    /// write with `b2` as the high byte.
    pub fn write3(&self, p: &mut dyn Platform, reg: i64, b1: i128, b2: i128) -> PyResult<()> {
        let word = (b2 << 8) + b1;
        self.write_word_data(p, reg, word)?;
        Ok(())
    }
}

/// The address parsing of `I2C.scan()` (robot_hat 2.5.x): every line after
/// the header that contains `:`; the cells after the first `:` split on
/// single spaces; `--`, `UU` and anything `int(x, 16)` rejects are skipped.
pub fn parse_i2cdetect(output: &str) -> PyResult<Vec<i64>> {
    let mut addresses = Vec::new();
    for line in output.split('\n').skip(1) {
        if line.is_empty() || !line.contains(':') {
            continue;
        }
        let cells = line.split(':').nth(1).unwrap_or("");
        for address in strip(cells).split(' ') {
            if address == "--" || address == "UU" {
                continue;
            }
            if let Some(v) = int_from_str_base16(address)? {
                addresses.push(v);
            }
        }
    }
    Ok(addresses)
}

/// `robot_hat.PWM` (the state that reaches the bus).
#[derive(Clone, Debug)]
pub struct Pwm {
    pub i2c: I2c,
    pub channel: i64,
    pub timer_index: i64,
    /// `_prescaler` (set by `freq()` during construction).
    pub prescaler: i128,
}

impl Pwm {
    /// `PWM(channel)`: find the HAT, validate the channel, `freq(50)`.
    pub fn new(p: &mut dyn Platform, channel: i64) -> PyResult<Pwm> {
        let i2c = I2c::new(p, &ADDR, 1)?;
        if !(0..=19).contains(&channel) {
            return Err(PyErr::value(format!(
                "channel must be in range of 0-19, not \"{}\"",
                channel
            )));
        }
        let timer_index = if channel < 16 {
            // int(channel/4)
            (n(channel) / 4).get()?.to_int()? as i64
        } else if channel == 16 || channel == 17 {
            4
        } else if channel == 18 {
            5
        } else {
            6
        };
        let mut pwm = Pwm {
            i2c,
            channel,
            timer_index,
            prescaler: 0,
        };
        pwm.freq(p, Int(50))?;
        Ok(pwm)
    }

    /// `PWM._i2c_write(reg, value)`.
    fn i2c_write(&self, p: &mut dyn Platform, reg: i64, value: i128) -> PyResult<()> {
        let value_h = value >> 8;
        let value_l = value & 0xff;
        self.i2c.write3(p, reg, value_h, value_l)
    }

    /// `PWM.freq(freq)`: pick the prescaler/period pair closest to `freq`
    /// and write both.
    pub fn freq(&mut self, p: &mut dyn Platform, freq: Num) -> PyResult<()> {
        let freq = Int(freq.to_int()?);
        let mut result_ap: Vec<(i128, i128)> = Vec::new();
        let mut result_acy: Vec<Num> = Vec::new();
        let mut st = sqrt(n(CLOCK) / freq).get()?.to_int()?;
        st -= 5;
        if st <= 0 {
            st = 1;
        }
        for psc in st..st + 10 {
            let arr = (n(CLOCK) / freq / Int(psc)).get()?.to_int()?;
            result_ap.push((psc, arr));
            result_acy.push((n(freq) - (n(CLOCK) / Int(psc) / Int(arr))).abs().get()?);
        }
        let best = py_min(&result_acy)?;
        let i = result_acy
            .iter()
            .position(|x| x.py_eq(best))
            .ok_or_else(|| PyErr::unsupported("list.index(min(...)) found nothing"))?;
        let (psc, arr) = result_ap[i];
        self.set_prescaler(p, Int(psc))?;
        self.set_period(p, Int(arr))?;
        Ok(())
    }

    /// `PWM.prescaler(prescaler)`. Python also recomputes `_freq` from the
    /// module-global timer table, which only matters by failing for a zero
    /// prescaler (PLAN.md D9).
    pub fn set_prescaler(&mut self, p: &mut dyn Platform, prescaler: Num) -> PyResult<()> {
        self.prescaler = prescaler.round0()?;
        if self.prescaler == 0 {
            return Err(PyErr::zero_division("float division by zero"));
        }
        let reg = if self.timer_index < 4 {
            REG_PSC + self.timer_index
        } else {
            REG_PSC2 + self.timer_index - 4
        };
        self.i2c_write(p, reg, self.prescaler - 1)
    }

    /// `PWM.period(arr)` (see [`Pwm::set_prescaler`] for `_freq`).
    pub fn set_period(&mut self, p: &mut dyn Platform, arr: Num) -> PyResult<()> {
        let arr = arr.round0()?;
        if arr == 0 {
            return Err(PyErr::zero_division("float division by zero"));
        }
        let reg = if self.timer_index < 4 {
            REG_ARR + self.timer_index
        } else {
            REG_ARR2 + self.timer_index - 4
        };
        self.i2c_write(p, reg, arr)
    }

    /// `PWM.pulse_width(value)`.
    pub fn pulse_width(&mut self, p: &mut dyn Platform, pulse_width: Num) -> PyResult<()> {
        let value = pulse_width.to_int()?;
        let reg = REG_CHN + self.channel;
        self.i2c_write(p, reg, value)
    }
}

/// `robot_hat.Servo`.
#[derive(Clone, Debug)]
pub struct Servo {
    pub pwm: Pwm,
}

impl Servo {
    /// `Servo(channel)`: PWM setup, then period 4095 and the 50 Hz
    /// prescaler.
    pub fn new(p: &mut dyn Platform, channel: i64) -> PyResult<Servo> {
        let mut pwm = Pwm::new(p, channel)?;
        pwm.set_period(p, Int(PERIOD as i128))?;
        let prescaler = (n(CLOCK) / FREQ / PERIOD).get()?;
        pwm.set_prescaler(p, prescaler)?;
        Ok(Servo { pwm })
    }

    /// `Servo.angle(angle)`: clamp to ±90°, map to 500–2500 µs.
    pub fn angle(&mut self, p: &mut dyn Platform, angle: Num) -> PyResult<()> {
        let mut angle = angle;
        if angle.py_lt(Int(-90)) {
            angle = Int(-90);
        }
        if angle.py_gt(Int(90)) {
            angle = Int(90);
        }
        // mapping(angle, -90, 90, MIN_PW, MAX_PW)
        let pulse_width_time =
            ((n(angle) - (-90)) * (MAX_PW - MIN_PW) / (90 - (-90)) + MIN_PW).get()?;
        self.pulse_width_time(p, pulse_width_time)
    }

    /// `Servo.pulse_width_time(us)`.
    pub fn pulse_width_time(
        &mut self,
        p: &mut dyn Platform,
        pulse_width_time: Num,
    ) -> PyResult<()> {
        let mut pwt = pulse_width_time;
        if pwt.py_gt(Int(MAX_PW as i128)) {
            pwt = Int(MAX_PW as i128);
        }
        if pwt.py_lt(Int(MIN_PW as i128)) {
            pwt = Int(MIN_PW as i128);
        }
        let pwr = (n(pwt) / 20000).get()?;
        let value = (n(pwr) * PERIOD).get()?.to_int()?;
        self.pwm.pulse_width(p, Int(value))
    }
}

/// `robot_hat.device.set_pin(pin, value)`: drive a GPIO with `pinctrl` (or
/// `raspi-gpio`). With neither installed, Python hits an undefined name
/// (PLAN.md Q18).
pub fn set_pin(p: &mut dyn Platform, pin: i64, value: bool) -> PyResult<()> {
    let pincmd = if p.command_exists("pinctrl")? {
        "pinctrl"
    } else if p.command_exists("raspi-gpio")? {
        "raspi-gpio"
    } else {
        return Err(PyErr::new(PyExc::NameError, "name 'error' is not defined"));
    };
    let cmd = format!(
        "{} set {} op {}",
        pincmd,
        pin,
        if value { "dh" } else { "dl" }
    );
    p.run_command(&cmd)?;
    Ok(())
}

/// `robot_hat.utils.reset_mcu()` (→ `device.reset_mcu()`): pulse the MCU
/// reset line low for 10 ms.
pub fn reset_mcu(p: &mut dyn Platform) -> PyResult<()> {
    set_pin(p, MCURST, false)?;
    p.sleep(Float(0.01))?;
    set_pin(p, MCURST, true)?;
    p.sleep(Float(0.01))?;
    Ok(())
}
