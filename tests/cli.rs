//! Tests of the command line: in-process through `cli::run` and as a separate process.

use std::io::{self, Write};
use std::process::{Command, Stdio};

use log_sampler::cli::run;

fn run_cli(args: &[&str], input: &str) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let mut stdin = input.as_bytes();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run(&args, &mut stdin, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn numbered(count: usize) -> String {
    let mut text = String::new();
    for i in 0..count {
        text.push_str("line ");
        text.push_str(&i.to_string());
        text.push('\n');
    }
    text
}

fn line_numbers(output: &str) -> Vec<usize> {
    output
        .lines()
        .map(|line| line.split_whitespace().nth(1).unwrap().parse().unwrap())
        .collect()
}

#[test]
fn reservoir_mode_writes_the_sample_in_input_order() {
    // log-sampler --mode reservoir --size 100 --seed 7
    let args = ["--mode", "reservoir", "--size", "100", "--seed", "7"];
    let (code, out, err) = run_cli(&args, &numbered(1_000));
    assert_eq!(code, 0);
    let numbers = line_numbers(&out);
    assert_eq!(numbers.len(), 100);
    assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(err.contains("seen=1000 kept=100 dropped=900"), "{err}");
    let (_, again, _) = run_cli(&args, &numbered(1_000));
    assert_eq!(out, again);
}

#[test]
fn reservoir_mode_adds_weights() {
    let args = ["--mode", "reservoir", "--size", "100", "--weights"];
    let (code, out, _) = run_cli(&args, &numbered(1_000));
    assert_eq!(code, 0);
    assert!(out.lines().all(|line| line.ends_with(" sample_weight=10")));
}

#[test]
fn reservoir_mode_lets_errors_pass() {
    let mut input = String::new();
    for i in 0..100 {
        input.push_str("info ");
        input.push_str(&i.to_string());
        input.push('\n');
        if i % 40 == 0 {
            input.push_str("ERROR e");
            input.push_str(&i.to_string());
            input.push('\n');
        }
    }
    let (code, out, err) = run_cli(&["--mode", "reservoir", "--size", "1"], &input);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 4);
    assert_eq!(out.lines().filter(|l| l.contains("ERROR")).count(), 3);
    assert!(err.contains("seen=103 kept=4"), "{err}");
}

#[test]
fn rate_mode_keeps_whole_traces_and_errors() {
    let input = "ERROR a\ninfo b\ninfo c\n";
    let (code, out, err) = run_cli(&["--mode", "rate", "--rate", "0"], input);
    assert_eq!(code, 0);
    assert_eq!(out, "ERROR a\n");
    assert!(err.contains("seen=3 kept=1 dropped=2"), "{err}");
    let (_, all, _) = run_cli(&["--mode", "rate", "--rate", "1"], input);
    assert_eq!(all, input);
    let (_, strict, _) = run_cli(
        &["--mode", "rate", "--rate", "0", "--no-keep-errors"],
        input,
    );
    assert_eq!(strict, "");
}

#[test]
fn per_key_mode_limits_each_key() {
    let input = "k=a one\r\n\nk=a two\nk=b three\nk=a four\n";
    let args = [
        "--mode",
        "per-key",
        "--first",
        "1",
        "--then-every",
        "1000",
        "--key-field",
        "k",
        "--max-keys",
        "10",
    ];
    let (code, out, err) = run_cli(&args, input);
    assert_eq!(code, 0);
    assert_eq!(out, "k=a one\nk=b three\n");
    assert!(err.contains("seen=4 kept=2 dropped=2"), "{err}");
}

#[test]
fn dedup_mode_collapses_repeats() {
    let input = "disk 1 full\ndisk 2 full\ndisk 3 full\n";
    let (code, out, _) = run_cli(&["--mode", "dedup"], input);
    assert_eq!(code, 0);
    assert_eq!(out, "disk 1 full\ndisk 1 full repeated=2 first=1 last=3\n");
}

