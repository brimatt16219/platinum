//! `plat fmt`: rewrite files in the one standard style.
//!
//! With `--check` nothing is written, and the exit code says whether anything
//! would change, which is what a CI job needs. Files are handled one by one: a
//! file that does not parse is reported and left alone, and the others are
//! still formatted.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use plat_diag::{DiagnosticBag, HumanOptions, SourceFile, SourceMap, render_human, render_json};
use plat_syntax::{FormatError, format};
use serde_json::json;

use crate::{EXIT_USAGE, check::load};

/// Schema identifier for `plat fmt --json` (documented in spec/09-tooling.md).
const SCHEMA: &str = "platinum.fmt/v1";

pub fn run(files: &[PathBuf], check: bool, json: bool, color: bool) -> ExitCode {
    let mut sources = SourceMap::new();
    let mut diagnostics = DiagnosticBag::new();
    let mut results: Vec<(String, bool)> = Vec::new();

    for path in files {
        let file = match load(path) {
            Ok(file) => file,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(EXIT_USAGE);
            }
        };
        let id = sources.add(file);
        let Some(file) = sources.get(id) else {
            continue;
        };
        match format(id, file) {
            Ok(text) => {
                let changed = text != file.text();
                if changed
                    && !check
                    && let Err(message) = write(path, file, &text)
                {
                    eprintln!("error: {message}");
                    return ExitCode::from(EXIT_USAGE);
                }
                results.push((path.display().to_string(), changed));
            }
            Err(FormatError::Syntax(mut errors)) => diagnostics.append(&mut errors),
            Err(FormatError::Internal(what)) => {
                eprintln!(
                    "error: the formatter has a bug: {what}. `{}` was not changed.",
                    path.display()
                );
                return ExitCode::from(101);
            }
        }
    }

    diagnostics.sort();
    let changed = results.iter().filter(|(_, changed)| *changed).count();
    if diagnostics.has_errors() {
        // The document is the usual one for diagnostics.
        if json {
            println!("{}", render_json("plat fmt", &diagnostics, &sources));
        } else {
            let options = HumanOptions { color };
            eprint!("{}", render_human(&diagnostics, &sources, options));
            eprintln!("plat fmt: files with syntax errors were not changed");
        }
        return ExitCode::from(1);
    }
    if json {
        let files = results.iter();
        let files = files.map(|(file, changed)| json!({ "file": file, "changed": changed }));
        let files: Vec<_> = files.collect();
        println!(
            "{:#}",
            json!({ "schema": SCHEMA, "check": check, "files": files })
        );
    } else {
        for (file, _) in results.iter().filter(|(_, changed)| *changed) {
            eprintln!(
                "{} {file}",
                if check { "would format" } else { "formatted" }
            );
        }
        let total = results.len();
        eprintln!(
            "plat fmt: {changed} of {total} files {}",
            if check { "need formatting" } else { "changed" }
        );
    }
    if check && changed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Writes to a temporary file and renames it, so that a failure in the middle
/// cannot leave half a file behind.
fn write(path: &Path, old: &SourceFile, text: &str) -> Result<(), String> {
    let explain = |e: std::io::Error| format!("cannot write `{}`: {e}", old.name());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".plat-fmt");
    let temporary = path.with_file_name(name);
    std::fs::write(&temporary, text).map_err(explain)?;
    std::fs::rename(&temporary, path).map_err(explain)
}
