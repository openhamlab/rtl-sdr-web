use rtl_sdr_rust::tools::adsb::{Demod, DEFAULT_BUF_LENGTH};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&a[1]).unwrap();
    let mut demod = Demod::default();
    demod.quality = (a[2].parse::<f64>().unwrap() * 10.) as i32;
    demod.allowed_errors = a[3].parse().unwrap();
    demod.short_output = a[4] == "1";
    demod.verbose = a[5] == "1";
    for block in data.chunks_exact(DEFAULT_BUF_LENGTH) {
        print!("{}", demod.process(block));
    }
}
