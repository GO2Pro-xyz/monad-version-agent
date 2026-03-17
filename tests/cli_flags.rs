use serde_json::Value;
use std::process::Command;

fn binary_path() -> &'static str {
    env!("CARGO_BIN_EXE_validator-version-agent")
}

#[test]
fn help_flag_prints_usage_and_examples() {
    let output = Command::new(binary_path())
        .arg("--help")
        .output()
        .expect("help command must run");

    assert!(output.status.success(), "help should exit with code 0");
    let stdout = String::from_utf8(output.stdout).expect("help stdout should be utf8");
    assert!(stdout.contains("USAGE:"));
    assert!(stdout.contains("AGENT_RUN_ONCE=true"));
    assert!(stdout.contains("AGENT_SAVE_LOGS=true"));
}

#[test]
fn version_flag_prints_json_with_commit_and_tag_keys() {
    let output = Command::new(binary_path())
        .arg("--version")
        .output()
        .expect("version command must run");

    assert!(output.status.success(), "version should exit with code 0");
    let stdout = String::from_utf8(output.stdout).expect("version stdout should be utf8");
    let parsed: Value = serde_json::from_str(stdout.trim()).expect("version output must be valid json");

    assert_eq!(parsed["name"], "validator-version-agent");
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert!(parsed.get("commit").is_some(), "commit key must exist");
    assert!(parsed.get("tag").is_some(), "tag key must exist");
}

#[test]
fn unknown_flag_returns_exit_code_2() {
    let output = Command::new(binary_path())
        .arg("--unknown")
        .output()
        .expect("unknown flag command must run");

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).expect("stderr should be utf8");
    assert!(stderr.contains("unexpected argument `--unknown`"));
}
