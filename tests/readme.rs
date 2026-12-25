//! Keep the dependency lines in README.md usable from a downstream project.

use std::{fs, path::Path};

/// Return the version requirement for `name` in the first `[dependencies]` table.
fn requirement(toml: &str, name: &str) -> Option<String> {
    toml.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[dependencies]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split('#').next()?.split_once('=')?;
            (key.trim() == name).then(|| value.trim().trim_matches('"').to_owned())
        })
}

/// The public API exposes REVM types, so a consumer on another major version
/// cannot compile the README example.
#[test]
fn readme_states_the_revm_requirement_of_this_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // `cargo package` normalizes Cargo.toml and keeps the authored file beside it.
    let manifest = fs::read_to_string(root.join("Cargo.toml.orig"))
        .or_else(|_| fs::read_to_string(root.join("Cargo.toml")))
        .unwrap();
    let readme = fs::read_to_string(root.join("README.md"))
        .unwrap()
        .replace("\r\n", "\n");

    let used = requirement(&manifest, "revm").expect("Cargo.toml depends on revm");
    let documented = readme
        .split("```toml\n")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .find_map(|block| requirement(block, "revm"));
    assert_eq!(
        documented,
        Some(used),
        "README.md must show consumers the revm requirement from Cargo.toml"
    );
}
