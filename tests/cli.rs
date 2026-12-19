use serde_json::Value;
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn invoke(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_compact-plan"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if !stdin.is_empty() {
        pipe.write_all(stdin.as_bytes()).unwrap();
    }
    drop(pipe);
    child.wait_with_output().unwrap()
}

fn json(args: &[&str], stdin: &str) -> Value {
    let out = invoke(args, stdin);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn sample_budget() {
    let v = json(
        &["examples/events.jsonl", "--config", "examples/config.json"],
        "",
    );
    assert_eq!(v["summary"]["files_before"], 40);
    assert_eq!(v["summary"]["files_after"], 15);
    assert_eq!(v["summary"]["read_bytes"], 638 * 1048576);
    assert_eq!(v["selected"].as_array().unwrap().len(), 6);
    assert_eq!(v["deferred"].as_array().unwrap().len(), 2);
    assert_eq!(v["skipped"].as_array().unwrap().len(), 4);
}

#[test]
fn piped_delta_and_leading_preambles() {
    let rows = include_str!("../examples/active-adds.jsonl");
    let piped = json(&["--delta", "-"], &format!("\u{feff}\u{feff}{rows}"));
    assert_eq!(piped["summary"]["files_after"], 2);
    assert_eq!(piped, json(&["examples/active-adds.jsonl", "--delta"], ""));
}

#[test]
fn refuse_to_replace_an_existing_file() {
    let dir = std::env::temp_dir().join(format!("compact-plan-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("result.json");
    let args = ["examples/events.jsonl", "--out", path.to_str().unwrap()];
    assert!(invoke(&args, "").status.success());
    let data = std::fs::read(&path).unwrap();
    assert_eq!(data, invoke(&["examples/events.jsonl"], "").stdout);
    assert!(!invoke(&args, "").status.success());
    assert_eq!(data, std::fs::read(&path).unwrap());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn reject_bad_options_and_config() {
    for args in [
        vec![],
        vec!["--other"],
        vec!["-", "-"],
        vec!["-", "--delta", "--delta"],
        vec!["-", "--config"],
        vec!["-", "--config", "Cargo.toml"],
        vec!["-", "--out", "--delta"],
        vec!["does-not-exist.jsonl"],
    ] {
        let out = invoke(&args, "");
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn malformed_second_row_never_emits_partial_json() {
    let out = invoke(
        &["-"],
        "{\"path\":\"a\",\"size_bytes\":1,\"partition\":{}}\n{",
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("line 2"));
}

#[test]
fn help_and_version_are_available_without_input() {
    for flag in ["--help", "--version"] {
        let out = invoke(&[flag], "");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("compact-plan"));
    }
}

#[test]
fn html_keeps_untrusted_paths_inside_json() {
    let input = r#"{"path":"</script><script>alert(1)</script>","size_bytes":1,"partition":{}}"#;
    let output = invoke(&["-", "--html"], input);
    assert!(output.status.success());
    let html = String::from_utf8(output.stdout).unwrap();
    assert!(!html.contains("<script>alert(1)"));
    let embedded = html
        .split_once("id=\"data\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert_eq!(
        serde_json::from_str::<Value>(embedded).unwrap(),
        json(&["-"], input)
    );
}
