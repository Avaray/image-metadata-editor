mod batch;
mod error;
mod exif_tags;
mod exif_write;
mod format;
mod jpeg;
mod merge;
mod meta;
mod png;
mod tui;
mod tui_tree;
mod tui_ui;
mod webp;
mod write;

use std::io::Read as _;

use error::Error;

enum Operation {
    Read,
    Set(Vec<merge::SetPayload>),
    Wipe,
    Validate(Vec<merge::SetPayload>),
}

enum Output {
    InPlace,
    Path(std::path::PathBuf),
    Stdout,
}

/// A batch write/--dry-run operation, borrowed from the parsed CLI operation.
enum BatchOp<'a> {
    Set(&'a [merge::SetPayload]),
    Wipe,
}

fn main() {
    if let Err(err) = run() {
        // --json-errors is detected by a plain argv scan (not the parser) so
        // that even usage errors raised while parsing can use the envelope.
        if std::env::args_os().any(|arg| arg == "--json-errors") {
            let kind = match &err {
                Error::Usage(_) => "usage",
                Error::Runtime(_) => "runtime",
            };
            let envelope = serde_json::json!({"error": err.to_string(), "kind": kind, "exit_code": err.exit_code()});
            eprintln!("{envelope}");
        } else {
            eprintln!("ime: {err}");
        }
        std::process::exit(err.exit_code());
    }
}

