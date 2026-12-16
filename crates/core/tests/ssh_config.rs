use ssh_jumper_core::ssh_config::*;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn parses_hosts_and_includes_from_fixture() {
    let parsed = parse(&fixture("ssh_config_main"));
    assert_eq!(
        parsed.hosts,
        [
            "alpha",
            "beta",
            "gamma",
            "quoted one",
            "delta",
            "inner",
            "epsilon"
        ]
    );
    assert_eq!(parsed.includes, ["ssh_config_included", "extra config"]);
}

#[test]
fn match_block_includes_are_skipped() {
    let parsed = parse(&fixture("ssh_config_included"));
    assert_eq!(parsed.hosts, ["included-one"]);
    assert!(parsed.includes.is_empty());
}

#[test]
fn keywords_are_case_insensitive_with_equals() {
    let parsed = parse("hOsT = a b\nINCLUDE=\"x y\"\n  host\tc");
    assert_eq!(parsed.hosts, ["a", "b", "c"]);
    assert_eq!(parsed.includes, ["x y"]);
}

#[test]
fn long_lines_are_skipped_and_reading_continues() {
    let long = format!("Host {}", "a".repeat(5000));
    let text = format!("Host before\n{long}\nHost after\n");
    assert_eq!(parse(&text).hosts, ["before", "after"]);
}

#[test]
fn malformed_input_does_not_panic() {
    let parsed = parse("Host \"unterminated\n=\n\"\nHost ☃ é\n\u{0}\n");
    assert!(parsed.hosts.contains(&"☃".to_string()));
}

#[test]
fn wildcards() {
    assert!(wildcard_match("*", "anything"));
    assert!(wildcard_match("*", ""));
    assert!(wildcard_match("web?", "web1"));
    assert!(!wildcard_match("web?", "web"));
    assert!(wildcard_match("*.example.com", "a.b.example.com"));
    assert!(!wildcard_match("*.example.com", "example.org"));
    assert!(wildcard_match("a*b*c", "aXXbYYc"));
    assert!(!wildcard_match("a*b*c", "aXXbYY"));
    assert!(wildcard_match("exact", "exact"));
    assert!(!wildcard_match("exact", "exact2"));
}
