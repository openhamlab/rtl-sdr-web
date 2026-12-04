use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&a[1]).unwrap();
    let block = a[2].parse().unwrap();
    let out = rtl_sdr_rust::tools::fm::trace(&a[3..], &data, block);
    std::io::stdout().write_all(&out).unwrap();
}