fn run() -> Result<(), Error> {
    let mut file: Option<std::path::PathBuf> = None;
    let mut sets: Vec<std::ffi::OsString> = Vec::new();
    let mut wipe = false;
    let mut output: Option<std::path::PathBuf> = None;
    let mut dry_run = false;
    let mut diff = false;
    let mut validate = false;
    let mut list_tags = false;
    let mut report: Option<std::path::PathBuf> = None;
    let mut recursive = false;
    let mut tui = false;
    let mut power = false;
    let mut watch = false;
    let mut expand = false;
    let mut parser = lexopt::Parser::from_env();
    while let Some(arg) = parser.next().map_err(|err| Error::usage(err.to_string()))? {
        match arg {
            lexopt::Arg::Short('h') | lexopt::Arg::Long("help") => {
                print_help()?;
                return Ok(());
            }
            lexopt::Arg::Short('v') | lexopt::Arg::Long("version") => {
                write::write_stdout(format!("{}\n", env!("CARGO_PKG_VERSION")).as_bytes())?;
                return Ok(());
            }
            lexopt::Arg::Short('s') | lexopt::Arg::Long("set") => {
                let value = parser.value().map_err(|_| Error::usage("--set requires a JSON argument"))?;
                sets.push(value);
            }
            lexopt::Arg::Short('w') | lexopt::Arg::Long("wipe") => wipe = true,
            lexopt::Arg::Short('o') | lexopt::Arg::Long("output") => {
                let value = parser.value().map_err(|_| Error::usage("--output requires a path argument"))?;
                output = Some(std::path::PathBuf::from(value));
            }
            lexopt::Arg::Long("dry-run") => dry_run = true,
            lexopt::Arg::Long("diff") => diff = true,
            lexopt::Arg::Long("validate") => validate = true,
            lexopt::Arg::Long("list-tags") => list_tags = true,
            lexopt::Arg::Long("report") => {
                let value = parser.value().map_err(|_| Error::usage("--report requires a path argument"))?;
                report = Some(std::path::PathBuf::from(value));
            }
            lexopt::Arg::Long("json-errors") => {}
            lexopt::Arg::Short('r') | lexopt::Arg::Long("recursive") => recursive = true,
            lexopt::Arg::Short('t') | lexopt::Arg::Long("tui") => tui = true,
            lexopt::Arg::Short('p') | lexopt::Arg::Long("power") => power = true,
            lexopt::Arg::Long("watch") => watch = true,
            lexopt::Arg::Short('x') | lexopt::Arg::Long("expand") => expand = true,
            lexopt::Arg::Value(path) => {
                if file.is_some() {
                    return Err(Error::usage("expected a single <file> argument"));
                }
                file = Some(std::path::PathBuf::from(path));
            }
            lexopt::Arg::Short(flag) => return Err(Error::usage(format!("unexpected argument '-{flag}'"))),
            lexopt::Arg::Long(flag) => return Err(Error::usage(format!("unexpected argument '--{flag}'"))),
        }
    }

    if !sets.is_empty() && wipe {
        return Err(Error::usage("--set and --wipe are mutually exclusive"));
    }
    let writing = !sets.is_empty() || wipe;
    if output.is_some() && !writing {
        return Err(Error::usage("--output requires --set or --wipe"));
    }
    if dry_run && !writing {
        return Err(Error::usage("--dry-run requires --set or --wipe"));
    }
    if diff && !writing {
        return Err(Error::usage("--diff requires --set or --wipe"));
    }
    if diff && output.is_some() {
        return Err(Error::usage("--diff and --output are mutually exclusive"));
    }
    if validate {
        if sets.is_empty() {
            return Err(Error::usage("--validate requires --set"));
        }
        if wipe {
            return Err(Error::usage("--validate cannot be combined with --wipe"));
        }
        if output.is_some() {
            return Err(Error::usage("--validate and --output are mutually exclusive"));
        }
        if dry_run {
            return Err(Error::usage("--validate and --dry-run are mutually exclusive"));
        }
        if diff {
            return Err(Error::usage("--validate and --diff are mutually exclusive"));
        }
    }
    if dry_run && output.is_some() {
        return Err(Error::usage("--dry-run and --output are mutually exclusive"));
    }
    if report.as_deref().is_some_and(|path| path.as_os_str() == "-") {
        return Err(Error::usage("--report requires a file path ('-' is not supported)"));
    }
    if tui && report.is_some() {
        return Err(Error::usage("--report cannot be used with --tui"));
    }
    if output.is_some() && recursive {
        return Err(Error::usage("--output cannot be used with --recursive"));
    }
    if sets.iter().filter(|set| set.as_os_str() == "-").count() > 1 {
        return Err(Error::usage("at most one --set - may appear per invocation"));
    }
    if tui && (writing || output.is_some() || dry_run || recursive) {
        return Err(Error::usage("--tui cannot be combined with --set, --wipe, --dry-run, --output, or --recursive"));
    }
    if list_tags {
        if file.is_some() {
            return Err(Error::usage("--list-tags cannot be used with a <file> argument"));
        }
        if tui {
            return Err(Error::usage("--list-tags cannot be used with --tui"));
        }
        return print_json(&serde_json::json!({"tags": exif_tags::catalog()}));
    }
    let Some(file) = file else {
        if writing || output.is_some() || dry_run || recursive || report.is_some() {
            return Err(Error::usage("missing <file> argument"));
        }
        // Bare launch (optionally with --tui/--power/--watch/--expand): TUI in the
        // current directory.
        let cwd = std::env::current_dir().map_err(|err| Error::runtime(format!("cannot open current directory: {err}")))?;
        return tui::run(&cwd, power, watch, expand);
    };
    let stdin_image = file.as_os_str() == "-";
    if tui {
        if stdin_image {
            return Err(Error::usage("--tui cannot be used with <file> - (stdin)"));
        }
        return tui::run(&file, power, watch, expand);
    }
    if watch {
        return Err(Error::usage("--watch requires TUI mode (--tui or no arguments)"));
    }
    if power {
        return Err(Error::usage("--power requires TUI mode (--tui or no arguments)"));
    }
    if expand {
        return Err(Error::usage("--expand requires TUI mode (--tui or no arguments)"));
    }
    if stdin_image && recursive {
        return Err(Error::usage("--recursive cannot be used with <file> - (stdin)"));
    }
    if stdin_image && sets.iter().any(|set| set.as_os_str() == "-") {
        return Err(Error::usage("stdin cannot serve both <file> and --set at once"));
    }

    // Resolve `--set` sources (inline, `-`/stdin, `@<path>`/file), then
    // validate every payload once, before any file is read or touched.
    let mut payloads = Vec::with_capacity(sets.len());
    for set in &sets {
        payloads.push(merge::parse_set_payload(&resolve_payload(set)?)?);
    }

    let operation = if validate {
        Operation::Validate(payloads)
    } else if wipe {
        Operation::Wipe
    } else if payloads.is_empty() {
        Operation::Read
    } else {
        Operation::Set(payloads)
    };
    let output = match output.as_deref() {
        // A stdin write has no in-place target: like the piped example in
        // `02-cli-interface.md`, the result goes to stdout by default.
        None if stdin_image && writing && !dry_run => Output::Stdout,
        None => Output::InPlace,
        Some(path) if path.as_os_str() == "-" => Output::Stdout,
        Some(path) => Output::Path(path.to_path_buf()),
    };

    if stdin_image {
        let bytes = read_input(&file)?;
        return run_single_reported("<stdin>", "<stdin>", None, &bytes, operation, output, dry_run, diff, report.as_deref());
    }
    let root = file.as_path();
    if matches!(std::fs::metadata(root), Ok(kind) if kind.is_dir()) {
        if !matches!(output, Output::InPlace) {
            return Err(Error::usage("--output cannot be used with a directory"));
        }
        return run_batch(root, recursive, operation, dry_run, diff, report.as_deref());
    }
    let bytes = read_input(&file)?;
    run_single_reported(&format!("'{}'", file.display()), &file.display().to_string(), Some(root), &bytes, operation, output, dry_run, diff, report.as_deref())
}

