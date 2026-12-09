use std::{env, fs, path::Path};

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let package_json = Path::new(&manifest_dir).join("../../package.json");
    println!("cargo:rerun-if-changed={}", package_json.display());

    if let Ok(contents) = fs::read_to_string(&package_json)
        && let Some(version) = extract_top_level_version(&contents)
    {
        println!("cargo:rustc-env=EMC2_APP_VERSION={version}");
    }
}

fn extract_top_level_version(json: &str) -> Option<&str> {
    let mut depth = 0usize;
    for line in json.lines() {
        let trimmed = line.trim();
        if depth == 1
            && let Some(rest) = trimmed.strip_prefix("\"version\"")
            && let Some(rest) = rest.trim_start().strip_prefix(':')
        {
            let rest = rest.trim_start().strip_prefix('"')?;
            let end = rest.find('"')?;
            let version = &rest[..end];
            if !version.is_empty()
                && version.len() <= 100
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
            {
                return Some(version);
            }
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    None
}
