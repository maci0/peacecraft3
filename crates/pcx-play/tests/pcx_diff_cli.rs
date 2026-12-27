//! The `pcx-diff` binary, driven end to end: real files in, stdout out.

use std::path::PathBuf;
use std::process::Command;

use pcx_play::{AssetMode, RunConfig, run, smoke, smoke_config};

fn write_trace(name: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("trace file must write");
    path
}

fn diff(left: &std::path::Path, right: &std::path::Path) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg(left)
        .arg(right)
        .output()
        .expect("pcx-diff must run");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().expect("pcx-diff must exit"),
    )
}

#[test]
fn the_cli_reports_unchanged_and_the_first_divergence() {
    let a = run(&smoke(), &smoke_config()).expect("smoke must run");
    let b = run(&smoke(), &smoke_config()).expect("smoke must run");
    let config = RunConfig {
        asset_mode: AssetMode::Reforged,
        ..smoke_config()
    };
    let c = run(&smoke(), &config).expect("smoke must run");

    let a_path = write_trace("a.trace", &a.encode());
    let b_path = write_trace("b.trace", &b.encode());
    let c_path = write_trace("c.trace", &c.encode());

    let (stdout, stderr, code) = diff(&a_path, &b_path);
    assert_eq!(code, 0);
    assert_eq!(stdout, "unchanged\n");
    assert_eq!(stderr, "");

    let (stdout, stderr, code) = diff(&a_path, &c_path);
    assert_eq!(code, 1);
    assert_eq!(
        stdout,
        "diverge tick=header field=asset-mode left=vanilla right=reforged\n"
    );
    assert_eq!(stderr, "");

    let (stdout, _, code) = diff(&a_path, &a_path);
    assert_eq!(code, 0);
    assert_eq!(stdout, "unchanged\n");
}

#[test]
fn script_traces_compare_and_incompatible_schemas_are_refused() {
    use pcx_play::campaign::{ChapterTrace, NativeRecord};
    use pcx_play::scripts::AssetIdentity;
    use pcx_script::Value;
    let a = ChapterTrace {
        chapter: "synthetic".into(),
        identity: AssetIdentity {
            edition: "synthetic".into(),
            version: "fixture".into(),
            source: "memory".into(),
        },
        sources: Vec::new(),
        ticks: 1,
        calls: Vec::new(),
        natives: vec![NativeRecord {
            sequence: 0,
            tick: Some(0),
            name: "Observed".into(),
            args: Vec::new(),
            result: Value::Bool(true),
        }],
        gates: Vec::new(),
    };
    let mut b = a.clone();
    b.natives[0].result = Value::Bool(false);
    let a_path = write_trace("script-a.trace", &a.encode());
    let b_path = write_trace("script-b.trace", &b.encode());
    assert_eq!(diff(&a_path, &a_path), ("unchanged\n".into(), "".into(), 0));
    let (stdout, stderr, code) = diff(&a_path, &b_path);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    assert!(
        stdout.contains("tick=0 field=script.event[0].native:Observed"),
        "{stdout}"
    );
    let unit = write_trace(
        "unit-for-schema.trace",
        &run(&smoke(), &smoke_config()).unwrap().encode(),
    );
    let (_, stderr, code) = diff(&a_path, &unit);
    assert_eq!(code, 2);
    assert!(stderr.contains("trace schemas"));
    let malformed = write_trace("invalid-script.trace", b"pcx-script-trace 2\n");
    assert_eq!(diff(&a_path, &malformed).2, 2);
}

fn minimize_files(prefix: &str, right_map: &str, expectation: &str) -> (PathBuf, PathBuf) {
    let scenario = |map: &str, x: i32, expectation: &str| {
        format!(
            "pcx-rpl 1\nscenario minimize-case\nmap {map}\nticks 2\nseed 99\nasset-mode vanilla\nspawn 0 0 0\nat 0 move 0 move {x} 0\nexpect 0 units 1\n{expectation}"
        )
    };
    let left = write_trace(
        &format!("{prefix}-left.rpl"),
        scenario("synthetic.map", 1, "").as_bytes(),
    );
    let right = write_trace(
        &format!("{prefix}-right.rpl"),
        scenario(right_map, 2, expectation).as_bytes(),
    );
    (left, right)
}