/// Run one file and report `(changed, dropped_unknown_tags)` for `--report`.
fn run_single(display: &str, in_place: Option<&std::path::Path>, bytes: &[u8], operation: Operation, output: Output, dry_run: bool, diff: bool) -> Result<(bool, usize), Error> {
    let detected = format::detect(bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in {display}: expected PNG, JPEG, or WebP (detected by magic bytes)")))?;
    match operation {
        Operation::Read => {
            let metadata = meta::read_metadata(bytes, detected)?;
            print_json(&metadata.to_value())?;
            Ok((false, 0))
        }
        Operation::Set(payloads) => {
            let outcome = write::apply_set(bytes, detected, &payloads)?;
            let summary = (outcome.changed, outcome.unknown_tags);
            if dry_run || diff {
                finish_dry_run(bytes, &outcome, detected, diff)?;
            } else {
                finish_write(in_place, output, bytes, outcome, detected)?;
            }
            Ok(summary)
        }
        Operation::Validate(payloads) => {
            let (valid, diagnostics) = validate_bytes(bytes, detected, &payloads)?;
            print_json(&serde_json::json!({"valid": valid, "diagnostics": diagnostics}))?;
            if valid { Ok((false, 0)) } else { Err(Error::runtime("validation failed")) }
        }
        Operation::Wipe => {
            let outcome = write::apply_wipe(bytes, detected)?;
            let summary = (outcome.changed, outcome.unknown_tags);
            if dry_run || diff {
                finish_dry_run(bytes, &outcome, detected, diff)?;
            } else {
                finish_write(in_place, output, bytes, outcome, detected)?;
            }
            Ok(summary)
        }
    }
}

/// Run a single file and, when `--report` was requested, write a
/// one-entry report document describing the outcome (also on failure,
/// best-effort, before the original error propagates).
fn run_single_reported(display: &str, report_path: &str, in_place: Option<&std::path::Path>, bytes: &[u8], operation: Operation, output: Output, dry_run: bool, diff: bool, report: Option<&std::path::Path>) -> Result<(), Error> {
    match run_single(display, in_place, bytes, operation, output, dry_run, diff) {
        Ok((changed, unknown_tags)) => {
            if let Some(report) = report {
                write_report(report, &[ReportEntry { path: report_path.to_string(), status: "ok", changed, unknown_tags, error: None }])?;
            }
            Ok(())
        }
        Err(err) => {
            if let Some(report) = report {
                let _ = write_report(report, &[ReportEntry { path: report_path.to_string(), status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) }]);
            }
            Err(err)
        }
    }
}

/// One result row of a `--report` document.
struct ReportEntry {
    path: String,
    status: &'static str,
    changed: bool,
    unknown_tags: usize,
    error: Option<String>,
}

fn report_entry_value(entry: &ReportEntry) -> serde_json::Value {
    serde_json::json!({
        "path": entry.path,
        "status": entry.status,
        "changed": entry.changed,
        "unknown_tags": entry.unknown_tags,
        "error": entry.error,
    })
}

/// Write the `--report` JSON document: totals plus one entry per file.
fn write_report(path: &std::path::Path, entries: &[ReportEntry]) -> Result<(), Error> {
    let succeeded = entries.iter().filter(|entry| entry.status == "ok").count();
    let document = serde_json::json!({
        "version": 1,
        "total": entries.len(),
        "succeeded": succeeded,
        "failed": entries.len() - succeeded,
        "results": entries.iter().map(report_entry_value).collect::<Vec<_>>(),
    });
    let mut text = serde_json::to_string_pretty(&document).map_err(|err| Error::runtime(format!("cannot encode report as JSON: {err}")))?;
    text.push('\n');
    std::fs::write(path, text).map_err(|err| Error::runtime(format!("cannot write report to '{}': {err}", path.display())))
}