#[test]
fn dedup_mode_reads_json_lines_with_timestamps() {
    let input = concat!(
        "{\"msg\":\"hi 1\",\"ts\":\"2024-01-01T00:00:00Z\"}\n",
        "{\"msg\":\"hi 2\",\"ts\":\"2024-01-01T00:00:01Z\"}\n",
        "{\"msg\":\"hi 3\",\"ts\":\"2024-01-01T00:01:00Z\"}\n",
    );
    let args = [
        "--mode",
        "dedup",
        "--json",
        "--message-field",
        "msg",
        "--timestamp-field",
        "ts",
        "--window-ms",
        "5000",
        "--max-templates",
        "10",
    ];
    let (code, out, err) = run_cli(&args, input);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3);
    let summary: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(summary["message"], "hi 1");
    assert_eq!(summary["repeated"], 1);
    assert_eq!(summary["first"], 1_704_067_200_000_u64);
    assert_eq!(summary["last"], 1_704_067_201_000_u64);
    assert!(lines[2].contains("hi 3"));
}

#[test]
fn json_weights_are_added_to_objects() {
    let input = "{\"message\":\"hi\",\"level\":\"info\"}\n";
    let args = ["--mode", "rate", "--rate", "1", "--json", "--weights"];
    let (code, out, _) = run_cli(&args, input);
    assert_eq!(code, 0);
    assert!(out.contains("\"sample_weight\":1.0"), "{out}");
    let (_, level_out, _) = run_cli(
        &[
            "--mode",
            "rate",
            "--rate",
            "0",
            "--json",
            "--level-field",
            "level",
        ],
        "{\"level\":\"error\"}\n",
    );
    assert_eq!(level_out, "{\"level\":\"error\"}\n");
}

#[test]
fn usage_errors_exit_with_two() {
    let cases: [&[&str]; 7] = [
        &[],
        &["--mode", "nope"],
        &["--bogus"],
        &["--mode", "reservoir", "--size", "x"],
        &["--mode", "rate", "--rate", "2"],
        &["--mode"],
        &["--mode", "reservoir", "--size", "0"],
    ];
    for args in cases {
        let (code, out, err) = run_cli(args, "x\n");
        assert_eq!(code, 2, "args {args:?}: {err}");
        assert_eq!(out, "");
        assert!(err.contains("invalid_config"), "{err}");
    }
}

#[test]
fn help_prints_usage() {
    let (code, out, err) = run_cli(&["--help"], "");
    assert_eq!(code, 0);
    assert!(out.starts_with("usage: trysac-log-sampler"));
    assert_eq!(err, "");
}

#[test]
fn bad_input_exits_with_one() {
    let (code, _, err) = run_cli(&["--mode", "rate", "--json"], "{\"ok\":1}\nnot json\n");
    assert_eq!(code, 1);
    assert!(
        err.contains("invalid_input") && err.contains("line 2"),
        "{err}"
    );
    let huge = format!("{}\n", "a".repeat(70_000));
    let (code, _, err) = run_cli(&["--mode", "rate"], &huge);
    assert_eq!(code, 1);
    assert!(err.contains("input_too_large"), "{err}");
    let (code, _, _) = run_cli(&["--mode", "dedup", "--json"], "nope\n");
    assert_eq!(code, 1);
    let (code, _, _) = run_cli(&["--mode", "reservoir", "--json"], "nope\n");
    assert_eq!(code, 1);
}

struct Broken;

impl Write for Broken {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_failures_exit_with_one() {
    let args = [
        "--mode".to_owned(),
        "rate".to_owned(),
        "--rate".to_owned(),
        "1".to_owned(),
    ];
    let mut stdin = "hello\n".as_bytes();
    let mut err = Vec::new();
    let code = run(&args, &mut stdin, &mut Broken, &mut err);
    assert_eq!(code, 1);
    assert!(String::from_utf8(err).unwrap().contains("[io]"));
}

#[test]
fn the_built_executable_samples_standard_input() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_trysac-log-sampler"))
        .args(["--mode", "reservoir", "--size", "100", "--seed", "7"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(numbered(1_000).as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 100);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("seen=1000 kept=100 dropped=900"),
        "{stderr}"
    );
    let failing = Command::new(env!("CARGO_BIN_EXE_trysac-log-sampler"))
        .arg("--nope")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(failing.status.code(), Some(2));
}
