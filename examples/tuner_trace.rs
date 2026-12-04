//! Deterministic register trace used by scripts/upstream-parity.py.
use anyhow::Result;
use rtl_sdr_rust::{
    device::Model,
    tuner::TunerBus,
    tuners::{Tuner, TunerKind},
};
struct Trace {
    registers: Vec<[u8; 256]>,
    pointer: [u8; 256],
    writes: Vec<[u8; 3]>,
    gpio: Vec<(u8, bool)>,
    cal: u8,
}
impl TunerBus for Trace {
    fn i2c_write(&mut self, addr: u8, data: &[u8]) -> Result<()> {
        self.pointer[addr as usize] = data[0];
        for (i, &value) in data.iter().enumerate().skip(1) {
            let reg = data[0].wrapping_add((i - 1) as u8);
            self.registers[addr as usize][reg as usize] = value;
            self.writes.push([addr, reg, value]);
        }
        Ok(())
    }
    fn i2c_read(&mut self, addr: u8, data: &mut [u8]) -> Result<()> {
        for (i, value) in data.iter_mut().enumerate() {
            let reg = self.pointer[addr as usize].wrapping_add(i as u8);
            *value = match (addr, reg) {
                (0xc8, 7) => self.registers[addr as usize][reg as usize] | 1,
                (0xac, 0x2f) => 0xc0,
                (0xc6, 0xe) => self.cal,
                _ => self.registers[addr as usize][reg as usize],
            };
        }
        Ok(())
    }
    fn gpio(&mut self, pin: u8, value: bool) -> Result<()> {
        self.gpio.push((pin, value));
        Ok(())
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let kind = match args[0].as_str() {
        "1" => TunerKind::E4000,
        "2" => TunerKind::Fc0012,
        "3" => TunerKind::Fc0013,
        "4" => TunerKind::Fc2580,
        _ => anyhow::bail!("unsupported trace tuner"),
    };
    let mut bus = Trace {
        registers: vec![[0; 256]; 256],
        pointer: [0; 256],
        writes: vec![],
        gpio: vec![],
        cal: args[4].parse()?,
    };
    let mut tuner = Tuner::new(kind, Model::Generic);
    tuner.xtal = args[3].parse()?;
    let result = tuner.init(&mut bus).and_then(|()| {
        let value = args[2].parse::<i32>()?;
        match args[1].as_str() {
            "init" => Ok(()),
            "tune" => tuner.tune(&mut bus, value as u32),
            "gain" => tuner.gain_value(&mut bus, value),
            "mode" => tuner.gain_mode(&mut bus, value != 0),
            "bw" => tuner.bandwidth(&mut bus, value as u32).map(|_| ()),
            _ => anyhow::bail!("unknown trace action"),
        }
    });
    println!(
        "{}",
        serde_json::json!({"result":if result.is_ok(){0}else{-1},"writes":bus.writes,"gpio":bus.gpio})
    );
    Ok(())
}