/// Verify the write result against the source, then route it to its
/// destination. An unchanged in-place result skips the write entirely.
fn finish_write(in_place: Option<&std::path::Path>, output: Output, source: &[u8], outcome: write::WriteOutcome, format: format::ImageFormat) -> Result<(), Error> {
    let in_place_noop = !outcome.changed && matches!(output, Output::InPlace);
    if in_place_noop {
        return Ok(());
    }
    write::verify(source, &outcome.bytes, format)?;
    warn_dropped_unknown(outcome.unknown_tags);
    match output {
        Output::InPlace => match in_place {
            // Stdin writes always resolve to `Output::Stdout`, so an in-place
            // write with no path is unreachable by construction.
            None => unreachable!("stdin writes always resolve to --output -"),
            Some(path) => write::write_atomic(path, &outcome.bytes),
        },
        Output::Path(path) => write::write_atomic(&path, &outcome.bytes),
        Output::Stdout => write::write_stdout(&outcome.bytes),
    }
}

/// A `--dry-run` write: verify the in-memory result exactly like a real write
/// would, then print the resulting metadata instead of writing anything.
fn finish_dry_run(source: &[u8], outcome: &write::WriteOutcome, format: format::ImageFormat, diff: bool) -> Result<(), Error> {
    write::verify(source, &outcome.bytes, format)?;
    warn_dropped_unknown(outcome.unknown_tags);
    let metadata = meta::read_metadata(&outcome.bytes, format)?;
    if diff {
        let before = meta::read_metadata(source, format)?.to_value();
        print_json(&diff_metadata(&before, &metadata.to_value()))
    } else {
        print_json(&metadata.to_value())
    }
}

/// Compute the `--diff` document between two metadata values: for each
/// section, only the keys whose values differ, as `{from, to}` pairs
/// (`null` for an absent side). Sections without changes are omitted.
fn diff_metadata(before: &serde_json::Value, after: &serde_json::Value) -> serde_json::Value {
    let mut result = serde_json::Map::new();
    let mut any = false;
    for section in ["exif", "custom"] {
        let before_map = before.get(section).and_then(serde_json::Value::as_object);
        let after_map = after.get(section).and_then(serde_json::Value::as_object);
        let mut keys: Vec<&String> = Vec::new();
        if let Some(map) = before_map {
            keys.extend(map.keys());
        }
        if let Some(map) = after_map {
            keys.extend(map.keys());
        }
        keys.sort();
        keys.dedup();
        let mut changed = serde_json::Map::new();
        for key in keys {
            let from = before_map.and_then(|map| map.get(key));
            let to = after_map.and_then(|map| map.get(key));
            if from != to {
                changed.insert(key.clone(), serde_json::json!({"from": from.cloned().unwrap_or(serde_json::Value::Null), "to": to.cloned().unwrap_or(serde_json::Value::Null)}));
            }
        }
        if !changed.is_empty() {
            any = true;
            result.insert(section.to_string(), serde_json::Value::Object(changed));
        }
    }
    result.insert("changed".to_string(), serde_json::Value::Bool(any));
    serde_json::Value::Object(result)
}

/// Validate `--set` payloads against a file without writing: collect a
/// diagnostic per offending EXIF tag (unknown name, wrong value type or
/// count), and — when every tag is fine — one generic diagnostic if the
/// full apply/verify would fail (e.g. a bad custom key for the format).
fn validate_bytes(bytes: &[u8], detected: format::ImageFormat, payloads: &[merge::SetPayload]) -> Result<(bool, Vec<serde_json::Value>), Error> {
    let current = meta::read_metadata(bytes, detected)?;
    let mut merged_exif = current.exif.clone();
    for payload in payloads {
        match &payload.exif {
            None => {}
            Some(merge::SetSection::Clear) => merged_exif.clear(),
            Some(merge::SetSection::Merge(map)) => merge::deep_merge(&mut merged_exif, map),
        }
    }
    let mut diagnostics: Vec<serde_json::Value> = Vec::new();
    for (key, value) in &merged_exif {
        if current.exif.get(key) == Some(value) {
            continue;
        }
        if let Err(err) = write::build_tag(key, value) {
            diagnostics.push(serde_json::json!({"tag": key, "message": err.to_string()}));
        }
    }
    if diagnostics.is_empty() {
        match write::apply_set(bytes, detected, payloads) {
            Ok(outcome) => {
                if let Err(err) = write::verify(bytes, &outcome.bytes, detected) {
                    diagnostics.push(serde_json::json!({"tag": null, "message": err.to_string()}));
                }
            }
            Err(err) => diagnostics.push(serde_json::json!({"tag": null, "message": err.to_string()})),
        }
    }
    Ok((diagnostics.is_empty(), diagnostics))
}

