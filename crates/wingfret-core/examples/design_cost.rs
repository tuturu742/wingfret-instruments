use wingfret_core::filters::design_dispersion;
fn main() {
    let t = std::time::Instant::now();
    let mut acc = 0.0;
    let n = 10_000;
    for i in 0..n {
        let f1 = 41.0 + (i % 400) as f64;
        acc += design_dispersion(1e-4, f1, 48000.0, 4, 48000.0 / f1).a;
    }
    println!("{:.2} us per design ({acc})", t.elapsed().as_secs_f64() * 1e6 / n as f64);
}
