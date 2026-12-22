//! Reproduce blank-page parser cost without contacting a Serfa instance.
//! Run with `cargo run --locked --release --example page_analysis_bench`.
//! Measures only the parser check, without HTTP, storage or the installed service.

fn main() {
    for (name, byte) in [("nul", '\0'), ("less-than", '<'), ("ampersand", '&')] {
        let html = byte.to_string().repeat(64 << 20);
        let started = std::time::Instant::now();
        let blank = serfa::http::shows_nothing(std::hint::black_box(&html));
        println!("{name}: blank={blank} elapsed={:?}", started.elapsed());
    }
    // Nested elements: each start tag can scan the stack of open elements.
    let mut kib = 16;
    while kib <= 1024 {
        let html = "<div>".repeat((kib << 10) / 5);
        let started = std::time::Instant::now();
        let blank = serfa::http::shows_nothing(std::hint::black_box(&html));
        println!(
            "nested div {kib} KiB: blank={blank} elapsed={:?}",
            started.elapsed()
        );
        kib *= 2;
    }
}