/// Report EXIF tags the encoder does not recognize and therefore dropped.
/// Warnings go to stderr so stdout stays pure JSON or image bytes.
fn warn_dropped_unknown(count: usize) {
    if count > 0 {
        eprintln!("warning: dropped {count} unknown EXIF tag(s) the encoder does not recognize");
    }
}

fn run_batch(dir: &std::path::Path, recursive: bool, operation: Operation, dry_run: bool, diff: bool, report: Option<&std::path::Path>) -> Result<(), Error> {
    let entries = batch::collect(dir, recursive);
    match operation {
        Operation::Read => batch_read(&entries, report),
        Operation::Validate(payloads) => batch_validate(&entries, &payloads, report),
        Operation::Set(payloads) => {
            let op = BatchOp::Set(&payloads);
            if dry_run || diff { batch_dry_run(&entries, &op, diff, report) } else { batch_write(&entries, &op, report) }
        }
        Operation::Wipe => {
            let op = BatchOp::Wipe;
            if dry_run || diff { batch_dry_run(&entries, &op, diff, report) } else { batch_write(&entries, &op, report) }
        }
    }
}

/// A batch read prints the aggregated `{ "<path>": <metadata> }` object to
/// stdout. Per-file failures go to stderr without stopping the batch; stdout
/// stays pure JSON. Any failure means exit `1` once the batch completes.
fn batch_read(entries: &[batch::Entry], report: Option<&std::path::Path>) -> Result<(), Error> {
    let mut aggregated = serde_json::Map::new();
    let mut collected: Vec<ReportEntry> = Vec::new();
    let mut errors = 0u32;
    for entry in entries {
        match entry {
            batch::Entry::Failed { path, message } => {
                eprintln!("ERROR {path}: {message}");
                collected.push(ReportEntry { path: path.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(message.clone()) });
                errors += 1;
            }
            batch::Entry::Work { path } => {
                let display = path.display().to_string();
                match read_batch_file(path) {
                    Ok(value) => {
                        collected.push(ReportEntry { path: display.clone(), status: "ok", changed: false, unknown_tags: 0, error: None });
                        aggregated.insert(display, value);
                    }
                    Err(err) => {
                        eprintln!("ERROR {display}: {err}");
                        collected.push(ReportEntry { path: display, status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) });
                        errors += 1;
                    }
                }
            }
        }
    }
    print_json(&serde_json::Value::Object(aggregated))?;
    if let Some(report) = report {
        write_report(report, &collected)?;
    }
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// A batch `--dry-run` prints the same aggregated shape a batch read would,
/// holding every file's would-be result; nothing is written to disk.
fn batch_validate(entries: &[batch::Entry], payloads: &[merge::SetPayload], report: Option<&std::path::Path>) -> Result<(), Error> {
    let mut aggregated = serde_json::Map::new();
    let mut collected: Vec<ReportEntry> = Vec::new();
    let mut errors = 0u32;
    for entry in entries {
        match entry {
            batch::Entry::Failed { path, message } => {
                eprintln!("ERROR {path}: {message}");
                collected.push(ReportEntry { path: path.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(message.clone()) });
                errors += 1;
            }
            batch::Entry::Work { path } => {
                let display = path.display().to_string();
                let outcome = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}"))).and_then(|bytes| {
                    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, or WebP (detected by magic bytes)"))?;
                    validate_bytes(&bytes, detected, payloads)
                });
                match outcome {
                    Ok((valid, diagnostics)) => {
                        if valid {
                            collected.push(ReportEntry { path: display.clone(), status: "ok", changed: false, unknown_tags: 0, error: None });
                        } else {
                            eprintln!("ERROR {display}: validation failed");
                            let messages: Vec<String> = diagnostics.iter().filter_map(|d| d["message"].as_str().map(str::to_string)).collect();
                            collected.push(ReportEntry { path: display.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(messages.join("; ")) });
                            errors += 1;
                        }
                        aggregated.insert(display, serde_json::json!({"valid": valid, "diagnostics": diagnostics}));
                    }
                    Err(err) => {
                        eprintln!("ERROR {display}: {err}");
                        collected.push(ReportEntry { path: display.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) });
                        aggregated.insert(display, serde_json::json!({"valid": false, "diagnostics": [{"tag": null, "message": err.to_string()}]}));
                        errors += 1;
                    }
                }
            }
        }
    }
    print_json(&serde_json::Value::Object(aggregated))?;
    if let Some(report) = report {
        write_report(report, &collected)?;
    }
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn batch_dry_run(entries: &[batch::Entry], op: &BatchOp, diff: bool, report: Option<&std::path::Path>) -> Result<(), Error> {
    let mut aggregated = serde_json::Map::new();
    let mut collected: Vec<ReportEntry> = Vec::new();
    let mut errors = 0u32;
    for entry in entries {
        match entry {
            batch::Entry::Failed { path, message } => {
                eprintln!("ERROR {path}: {message}");
                collected.push(ReportEntry { path: path.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(message.clone()) });
                errors += 1;
            }
            batch::Entry::Work { path } => {
                let display = path.display().to_string();
                match dry_run_batch_file(path, op, diff) {
                    Ok((value, changed, unknown_tags)) => {
                        collected.push(ReportEntry { path: display.clone(), status: "ok", changed, unknown_tags, error: None });
                        aggregated.insert(display, value);
                    }
                    Err(err) => {
                        eprintln!("ERROR {display}: {err}");
                        collected.push(ReportEntry { path: display, status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) });
                        errors += 1;
                    }
                }
            }
        }
    }
    print_json(&serde_json::Value::Object(aggregated))?;
    if let Some(report) = report {
        write_report(report, &collected)?;
    }
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// A batch `--set`/`--wipe` modifies each supported file in place, with
/// per-file progress on stderr and a final summary line. One file's failure
/// never stops the batch; any failure means exit `1` after the summary.
fn batch_write(entries: &[batch::Entry], op: &BatchOp, report: Option<&std::path::Path>) -> Result<(), Error> {
    let total = entries.len();
    let mut succeeded = 0usize;
    let mut errors = 0usize;
    let mut collected: Vec<ReportEntry> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let n = index + 1;
        match entry {
            batch::Entry::Failed { path, message } => {
                eprintln!("[{n}/{total}] ERROR {path}: {message}");
                collected.push(ReportEntry { path: path.clone(), status: "error", changed: false, unknown_tags: 0, error: Some(message.clone()) });
                errors += 1;
            }
            batch::Entry::Work { path } => {
                let display = path.display().to_string();
                match apply_batch_write(path, op) {
                    Ok((changed, unknown_tags)) => {
                        eprintln!("[{n}/{total}] OK {display}");
                        if unknown_tags > 0 {
                            eprintln!("[{n}/{total}] WARNING {display}: dropped {unknown_tags} unknown EXIF tag(s) the encoder does not recognize");
                        }
                        collected.push(ReportEntry { path: display, status: "ok", changed, unknown_tags, error: None });
                        succeeded += 1;
                    }
                    Err(err) => {
                        eprintln!("[{n}/{total}] ERROR {display}: {err}");
                        collected.push(ReportEntry { path: display, status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) });
                        errors += 1;
                    }
                }
            }
        }
    }
    eprintln!("Done: {succeeded}/{total} succeeded, {errors} errors");
    if let Some(report) = report {
        write_report(report, &collected)?;
    }
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn read_batch_file(path: &std::path::Path) -> Result<serde_json::Value, Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, or WebP (detected by magic bytes)"))?;
    Ok(meta::read_metadata(&bytes, detected)?.to_value())
}

