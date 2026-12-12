use stunt_core::Config;

/// Every TOML block in the docs and README must parse.
#[test]
fn documented_configurations_parse() -> std::io::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    for doc in [
        "README.md",
        "docs/migrating-from-neosync.md",
        "stunt.example.toml",
        "bench/customers.toml",
        "bench/orders-limit.toml",
    ] {
        // Windows checkouts may turn line endings into CRLF.
        let text = std::fs::read_to_string(format!("{root}/{doc}"))?.replace("\r\n", "\n");
        let blocks: Vec<String> = if doc.ends_with(".toml") {
            vec![text]
        } else {
            text.split("```toml\n").skip(1).filter_map(|b| b.split("```").next().map(str::to_owned)).collect()
        };
        assert!(!blocks.is_empty(), "{doc} has no TOML");
        for block in blocks {
            // Fragments (one section) are completed with a root.
            let full =
                if block.contains("[[root]]") { block.clone() } else { format!("[[root]]\ntable = \"t\"\n{block}") };
            if let Err(e) = Config::parse(&full) {
                panic!("{doc}: {e}\n{block}");
            }
        }
    }
    Ok(())
}
