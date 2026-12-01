//! End-to-end tests for the `plat` binary.
//!
//! These run the real executable as a child process (Cargo builds it and
//! exposes its path as `CARGO_BIN_EXE_plat`), exactly as a user or an agent
//! would, and check stdout, stderr, and the exit code. They test the CLI
//! contract from `spec/09-tooling.md`: JSON on stdout, human output on stderr,
//! exit codes 0 / 1 / 2.
//!
//! Commands run from `tests/fixtures/` with relative file names, so paths in
//! the output (and in snapshots) are short and the same on every machine.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

struct Output {
    code: i32,
    stdout: String,
    stderr: String,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Runs `plat <args>` inside `tests/fixtures/`.
fn plat(args: &[&str]) -> Output {
    plat_in(&fixtures(), args)
}

fn plat_in(dir: &Path, args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_plat"))
        .args(args)
        .current_dir(dir)
        .env_remove("NO_COLOR")
        .output()
        .expect("failed to run the plat binary");
    Output {
        code: out.status.code().expect("plat exited normally"),
        stdout: String::from_utf8(out.stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(out.stderr).expect("stderr is UTF-8"),
    }
}

fn json(stdout: &str) -> Value {
    serde_json::from_str(stdout)
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{stdout}"))
}

// --- plat check ----------------------------------------------------------

#[test]
fn check_clean_file() {
    let out = plat(&["check", "clean.plat"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.is_empty(), "human mode keeps stdout empty");
    assert_eq!(out.stderr.trim(), "plat check: no problems found in 1 file");
}

#[test]
fn check_clean_file_json() {
    let out = plat(&["check", "--json", "clean.plat"]);
    assert_eq!(out.code, 0);
    assert!(
        out.stderr.is_empty(),
        "JSON mode writes nothing to stderr: {}",
        out.stderr
    );
    let doc = json(&out.stdout);
    assert_eq!(doc["schema"], "platinum.diagnostics/v1");
    assert_eq!(doc["tool"], "plat check");
    assert_eq!(doc["summary"]["errors"], 0);
    assert_eq!(doc["diagnostics"], Value::Array(vec![]));
}

#[test]
fn check_errors_json() {
    let out = plat(&["check", "--json", "lex_errors.plat"]);
    assert_eq!(out.code, 1, "errors mean exit code 1");
    let doc = json(&out.stdout);
    let codes: Vec<&str> = doc["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .map(|d| d["code"].as_str().expect("code string"))
        .collect();
    assert_eq!(codes, ["PT0001", "PT0007", "PT0005"], "sorted by position");
    assert_eq!(doc["summary"]["errors"], 3);
    assert_eq!(doc["diagnostics"][0]["primary"]["file"], "lex_errors.plat");
    assert_eq!(doc["diagnostics"][0]["primary"]["start"]["line"], 2);
    assert_eq!(doc["diagnostics"][0]["primary"]["start"]["col"], 15);
}

#[test]
fn check_errors_human() {
    let out = plat(&["check", "--color", "never", "lex_errors.plat"]);
    assert_eq!(out.code, 1);
    assert!(out.stdout.is_empty());
    insta::assert_snapshot!(out.stderr);
}

#[test]
fn check_several_files_reports_all() {
    let out = plat(&["check", "--json", "clean.plat", "lex_errors.plat"]);
    assert_eq!(out.code, 1);
    let doc = json(&out.stdout);
    assert_eq!(doc["summary"]["errors"], 3);
    assert!(
        doc["diagnostics"]
            .as_array()
            .expect("array")
            .iter()
            .all(|d| d["primary"]["file"] == "lex_errors.plat")
    );
}

#[test]
fn check_all_examples_from_the_spec() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let out = plat_in(
        &examples,
        &[
            "check",
            "hello.plat",
            "shapes.plat",
            "bank.plat",
            "refund.plat",
            "dashboard.plat",
            "broken/bank_fee.plat",
            "broken/missing_needs.plat",
            "broken/non_exhaustive.plat",
        ],
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stderr.contains("no problems found in 8 files"),
        "{}",
        out.stderr
    );
}

#[test]
fn check_missing_file_is_a_usage_error() {
    let out = plat(&["check", "does_not_exist.plat"]);
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("cannot read `does_not_exist.plat`"),
        "{}",
        out.stderr
    );
}

#[test]
fn check_needs_at_least_one_file() {
    let out = plat(&["check"]);
    assert_eq!(
        out.code, 2,
        "clap reports missing arguments with exit code 2"
    );
}

/// Nesting at the parser's limit must not overflow the stack. On Windows the
/// main thread would be too small (DECISIONS D-31).
#[test]
fn check_survives_the_deepest_nesting() {
    let dir = std::env::temp_dir().join(format!("plat-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for (name, open, close, levels, code) in [
        ("blocks.plat", "if a { ", "}", 60, 0),
        ("records.plat", "R { x: ", " }", 120, 0),
        ("too_deep.plat", "if a { ", "}", 5000, 1),
    ] {
        let body = format!("{}a{}", open.repeat(levels), close.repeat(levels));
        std::fs::write(dir.join(name), format!("fn main() {{ {body} }}\n")).expect("written");
        let out = plat_in(&dir, &["check", "--json", name]);
        assert_eq!(out.code, code, "{name}: {}", out.stderr);
        assert_eq!(json(&out.stdout)["summary"]["errors"], code, "{name}");
    }
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

// --- plat explain ----------------------------------------------------------

#[test]
fn explain_human() {
    let out = plat(&["explain", "PT0002"]);
    assert_eq!(out.code, 0);
    assert!(
        out.stdout
            .starts_with("PT0002: unterminated string literal (lexing)\n\n"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("Example:"));
}

#[test]
fn explain_json() {
    let out = plat(&["explain", "--json", "pt0005"]);
    assert_eq!(out.code, 0);
    let doc = json(&out.stdout);
    assert_eq!(doc["schema"], "platinum.explain/v1");
    assert_eq!(doc["code"], "PT0005", "normalized to canonical form");
    assert_eq!(doc["title"], "malformed number literal");
    assert_eq!(doc["area"], "lexing");
    assert!(
        doc["explanation"]
            .as_str()
            .expect("string")
            .contains("0b102")
    );
}

#[test]
fn explain_rejects_malformed_and_unknown_codes() {
    let bad = plat(&["explain", "PT1"]);
    assert_eq!(bad.code, 2);
    assert!(
        bad.stderr.contains("expected the form PT0001"),
        "{}",
        bad.stderr
    );

    let unknown = plat(&["explain", "PT0999"]);
    assert_eq!(unknown.code, 2);
    assert!(
        unknown.stderr.contains("not a known diagnostic code"),
        "{}",
        unknown.stderr
    );
}

// --- not yet implemented -----------------------------------------------------

#[test]
fn run_says_when_it_arrives() {
    let out = plat(&["run", "clean.plat"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("arrives in M1"), "{}", out.stderr);
}

// --- plat fmt ----------------------------------------------------------------

/// A fresh directory with the given files, removed at the end.
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str, files: &[(&str, &str)]) -> Workspace {
        let dir = std::env::temp_dir().join(format!("plat-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for (file, text) in files {
            std::fs::write(dir.join(file), text).expect("written");
        }
        Workspace(dir)
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).expect("readable")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const UGLY: &str = "fn  f( ){a;b}\n";
const PRETTY: &str = "fn f() { a; b }\n";

#[test]
fn fmt_rewrites_files() {
    let w = Workspace::new("rewrite", &[("a.plat", UGLY), ("b.plat", PRETTY)]);
    let out = plat_in(&w.0, &["fmt", "a.plat", "b.plat"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.is_empty());
    assert!(out.stderr.contains("formatted a.plat"), "{}", out.stderr);
    assert!(
        out.stderr.contains("1 of 2 files changed"),
        "{}",
        out.stderr
    );
    assert_eq!(w.read("a.plat"), PRETTY);
    assert_eq!(w.read("b.plat"), PRETTY);
    assert_eq!(
        std::fs::read_dir(&w.0).expect("dir").count(),
        2,
        "no temporary files"
    );
}

#[test]
fn fmt_check_changes_nothing() {
    let w = Workspace::new("check", &[("a.plat", UGLY), ("b.plat", PRETTY)]);
    let out = plat_in(&w.0, &["fmt", "--check", "a.plat", "b.plat"]);
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("would format a.plat"), "{}", out.stderr);
    assert_eq!(w.read("a.plat"), UGLY);
    assert_eq!(plat_in(&w.0, &["fmt", "--check", "b.plat"]).code, 0);
}

#[test]
fn fmt_json() {
    let w = Workspace::new("json", &[("a.plat", UGLY), ("b.plat", PRETTY)]);
    let out = plat_in(&w.0, &["fmt", "--json", "--check", "a.plat", "b.plat"]);
    assert_eq!(out.code, 1);
    assert!(out.stderr.is_empty(), "{}", out.stderr);
    let doc = json(&out.stdout);
    assert_eq!(doc["schema"], "platinum.fmt/v1");
    assert_eq!(doc["check"], true);
    assert_eq!(doc["files"][0]["file"], "a.plat");
    assert_eq!(doc["files"][0]["changed"], true);
    assert_eq!(doc["files"][1]["changed"], false);
}

#[test]
fn fmt_leaves_broken_files_alone() {
    let w = Workspace::new("broken", &[("bad.plat", "fn  f( {\n"), ("a.plat", UGLY)]);
    let out = plat_in(&w.0, &["fmt", "--json", "bad.plat", "a.plat"]);
    assert_eq!(out.code, 1);
    let doc = json(&out.stdout);
    assert_eq!(doc["schema"], "platinum.diagnostics/v1");
    assert_eq!(doc["tool"], "plat fmt");
    assert_eq!(w.read("bad.plat"), "fn  f( {\n");
    assert_eq!(
        w.read("a.plat"),
        PRETTY,
        "the other file is still formatted"
    );
}

#[test]
fn fmt_needs_files_that_exist() {
    assert_eq!(plat(&["fmt"]).code, 2);
    assert_eq!(plat(&["fmt", "does_not_exist.plat"]).code, 2);
}