fn dry_run_batch_file(path: &std::path::Path, op: &BatchOp, diff: bool) -> Result<(serde_json::Value, bool, usize), Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, or WebP (detected by magic bytes)"))?;
    let outcome = match op {
        BatchOp::Set(payloads) => write::apply_set(&bytes, detected, payloads)?,
        BatchOp::Wipe => write::apply_wipe(&bytes, detected)?,
    };
    write::verify(&bytes, &outcome.bytes, detected)?;
    if outcome.unknown_tags > 0 {
        eprintln!("warning: dropped {} unknown EXIF tag(s) in {}", outcome.unknown_tags, path.display());
    }
    let summary = (outcome.changed, outcome.unknown_tags);
    let after = meta::read_metadata(&outcome.bytes, detected)?.to_value();
    let value = if diff { diff_metadata(&meta::read_metadata(&bytes, detected)?.to_value(), &after) } else { after };
    Ok((value, summary.0, summary.1))
}

fn apply_batch_write(path: &std::path::Path, op: &BatchOp) -> Result<(bool, usize), Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, or WebP (detected by magic bytes)"))?;
    let outcome = match op {
        BatchOp::Set(payloads) => write::apply_set(&bytes, detected, payloads)?,
        BatchOp::Wipe => write::apply_wipe(&bytes, detected)?,
    };
    if !outcome.changed {
        return Ok((false, 0));
    }
    let summary = (outcome.changed, outcome.unknown_tags);
    write::verify(&bytes, &outcome.bytes, detected)?;
    write::write_atomic(path, &outcome.bytes)?;
    Ok(summary)
}