fn minimize_command(
    left: &std::path::Path,
    right: &std::path::Path,
    args: &[&str],
) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg("minimize")
        .arg(left)
        .arg(right)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn the_cli_refuses_missing_arguments_and_unreadable_files() {
    // Arity: no arguments, one, and three are all usage refusals, and the
    // usage line stays on stderr with stdout unused.
    for args in [
        Vec::<String>::new(),
        vec!["a.trace".to_string()],
        vec![
            "a.trace".to_string(),
            "b.trace".to_string(),
            "c.trace".to_string(),
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
            .args(&args)
            .output()
            .expect("pcx-diff must run");
        assert_eq!(output.status.code(), Some(2), "args={args:?}");
        assert!(output.stdout.is_empty(), "args={args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("usage:"),
            "args={args:?}"
        );
    }
    // A file that cannot be read is a refusal, not a panic.
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pcx-diff-absent.trace");
    let output = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg(&missing)
        .arg(&missing)
        .output()
        .expect("pcx-diff must run");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot read"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // `minimize` without its budget is a usage refusal too.
    let output = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg("minimize")
        .output()
        .expect("pcx-diff must run");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("usage:"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn minimize_cli_runs_fresh_pairs_and_reports_corpus_minimum() {
    let (left, right) = minimize_files("minimize-positive", "synthetic.map", "");
    let output = minimize_command(&left, &right, &["8", "20", "20", "6", "3", "6", "8", "1"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("minimum-seed=1 original-seed=8 oracle-evaluations=4 inspections=6 status=CorpusExhausted\n"), "{stdout}");
    assert!(stdout.contains("field=unit[0].x"), "{stdout}");
    assert!(output.stderr.is_empty());

    let output = minimize_command(&left, &right, &["8", "1", "20", "1"]);
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout).unwrap().contains(
        "minimum-seed=8 original-seed=8 oracle-evaluations=1 inspections=1 status=BudgetExhausted"
    ));
}

#[test]
fn minimize_cli_refuses_nonreproduction_and_incompatible_headers() {
    let (left, right) = minimize_files("minimize-incompatible", "different.map", "");
    let output = minimize_command(&left, &right, &["8", "10", "10", "1"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("map identity")
    );
    assert!(output.stdout.is_empty());

    let output = minimize_command(&left, &left, &["8", "10", "10", "1"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("did not reproduce")
    );
}

#[test]
fn minimize_cli_preserves_oracle_errors_and_rejects_bad_budgets() {
    let (left, right) = minimize_files("minimize-errors", "synthetic.map", "expect 0 units 99\n");
    let output = minimize_command(&left, &right, &["8", "10", "10", "1"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("expectation")
    );
    assert!(output.stdout.is_empty());

    for args in [["8", "0", "10"], ["8", "10", "0"], ["bad-seed", "10", "10"]] {
        let output = minimize_command(&left, &right, &args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

fn side_by_side_cmd(args: &[&str]) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg("side-by-side")
        .args(args)
        .output()
        .expect("pcx-diff side-by-side must run");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().expect("pcx-diff must exit"),
    )
}

#[test]
fn side_by_side_cli_covers_json_text_diffs_unequal_lengths_and_limits() {
    let base = run(&smoke(), &smoke_config()).unwrap();
    let mut diverged = base.clone();
    diverged.ticks[1].units[0].x += 7;
    diverged.ticks.pop();
    diverged.header.tick_count = diverged.ticks.len() as u64;

    let mut header_only = base.clone();
    header_only.header.asset_mode = AssetMode::Hd;

    let base_path = write_trace("sbs-base.trace", &base.encode());
    let div_path = write_trace("sbs-div.trace", &diverged.encode());
    let hdr_path = write_trace("sbs-hdr.trace", &header_only.encode());
    let b_s = base_path.to_str().unwrap();
    let d_s = div_path.to_str().unwrap();
    let h_s = hdr_path.to_str().unwrap();

    // Help goes to stdout with exit 0 and empty stderr.
    let help = Command::new(env!("CARGO_BIN_EXE_pcx-diff"))
        .arg("--help")
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert!(String::from_utf8_lossy(&help.stdout).contains("side-by-side"));

    // Identical unit-state JSON (exit 0).
    let (stdout, stderr, code) = side_by_side_cmd(&[b_s, b_s, "--format", "json"]);
    assert_eq!(code, 0);
    assert_eq!(stderr, "");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["schema"], "unit-state");
    assert_eq!(json["identical"], true);
    assert_eq!(json["header_diffs"], serde_json::json!([]));
    assert!(json["first_divergence"].is_null());
    assert_eq!(json["total_ticks"], base.ticks.len() as u64);
    assert_eq!(json["compared_ticks"], base.ticks.len() as u64);
    assert_eq!(json["matching_ticks"], base.ticks.len() as u64);
    assert_eq!(json["diverging_ticks"], 0);
    assert_eq!(json["truncated"], false);
    assert_eq!(json["rows"].as_array().unwrap().len(), base.ticks.len());

    // Header-only divergence (exit 1, first_divergence.tick == null).
    let (stdout, stderr, code) = side_by_side_cmd(&[b_s, h_s, "--format=json", "--only-diffs"]);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["identical"], false);
    assert_eq!(json["header_diffs"][0]["field"], "asset-mode");
    assert!(json["first_divergence"]["tick"].is_null());
    assert_eq!(json["rows"], serde_json::json!([]));

    // Diverging + unequal length + text format (exit 1).
    let (stdout, stderr, code) = side_by_side_cmd(&[b_s, d_s, "--only-diffs"]);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    assert!(stdout.contains("status=diverged"), "{stdout}");
    assert!(stdout.contains("left_only"), "{stdout}");
    assert!(stdout.contains("unit[0].x"), "{stdout}");

    // Right-longer (`right_only`) + `--max-ticks` truncation (exit 1).
    let (stdout, stderr, code) = side_by_side_cmd(&[
        d_s,
        b_s,
        "--format",
        "json",
        "--only-diffs",
        "--max-ticks",
        "1",
    ]);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["truncated"], true);
    assert_eq!(json["total_ticks"], base.ticks.len() as u64);
    assert_eq!(json["diverging_ticks"], 2);
    assert_eq!(json["rows"].as_array().unwrap().len(), 1);
    assert_eq!(json["rows"][0]["tick"], 1);
    assert_eq!(json["rows"][0]["status"], "diverge");

    // Full right-longer JSON includes `right_only`.
    let (stdout, stderr, code) = side_by_side_cmd(&[d_s, b_s, "--format", "json"]);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        json["rows"].as_array().unwrap().last().unwrap()["status"],
        "right_only"
    );
    assert!(json["rows"].as_array().unwrap().last().unwrap()["left"].is_null());

    // Script-execution traces (exit 0 and exit 1) + incompatible schema (exit 2).
    use pcx_play::campaign::{ChapterTrace, NativeRecord};
    use pcx_play::scripts::AssetIdentity;
    use pcx_script::Value;
    let script_a = ChapterTrace {
        chapter: "synthetic".into(),
        identity: AssetIdentity {
            edition: "synthetic".into(),
            version: "fixture".into(),
            source: "memory".into(),
        },
        sources: Vec::new(),
        ticks: 2,
        calls: Vec::new(),
        natives: vec![NativeRecord {
            sequence: 0,
            tick: Some(1),
            name: "Probe".into(),
            args: Vec::new(),
            result: Value::Int(1),
        }],
        gates: Vec::new(),
    };
    let mut script_b = script_a.clone();
    script_b.natives[0].result = Value::Int(2);
    let sa_path = write_trace("sbs-script-a.trace", &script_a.encode());
    let sb_path = write_trace("sbs-script-b.trace", &script_b.encode());
    let sa = sa_path.to_str().unwrap();
    let sb = sb_path.to_str().unwrap();

    let (stdout, stderr, code) = side_by_side_cmd(&[sa, sb, "--format", "json"]);
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["schema"], "script-execution");
    assert_eq!(json["first_divergence"]["tick"], 1);
    assert_eq!(json["rows"][0]["status"], "match");
    assert_eq!(json["rows"][1]["status"], "diverge");

    let (stdout, stderr, code) = side_by_side_cmd(&[sa, b_s, "--format", "json"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("trace schemas"));

    // Invalid flags / limits refuse with exit 2 and empty stdout.
    for bad in [
        vec![b_s, b_s, "--max-ticks", "0"],
        vec![b_s, b_s, "--max-ticks", "100001"],
        vec![b_s, b_s, "--format", "xml"],
        vec![b_s, b_s, "--unknown-flag"],
        vec![b_s],
    ] {
        let (stdout, stderr, code) = side_by_side_cmd(&bad);
        assert_eq!(code, 2, "args={bad:?}");
        assert!(stdout.is_empty(), "args={bad:?}");
        assert!(!stderr.is_empty(), "args={bad:?}");
    }
}

#[test]
fn playrun_script_trace_map_refuses_invalid_args_and_existing_output() {
    let bin = env!("CARGO_BIN_EXE_playrun-script");
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert!(String::from_utf8_lossy(&help.stdout).contains("trace-map"));

    for bad in [
        vec!["trace-map"],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "bogus",
            "--seed",
            "1",
            "--ticks",
            "1",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "100001",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "10",
            "--step-mode",
            "legacy",
            "--step-us",
            "10000",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "5",
            "--escape-at",
            "6",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "5",
            "--step-mode",
            "bogus",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "5",
            "--step-mode",
            "counter",
            "--step-us",
            "0",
        ],
        vec![
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "5",
            "--sample-every",
            "0",
        ],
    ] {
        let out = Command::new(bin).args(&bad).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "args={bad:?}");
        assert!(out.stdout.is_empty(), "args={bad:?}");
        assert!(!out.stderr.is_empty(), "args={bad:?}");
    }

    // Existing --output file must be refused with exit 2 before touching it.
    let existing = write_trace("trace-map-existing.json", b"keep\n");
    let out = Command::new(bin)
        .args([
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "1",
            "--output",
            existing.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep\n");

    // Existing --preload-out directory must be refused with exit 2.
    let existing_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("trace-map-preload-dir");
    std::fs::create_dir_all(&existing_dir).unwrap();
    let out = Command::new(bin)
        .args([
            "trace-map",
            "--install",
            "/nonexistent",
            "--map",
            "/nonexistent.w3m",
            "--addon",
            "roc",
            "--seed",
            "1",
            "--ticks",
            "1",
            "--preload-out",
            existing_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("preload output directory already exists")
    );
}
