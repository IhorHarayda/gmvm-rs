mod support;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .unwrap_or_else(|| "demo.win".into());
    std::fs::write(path, support::demo(17))
}
