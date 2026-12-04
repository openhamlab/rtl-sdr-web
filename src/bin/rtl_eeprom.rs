fn main() {
    std::process::exit(rtl_sdr_rust::tools::eeprom::main(
        std::env::args().collect(),
    ))
}
