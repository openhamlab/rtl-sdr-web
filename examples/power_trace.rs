use rtl_sdr_rust::tools::power::{trace, Window};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let windows = [
        "rectangle",
        "hamming",
        "blackman",
        "blackman-harris",
        "hann-poisson",
        "youssef",
        "kaiser",
        "bartlett",
    ];
    let window = Window::parse(windows[a[5].parse::<usize>().unwrap()]).unwrap();
    let data = std::fs::read(&a[8]).unwrap();
    let out = trace(
        &a[1],
        a[2].parse().unwrap(),
        a[3] == "1",
        a[4].parse().unwrap(),
        window,
        a[6] == "1",
        a[7].parse().unwrap(),
        &data,
    )
    .unwrap();
    print!("{out}");
}
