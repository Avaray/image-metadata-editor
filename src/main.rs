mod batch;
mod error;
mod exif_tags;
mod exif_write;
mod format;
mod jpeg;
mod mcp;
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
    EmbedComfyuiWorkflow(serde_json::Value),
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
    EmbedComfyuiWorkflow(&'a serde_json::Value),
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
    let mut info = false;
    let mut backup = false;
    let mut select: Vec<String> = Vec::new();
    let mut no_exif = false;
    let mut no_custom = false;
    let mut truncate: Option<usize> = None;
    let mut report: Option<std::path::PathBuf> = None;
    let mut recursive = false;
    let mut tui = false;
    let mut power = false;
    let mut watch = false;
    let mut expand = false;
    let mut extract_comfyui: Option<std::path::PathBuf> = None;
    let mut embed_comfyui: Option<std::path::PathBuf> = None;
    let mut mcp = false;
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
            lexopt::Arg::Long("info") => info = true,
            lexopt::Arg::Long("backup") => backup = true,
            lexopt::Arg::Long("select") => {
                let value = parser.value().map_err(|_| Error::usage("--select requires a comma-separated path list"))?;
                for part in value.to_string_lossy().split(',') {
                    let part = part.trim();
                    if part.is_empty() || part.split('.').any(|segment| segment.is_empty()) {
                        return Err(Error::usage(format!("--select path '{part}' is not a valid dotted path")));
                    }
                    select.push(part.to_string());
                }
            }
            lexopt::Arg::Long("no-exif") => no_exif = true,
            lexopt::Arg::Long("no-custom") => no_custom = true,
            lexopt::Arg::Long("truncate") => {
                let value = parser.value().map_err(|_| Error::usage("--truncate requires a character count"))?;
                truncate = Some(value.to_string_lossy().trim().parse().map_err(|_| Error::usage("--truncate requires a non-negative integer character count"))?);
            }
            lexopt::Arg::Long("report") => {
                let value = parser.value().map_err(|_| Error::usage("--report requires a path argument"))?;
                report = Some(std::path::PathBuf::from(value));
            }
            lexopt::Arg::Long("json-errors") => {}
            lexopt::Arg::Long("extract-comfyui-workflow") => {
                let value = parser.value().map_err(|_| Error::usage("--extract-comfyui-workflow requires an output path"))?;
                extract_comfyui = Some(std::path::PathBuf::from(value));
            }
            lexopt::Arg::Long("embed-comfyui-workflow") => {
                let value = parser.value().map_err(|_| Error::usage("--embed-comfyui-workflow requires a workflow file path"))?;
                embed_comfyui = Some(std::path::PathBuf::from(value));
            }
            lexopt::Arg::Long("mcp") => mcp = true,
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
    let writing = !sets.is_empty() || wipe || embed_comfyui.is_some();
    if output.is_some() && !writing {
        return Err(Error::usage("--output requires --set or --wipe"));
    }
    if dry_run && !writing {
        return Err(Error::usage("--dry-run requires --set or --wipe"));
    }
    if backup && !writing {
        return Err(Error::usage("--backup requires --set or --wipe"));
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
    let projection = Projection { select, no_exif, no_custom, truncate };
    if projection.active() {
        if writing {
            return Err(Error::usage("--select, --no-exif, --no-custom, and --truncate only apply to reads"));
        }
        if tui {
            return Err(Error::usage("--select, --no-exif, --no-custom, and --truncate cannot be used with --tui"));
        }
        if list_tags {
            return Err(Error::usage("--select, --no-exif, --no-custom, and --truncate cannot be used with --list-tags"));
        }
    }
    if info {
        if writing {
            return Err(Error::usage("--info cannot be used with --set or --wipe"));
        }
        if tui {
            return Err(Error::usage("--info cannot be used with --tui"));
        }
        if list_tags {
            return Err(Error::usage("--info cannot be used with --list-tags"));
        }
        if report.is_some() {
            return Err(Error::usage("--info cannot be used with --report"));
        }
        if projection.active() {
            return Err(Error::usage("--info cannot be combined with --select, --no-exif, --no-custom, or --truncate"));
        }
        if recursive {
            return Err(Error::usage("--info cannot be used with --recursive"));
        }
    }
    if extract_comfyui.is_some() {
        if embed_comfyui.is_some() {
            return Err(Error::usage("--extract-comfyui-workflow and --embed-comfyui-workflow are mutually exclusive"));
        }
        if !sets.is_empty() || wipe {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with --set or --wipe"));
        }
        if output.is_some() || dry_run || diff || backup {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with --output, --dry-run, --diff, or --backup"));
        }
        if recursive {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with --recursive"));
        }
        if report.is_some() {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with --report"));
        }
        if tui || list_tags || info {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with --tui, --list-tags, or --info"));
        }
        if projection.active() {
            return Err(Error::usage("--extract-comfyui-workflow cannot be combined with --select, --no-exif, --no-custom, or --truncate"));
        }
    }
    if embed_comfyui.is_some() {
        if !sets.is_empty() || wipe {
            return Err(Error::usage("--embed-comfyui-workflow cannot be combined with --set or --wipe"));
        }
        if validate {
            return Err(Error::usage("--embed-comfyui-workflow cannot be combined with --validate"));
        }
    }
    if mcp && (file.is_some() || writing || output.is_some() || dry_run || diff || validate || backup || report.is_some() || recursive || tui || info || list_tags || extract_comfyui.is_some() || projection.active()) {
        return Err(Error::usage("--mcp cannot be combined with other arguments"));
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
    if mcp {
        return mcp::serve_mcp();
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
        if writing || output.is_some() || dry_run || recursive || report.is_some() || info {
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
    if stdin_image && embed_comfyui.as_deref().is_some_and(|path| path.as_os_str() == "-") {
        return Err(Error::usage("stdin cannot serve both <file> and --embed-comfyui-workflow at once"));
    }
    if info {
        if stdin_image {
            let bytes = read_input(&file)?;
            return print_info("<stdin>", &bytes);
        }
        if matches!(std::fs::metadata(&file), Ok(kind) if kind.is_dir()) {
            return Err(Error::usage("--info cannot be used with a directory"));
        }
        let bytes = read_input(&file)?;
        return print_info(&file.display().to_string(), &bytes);
    }

    if let Some(out_path) = &extract_comfyui {
        if stdin_image {
            let bytes = read_input(&file)?;
            return extract_comfyui_workflow("<stdin>", &bytes, out_path);
        }
        if matches!(std::fs::metadata(&file), Ok(kind) if kind.is_dir()) {
            return Err(Error::usage("--extract-comfyui-workflow cannot be used with a directory"));
        }
        let bytes = read_input(&file)?;
        return extract_comfyui_workflow(&file.display().to_string(), &bytes, out_path);
    }

    // Resolve `--set` sources (inline, `-`/stdin, `@<path>`/file), then
    // validate every payload once, before any file is read or touched.
    let mut payloads = Vec::with_capacity(sets.len());
    for set in &sets {
        payloads.push(merge::parse_set_payload(&resolve_payload(set)?)?);
    }

    let embed_workflow = match &embed_comfyui {
        Some(source) => Some(resolve_comfyui_workflow(source)?),
        None => None,
    };

    let operation = if validate {
        Operation::Validate(payloads)
    } else if let Some(workflow) = embed_workflow {
        Operation::EmbedComfyuiWorkflow(workflow)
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

    let options = RunOptions { dry_run, diff, backup, projection: &projection, report: report.as_deref() };
    if stdin_image {
        let bytes = read_input(&file)?;
        return run_single_reported("<stdin>", "<stdin>", None, &bytes, operation, output, &options);
    }
    let root = file.as_path();
    if matches!(std::fs::metadata(root), Ok(kind) if kind.is_dir()) {
        if !matches!(output, Output::InPlace) {
            return Err(Error::usage("--output cannot be used with a directory"));
        }
        return run_batch(root, recursive, operation, &options);
    }
    let bytes = read_input(&file)?;
    run_single_reported(&format!("'{}'", file.display()), &file.display().to_string(), Some(root), &bytes, operation, output, &options)
}

/// Options shared by the single-file and batch runners. `report` is only
/// consumed by the reporting wrappers (`run_single_reported` and the batch
/// entry points); the plain runners ignore it.
struct RunOptions<'a> {
    dry_run: bool,
    diff: bool,
    backup: bool,
    projection: &'a Projection,
    report: Option<&'a std::path::Path>,
}

/// Run one file and report `(changed, dropped_unknown_tags)` for `--report`.
fn run_single(display: &str, in_place: Option<&std::path::Path>, bytes: &[u8], operation: Operation, output: Output, options: &RunOptions) -> Result<(bool, usize), Error> {
    let detected = format::detect(bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in {display}: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)")))?;
    match operation {
        Operation::Read => {
            let metadata = meta::read_metadata(bytes, detected)?;
            let mut value = metadata.to_value();
            options.projection.apply(&mut value);
            print_json(&value)?;
            Ok((false, 0))
        }
        Operation::Set(payloads) => {
            let outcome = write::apply_set(bytes, detected, &payloads)?;
            let summary = (outcome.changed, outcome.unknown_tags);
            if options.dry_run || options.diff {
                finish_dry_run(bytes, &outcome, detected, options.diff)?;
            } else {
                finish_write(in_place, output, bytes, outcome, detected, options.backup)?;
            }
            Ok(summary)
        }
        Operation::EmbedComfyuiWorkflow(workflow) => {
            let payloads = comfyui_payloads(detected, &workflow);
            let outcome = write::apply_set(bytes, detected, &payloads)?;
            let summary = (outcome.changed, outcome.unknown_tags);
            if options.dry_run || options.diff {
                finish_dry_run(bytes, &outcome, detected, options.diff)?;
            } else {
                finish_write(in_place, output, bytes, outcome, detected, options.backup)?;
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
            if options.dry_run || options.diff {
                finish_dry_run(bytes, &outcome, detected, options.diff)?;
            } else {
                finish_write(in_place, output, bytes, outcome, detected, options.backup)?;
            }
            Ok(summary)
        }
    }
}

/// Run a single file and, when `--report` was requested, write a
/// one-entry report document describing the outcome (also on failure,
/// best-effort, before the original error propagates).
fn run_single_reported(display: &str, report_path: &str, in_place: Option<&std::path::Path>, bytes: &[u8], operation: Operation, output: Output, options: &RunOptions) -> Result<(), Error> {
    match run_single(display, in_place, bytes, operation, output, options) {
        Ok((changed, unknown_tags)) => {
            if let Some(report) = options.report {
                write_report(report, &[ReportEntry { path: report_path.to_string(), status: "ok", changed, unknown_tags, error: None }])?;
            }
            Ok(())
        }
        Err(err) => {
            if let Some(report) = options.report {
                let _ = write_report(report, &[ReportEntry { path: report_path.to_string(), status: "error", changed: false, unknown_tags: 0, error: Some(err.to_string()) }]);
            }
            Err(err)
        }
    }
}

/// A read-output projection (`--select`, `--no-exif`, `--no-custom`,
/// `--truncate`): filters or shrinks the JSON document a read prints.
/// Applied in order: section removal, path selection, truncation.
struct Projection {
    select: Vec<String>,
    no_exif: bool,
    no_custom: bool,
    truncate: Option<usize>,
}

impl Projection {
    fn active(&self) -> bool {
        !self.select.is_empty() || self.no_exif || self.no_custom || self.truncate.is_some()
    }

    fn apply(&self, value: &mut serde_json::Value) {
        if let serde_json::Value::Object(root) = value {
            if self.no_exif {
                root.remove("exif");
            }
            if self.no_custom {
                root.remove("custom");
            }
        }
        if !self.select.is_empty() {
            let mut picked = serde_json::Map::new();
            for path in &self.select {
                let segments: Vec<&str> = path.split('.').collect();
                if let Some(subtree) = lookup_path(value, &segments) {
                    insert_path(&mut picked, &segments, subtree.clone());
                }
            }
            *value = serde_json::Value::Object(picked);
        }
        if let Some(limit) = self.truncate {
            truncate_strings(value, limit);
        }
    }
}

fn lookup_path<'a>(value: &'a serde_json::Value, segments: &[&str]) -> Option<&'a serde_json::Value> {
    let mut current = value;
    for segment in segments {
        current = current.as_object()?.get(*segment)?;
    }
    Some(current)
}

fn insert_path(root: &mut serde_json::Map<String, serde_json::Value>, segments: &[&str], subtree: serde_json::Value) {
    if segments.len() == 1 {
        root.insert(segments[0].to_string(), subtree);
        return;
    }
    let entry = root.entry(segments[0].to_string()).or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if let serde_json::Value::Object(child) = entry {
        insert_path(child, &segments[1..], subtree);
    }
}

/// Replace every string longer than `limit` characters with its first
/// `limit` characters plus a marker recording the original length.
fn truncate_strings(value: &mut serde_json::Value, limit: usize) {
    match value {
        serde_json::Value::String(text) => {
            let total = text.chars().count();
            if total > limit {
                let prefix: String = text.chars().take(limit).collect();
                *text = format!("{prefix}…[truncated, {total} chars total]");
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|item| truncate_strings(item, limit)),
        serde_json::Value::Object(entries) => entries.values_mut().for_each(|entry| truncate_strings(entry, limit)),
        _ => {}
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
fn finish_write(in_place: Option<&std::path::Path>, output: Output, source: &[u8], outcome: write::WriteOutcome, format: format::ImageFormat, backup: bool) -> Result<(), Error> {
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
            Some(path) => {
                if backup {
                    backup_file(path)?;
                }
                write::write_atomic(path, &outcome.bytes)
            }
        },
        Output::Path(path) => {
            // Only an existing destination has anything worth backing up.
            if backup && path.exists() {
                backup_file(&path)?;
            }
            write::write_atomic(&path, &outcome.bytes)
        }
        Output::Stdout => write::write_stdout(&outcome.bytes),
    }
}

/// Copy `path` to `<path>.bak` before an in-place rewrite (`--backup`).
/// Fails closed: when the copy cannot be made, the write is aborted so a
/// requested backup is never silently skipped.
pub(crate) fn backup_file(path: &std::path::Path) -> Result<(), Error> {
    let mut backup_path = path.as_os_str().to_os_string();
    backup_path.push(".bak");
    let backup_path = std::path::PathBuf::from(backup_path);
    std::fs::copy(path, &backup_path).map_err(|err| Error::runtime(format!("cannot create backup '{}': {err}", backup_path.display())))?;
    Ok(())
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

fn run_batch(dir: &std::path::Path, recursive: bool, operation: Operation, options: &RunOptions) -> Result<(), Error> {
    let entries = batch::collect(dir, recursive);
    match operation {
        Operation::Read => batch_read(&entries, options),
        Operation::Validate(payloads) => batch_validate(&entries, &payloads, options),
        Operation::Set(payloads) => {
            let op = BatchOp::Set(&payloads);
            if options.dry_run || options.diff { batch_dry_run(&entries, &op, options) } else { batch_write(&entries, &op, options) }
        }
        Operation::Wipe => {
            let op = BatchOp::Wipe;
            if options.dry_run || options.diff { batch_dry_run(&entries, &op, options) } else { batch_write(&entries, &op, options) }
        }
        Operation::EmbedComfyuiWorkflow(workflow) => {
            let op = BatchOp::EmbedComfyuiWorkflow(&workflow);
            if options.dry_run || options.diff { batch_dry_run(&entries, &op, options) } else { batch_write(&entries, &op, options) }
        }
    }
}

/// A batch read prints the aggregated `{ "<path>": <metadata> }` object to
/// stdout. Per-file failures go to stderr without stopping the batch; stdout
/// stays pure JSON. Any failure means exit `1` once the batch completes.
fn batch_read(entries: &[batch::Entry], options: &RunOptions) -> Result<(), Error> {
    let report = options.report;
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
                    Ok(mut value) => {
                        options.projection.apply(&mut value);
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
fn batch_validate(entries: &[batch::Entry], payloads: &[merge::SetPayload], options: &RunOptions) -> Result<(), Error> {
    let report = options.report;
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
                    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)"))?;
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

fn batch_dry_run(entries: &[batch::Entry], op: &BatchOp, options: &RunOptions) -> Result<(), Error> {
    let report = options.report;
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
                match dry_run_batch_file(path, op, options.diff) {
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
fn batch_write(entries: &[batch::Entry], op: &BatchOp, options: &RunOptions) -> Result<(), Error> {
    let report = options.report;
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
                match apply_batch_write(path, op, options.backup) {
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

/// Print the `--info` document: file facts (format, size, dimensions from
/// the header) plus metadata presence counts, without dumping the tags.
fn print_info(path: &str, bytes: &[u8]) -> Result<(), Error> {
    print_json(&info_value(path, bytes)?)
}

/// Build the `--info` document for one image (also served by the MCP server).
pub(crate) fn info_value(path: &str, bytes: &[u8]) -> Result<serde_json::Value, Error> {
    let detected = format::detect(bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in '{path}': expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)")))?;
    let metadata = meta::read_metadata(bytes, detected)?;
    let animated = detected == format::ImageFormat::Png && png::parse(bytes).is_ok_and(|chunks| png::is_animated(&chunks));
    let dimensions = format::dimensions(bytes, detected);
    let custom_key_count = metadata.custom.as_ref().map_or(0, |custom| custom.len());
    Ok(serde_json::json!({
        "path": path,
        "format": detected.name(),
        "size_bytes": bytes.len(),
        "width": dimensions.map(|(width, _)| width),
        "height": dimensions.map(|(_, height)| height),
        "animated": animated,
        "has_exif": metadata.has_exif,
        "exif_tag_count": metadata.exif.len(),
        "has_custom": custom_key_count > 0,
        "custom_key_count": custom_key_count,
        "unknown_tag_count": metadata.unknown_tags,
    }))
}

fn read_batch_file(path: &std::path::Path) -> Result<serde_json::Value, Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)"))?;
    Ok(meta::read_metadata(&bytes, detected)?.to_value())
}

fn dry_run_batch_file(path: &std::path::Path, op: &BatchOp, diff: bool) -> Result<(serde_json::Value, bool, usize), Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)"))?;
    let outcome = match op {
        BatchOp::Set(payloads) => write::apply_set(&bytes, detected, payloads)?,
        BatchOp::Wipe => write::apply_wipe(&bytes, detected)?,
        BatchOp::EmbedComfyuiWorkflow(workflow) => {
            let payloads = comfyui_payloads(detected, workflow);
            write::apply_set(&bytes, detected, &payloads)?
        }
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

fn apply_batch_write(path: &std::path::Path, op: &BatchOp, backup: bool) -> Result<(bool, usize), Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file: {err}")))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime("unsupported image format: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)"))?;
    let outcome = match op {
        BatchOp::Set(payloads) => write::apply_set(&bytes, detected, payloads)?,
        BatchOp::Wipe => write::apply_wipe(&bytes, detected)?,
        BatchOp::EmbedComfyuiWorkflow(workflow) => {
            let payloads = comfyui_payloads(detected, workflow);
            write::apply_set(&bytes, detected, &payloads)?
        }
    };
    if !outcome.changed {
        return Ok((false, 0));
    }
    let summary = (outcome.changed, outcome.unknown_tags);
    write::verify(&bytes, &outcome.bytes, detected)?;
    if backup {
        backup_file(path)?;
    }
    write::write_atomic(path, &outcome.bytes)?;
    Ok(summary)
}

/// The `--set`-shaped payloads embedding a ComfyUI workflow document:
/// `custom.PngText.workflow` on PNG (where ComfyUI stores it natively),
/// `custom.UserComment.workflow` on the EXIF-carried formats. Two payloads:
/// the first deletes any previous workflow (deep-merge would otherwise keep
/// stale keys from the old document), the second installs the new one.
fn comfyui_payloads(format: format::ImageFormat, workflow: &serde_json::Value) -> [merge::SetPayload; 2] {
    let section = if format == format::ImageFormat::Png { "PngText" } else { "UserComment" };
    let mut clear_inner = serde_json::Map::new();
    clear_inner.insert("workflow".to_string(), serde_json::Value::Null);
    let mut clear_custom = serde_json::Map::new();
    clear_custom.insert(section.to_string(), serde_json::Value::Object(clear_inner));
    let mut inner = serde_json::Map::new();
    inner.insert("workflow".to_string(), workflow.clone());
    let mut custom = serde_json::Map::new();
    custom.insert(section.to_string(), serde_json::Value::Object(inner));
    [merge::SetPayload { exif: None, custom: Some(merge::SetSection::Merge(clear_custom)) }, merge::SetPayload { exif: None, custom: Some(merge::SetSection::Merge(custom)) }]
}

/// Read and parse a ComfyUI workflow JSON document (`-` reads stdin). The
/// document must be a JSON object, as exported by ComfyUI.
fn resolve_comfyui_workflow(source: &std::path::Path) -> Result<serde_json::Value, Error> {
    let text = if source.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).map_err(|err| Error::runtime(format!("cannot read ComfyUI workflow from stdin: {err}")))?;
        text
    } else {
        std::fs::read_to_string(source).map_err(|err| Error::runtime(format!("cannot read ComfyUI workflow file '{}': {err}", source.display())))?
    };
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|err| Error::runtime(format!("invalid ComfyUI workflow JSON in '{}': {err}", source.display())))?;
    if !value.is_object() {
        return Err(Error::runtime(format!("invalid ComfyUI workflow in '{}': expected a JSON object", source.display())));
    }
    Ok(value)
}

/// Extract the embedded ComfyUI workflow (`custom.PngText.workflow` on PNG,
/// `custom.UserComment.workflow` elsewhere) as pretty JSON to `out`
/// (`-` writes to stdout).
fn extract_comfyui_workflow(display: &str, bytes: &[u8], out: &std::path::Path) -> Result<(), Error> {
    let detected = format::detect(bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in {display}: expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)")))?;
    let metadata = meta::read_metadata(bytes, detected)?;
    let workflow = metadata.custom.as_ref().and_then(|custom| custom.get("PngText").and_then(|png_text| png_text.get("workflow"))).or_else(|| metadata.custom.as_ref().and_then(|custom| custom.get("UserComment")).and_then(|user_comment| user_comment.get("workflow"))).ok_or_else(|| Error::runtime(format!("no ComfyUI workflow found in {display}")))?;
    let mut text = serde_json::to_string_pretty(workflow).map_err(|err| Error::runtime(format!("cannot encode ComfyUI workflow as JSON: {err}")))?;
    text.push('\n');
    if out.as_os_str() == "-" { write::write_stdout(text.as_bytes()) } else { std::fs::write(out, text).map_err(|err| Error::runtime(format!("cannot write ComfyUI workflow to '{}': {err}", out.display()))) }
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
        "ime {} — read, write, and wipe metadata in PNG, JPEG, and WebP files.\n\nUsage:\n  ime <file>                          Print all metadata as JSON to stdout (use - for stdin)\n  ime <file> --info                   Print file facts (format, size, dimensions, tag counts)\n  ime <dir> [--recursive]             Print {{\"<path>\": <metadata>}} for every image in the directory\n  ime <file|dir> --set <JSON>         Merge a JSON object into the metadata (repeatable)\n  ime <file|dir> --wipe               Remove all metadata\n  ime <file|dir> --set <JSON> --dry-run  Print the would-be result without writing anything\n  ime <file> --set <JSON> -o <path>   Write the result to <path> instead (use - for stdout)\n  ime <file> --extract-comfyui-workflow <path>  Extract the embedded ComfyUI workflow as JSON (- for stdout)\n  ime <file> --embed-comfyui-workflow <path>    Embed a ComfyUI workflow JSON file (- reads stdin)\n  ime [--tui] [<path>]                Open the interactive TUI (default directory: current)\n  ime --help                          Print this help and exit\n  ime --version                       Print the version number and exit\n\n<JSON> is inline JSON5, - (read the payload from stdin), or @<path> (read it from a file).\n--set and --wipe are mutually exclusive; --output works on a single file only.\nWith stdin input and no --output, write results go to stdout.\n--power skips TUI confirmations; --watch live-refreshes the TUI file list.\n--expand (-x) shows object keys / array items inline in the metadata panel.\nReads accept --select <path,...> (dotted paths to keep), --no-exif, --no-custom,\nand --truncate <chars> (cut long strings) to shrink the printed JSON.\n--backup copies each rewritten file to <file>.bak before --set/--wipe writes it.\n",
        env!("CARGO_PKG_VERSION")
    );
    write::write_stdout(text.as_bytes())
}
