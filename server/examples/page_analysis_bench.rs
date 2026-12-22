//! Reproduce blank-page parser cost without contacting a Serfa instance.
//! Run with `cargo run --locked --release --example page_analysis_bench`.
//! Measures only the parser check, without HTTP, storage or the installed service.

fn time(name: &str, html: &str) {
    let started = std::time::Instant::now();
    let blank = serfa::http::shows_nothing(std::hint::black_box(html));
    println!("{name}: blank={blank} elapsed={:?}", started.elapsed());
}

fn main() {
    for (name, byte) in [("nul", '\0'), ("less-than", '<'), ("ampersand", '&')] {
        time(name, &byte.to_string().repeat(64 << 20));
    }
    // Nested elements: each start tag can scan the stack of open elements.
    let mut kib = 16;
    while kib <= 1024 {
        time(
            &format!("nested div {kib} KiB"),
            &"<div>".repeat((kib << 10) / 5),
        );
        kib *= 2;
    }
    // 1 MiB pages that show no body content while the parser works.
    let mib = 1 << 20;
    time("blank comment", &format!("<!--{}", " ".repeat(mib - 4)));
    time(
        "template nesting",
        &format!("<template>{}", "<div>".repeat(mib / 5 - 2)),
    );
    let mut attributes = String::from("<head><link");
    for i in 0.. {
        if attributes.len() > mib - 16 {
            break;
        }
        attributes.push_str(&format!(" a{i}"));
    }
    time("attributes of one tag", &attributes);
    time(
        "end tags under 500 spans",
        &format!(
            "<template>{}{}",
            "<span>".repeat(500),
            "</x>".repeat((mib - 3010) / 4)
        ),
    );
    let mut reopened = String::from("<template><div>");
    for i in 0..200 {
        reopened.push_str(&format!("<b a={i}>"));
    }
    reopened.push_str("</div>");
    while reopened.len() < mib - 16 {
        reopened.push_str("<div>x</div>");
    }
    time("reopened formatting", &reopened);
    // Each <p>x reopens all k formatting elements, about 1,000 times k
    // nodes per 4 KiB: the node cap must hold after each tag.
    let names = [
        "b", "big", "code", "em", "font", "i", "s", "small", "strike", "strong", "tt", "u",
    ];
    let mut reopening = String::from("<template><div>");
    for (i, name) in names.iter().cycle().take(8000).enumerate() {
        reopening.push_str(&format!("<{name} a={i}>"));
    }
    reopening.push_str("</div>");
    while reopening.len() <= mib - 4 {
        reopening.push_str("<p>x");
    }
    time(
        "8,000 formatting elements reopened by each <p>x",
        &reopening,
    );
}