/// Resolve one `--set` argument to its payload text: `-` reads stdin, `@<path>`
/// reads a file, anything else is an inline JSON5 string. The payload path
/// keeps its raw bytes, so non-UTF-8 file names work as `--set @...` sources.
fn resolve_payload(set: &std::ffi::OsStr) -> Result<String, Error> {
    #[cfg(unix)]
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    if set == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).map_err(|err| Error::runtime(format!("cannot read --set payload from stdin: {err}")))?;
        return Ok(text);
    }
    #[cfg(unix)]
    if let Some(path_bytes) = set.as_bytes().strip_prefix(b"@") {
        let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(path_bytes.to_vec()));
        return std::fs::read_to_string(&path).map_err(|err| Error::runtime(format!("cannot read --set payload file '{}': {err}", path.display())));
    }
    #[cfg(not(unix))]
    if let Some(path) = set.to_str().and_then(|set| set.strip_prefix('@')) {
        return std::fs::read_to_string(path).map_err(|err| Error::runtime(format!("cannot read --set payload file '{path}': {err}")));
    }
    set.to_str().map(str::to_string).ok_or_else(|| Error::runtime("invalid --set JSON: argument is not valid UTF-8"))
}

fn print_json(value: &serde_json::Value) -> Result<(), Error> {
    let mut json = serde_json::to_string_pretty(value).map_err(|err| Error::runtime(format!("cannot encode metadata as JSON: {err}")))?;
    json.push('\n');
    write::write_stdout(json.as_bytes())
}

fn read_input(path: &std::path::Path) -> Result<Vec<u8>, Error> {
    if path.as_os_str() == "-" {
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes).map_err(|err| Error::runtime(format!("cannot read <stdin>: {err}")))?;
        return Ok(bytes);
    }
    std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read '{}': {err}", path.display())))
}

fn print_help() -> Result<(), Error> {
    let text = format!(
        "ime {} — read, write, and wipe metadata in PNG, JPEG, and WebP files.\n\nUsage:\n  ime <file>                          Print all metadata as JSON to stdout (use - for stdin)\n  ime <dir> [--recursive]             Print {{\"<path>\": <metadata>}} for every image in the directory\n  ime <file|dir> --set <JSON>         Merge a JSON object into the metadata (repeatable)\n  ime <file|dir> --wipe               Remove all metadata\n  ime <file|dir> --set <JSON> --dry-run  Print the would-be result without writing anything\n  ime <file> --set <JSON> -o <path>   Write the result to <path> instead (use - for stdout)\n  ime [--tui] [<path>]                Open the interactive TUI (default directory: current)\n  ime --help                          Print this help and exit\n  ime --version                       Print the version number and exit\n\n<JSON> is inline JSON5, - (read the payload from stdin), or @<path> (read it from a file).\n--set and --wipe are mutually exclusive; --output works on a single file only.\nWith stdin input and no --output, write results go to stdout.\n--power skips TUI confirmations; --watch live-refreshes the TUI file list.\n--expand (-x) shows object keys / array items inline in the metadata panel.\n",
        env!("CARGO_PKG_VERSION")
    );
    write::write_stdout(text.as_bytes())
}
