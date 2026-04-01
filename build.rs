use std::env;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=AGENT_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=AGENT_BUILD_TAG");

    if let Some(commit) = read_non_empty_env("AGENT_BUILD_COMMIT")
        .or_else(|| git_output(&["rev-parse", "--short=12", "HEAD"]))
    {
        println!("cargo:rustc-env=AGENT_BUILD_COMMIT={commit}");
    }
    if let Some(tag) = read_non_empty_env("AGENT_BUILD_TAG")
        .or_else(|| git_output(&["describe", "--tags", "--exact-match"]))
    {
        println!("cargo:rustc-env=AGENT_BUILD_TAG={tag}");
    }
}

fn read_non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
