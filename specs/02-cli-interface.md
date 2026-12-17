# CLI Interface Specification

- Running the application with no arguments (`ime`) automatically launches the interactive TUI mode in the current directory.
- Running `ime <file>` prints all extracted metadata as JSON to stdout. See `06-data-schemas.md` for the exact shape.
- Running `ime <file> [OPTIONS]` allows querying or modifying a single file.
- `<file>` may be `-` to read the image from stdin instead of a path. Only valid in single-file mode (not a directory, not with `--recursive`).
- `--set <JSON>` / `-s`: Merges a JSON object into the file's metadata. Repeatable (each occurrence is merged in order, left to right). Default behavior is a **merge**: keys present in the input overwrite the corresponding existing value; anything not mentioned in the input is left untouched. See `03-business-logic.md` for full merge semantics and `06-data-schemas.md` for the JSON shape (`exif` / `custom` sections). The `<JSON>` value accepts three forms:
  - an inline string, in lenient JSON5-style syntax (unquoted keys, single quotes, trailing commas);
  - `-`, meaning read the entire payload from stdin (JSON5-style syntax also accepted). At most one `--set -` may appear per invocation, and it's a usage error if `<file>` is also `-` (stdin can't serve both at once).
  - `@<path>`, meaning read the entire payload from the named file (JSON5-style syntax also accepted).
- `--wipe` / `-w`: Removes all metadata possible from the file, in-place by default. See `03-business-logic.md` for exactly what counts as "possible to remove".
- `--dry-run`: Valid together with `--set` and/or `--wipe`. Computes the result in memory and prints the resulting metadata (same JSON shape as a normal read) to stdout, without writing anything to disk. Works in both single-file and directory/`--recursive` mode.
- `--diff`: Valid together with `--set` and/or `--wipe`; mutually exclusive with `--output`. Computes the result in memory like `--dry-run`, but prints only the keys whose values change, each as a `{"from": …, "to": …}` pair (`null` for an added or removed value), plus a top-level `"changed"` flag. Nothing is written to disk. Works in both single-file and directory/`--recursive` mode.
- `--validate`: Valid only together with `--set` (not with `--wipe`, `--output`, `--dry-run`, or `--diff`). Checks the payload against the file's format without writing anything, and prints `{"valid": <bool>, "diagnostics": [{"tag": <name|null>, "message": <text>}]}` to stdout — one diagnostic per offending tag (unknown tag name, wrong value type, out-of-range value). Exits `1` when the payload is invalid, `0` when valid. Works in both single-file and directory/`--recursive` mode.
- `--output <path>` / `-o`: Valid together with `--set` and/or `--wipe` on a **single file** only (not with directories or `--recursive`). Writes the result to `<path>` instead of modifying the original in-place; the original file is left untouched. If `<path>` already exists, it is overwritten, silently, without confirmation (same behavior as `cp`). `<path>` may be `-` to write the resulting image bytes to stdout instead of a file. The output format always matches the input format (no conversion); a mismatched output extension is allowed but not recommended.
- `--backup`: Requires `--set` or `--wipe`. Before a file is rewritten in place, the original bytes are copied to `<file>.bak` (an existing file is overwritten). With `--output`, the file backed up is the destination, and only when it already exists. If the copy fails, the write is aborted (fail closed). No-op writes (nothing changed), `--dry-run`, and `--diff` create no backup. Works in both single-file and directory/`--recursive` mode (one `.bak` per rewritten file).
- `--recursive` / `-r`: Recursively processes subdirectories when a directory is provided. Follows symbolic links by default; a symlink loop is reported as a per-file error, not a hang (see `03-business-logic.md`). `--output` (a single destination, including its `-`/stdout form) and `<file> = -` are both inherently single-file, so neither is compatible with `--recursive`. `--set -` and `--set @<path>` work fine with `--recursive`: the same payload is merged into every matched file.
- `--report <path>`: Writes a JSON outcome document to `<path>` (a file path; `-` is a usage error) for single-file and batch runs: `{"version": 1, "total": …, "succeeded": …, "failed": …, "results": [{"path", "status", "changed", "unknown_tags", "error"}]}`. On failure the entry records the error and the report is still written (best-effort) before the original error propagates. Cannot be combined with `--tui` or `--info`.
- `--json-errors`: Prints every error — including usage errors detected while parsing — to stderr as a JSON envelope `{"error": …, "kind": "usage"|"runtime", "exit_code": …}` instead of the usual `ime: …` text line. Detected by an argv scan, so it applies even when parsing itself fails.
- `--tui` / `-t`: Opens the Interactive Terminal UI (TUI) for the given path.
- `--power` / `-p`: TUI power mode; skips confirmations and auto-saves on quit.
- `--watch`: TUI-only; live-updates the file tree as files change in the currently displayed directory. No short flag (`-w` is already `--wipe`). Meaningless outside TUI mode; ignored (or a usage error — pick one and be consistent) if given without `--tui`/`-t` or the argument-less default TUI launch. See `04-tui-spec.md` for exact behavior and safety guarantees.
- `--info`: Single file (or `-` stdin) only. Prints a file-facts summary instead of the metadata: `{"path", "format", "size_bytes", "width", "height", "has_exif", "exif_tag_count", "has_custom", "custom_key_count", "unknown_tag_count"}`. Dimensions come from the format header (PNG `IHDR`, JPEG start-of-frame, WebP `VP8X`/`VP8L`/`VP8`) and are `null` when the header carries none. Incompatible with `--set`/`--wipe`, `--tui`, `--list-tags`, `--report`, the read projections below, and `--recursive`; a directory argument is a usage error, as is `--info` with no file.
- Read projections (`--select`, `--no-exif`, `--no-custom`, `--truncate`): read-only modifiers that shrink the JSON a read prints. `--no-exif` / `--no-custom` drop the whole `exif`/`custom` section. `--select <path,...>` keeps only the listed dotted paths (e.g. `exif.Make`, `custom.PngText.workflow`); missing paths are omitted, and an empty selection prints `{}`. `--truncate <chars>` replaces every string longer than the limit with its first chars plus a `…[truncated, N chars total]` marker. Applied in order: section removal, selection, truncation. Usage error when combined with `--set`/`--wipe`, `--tui`, `--list-tags`, or `--info`. Works in both single-file and directory read modes.
- `--list-tags`: Prints `{"tags": […]}` — the catalog of EXIF tags the encoder can write, each with its accepted value types — for building valid `--set` payloads. Takes no `<file>` argument; incompatible with `--tui`, `--info`, and the read projections.
- `--version` / `-v`: Prints the semver version number and exits.
- `--help` / `-h`: Prints help and exits.

There is no key-path / dot-notation addressing for writes (no `--key`, no `--delete`): all writes go through `--set` with a JSON object (deleting a key is done by setting it to `null` — see `03-business-logic.md`). Reads return the full metadata object unless a read projection (`--select` etc.) is given.

Format detection (PNG vs. JPEG vs. WebP vs. unsupported) is always done by magic bytes, never by file extension. See `03-business-logic.md`.

## Examples

Strip only GPS data, keep everything else:
```
ime photo.jpg --set '{"exif":{"GPSLatitude":null,"GPSLongitude":null,"GPSLatitudeRef":null,"GPSLongitudeRef":null}}'
```

Tag an image piped in from `curl`, without touching disk for the input, using a JSON file for the payload (since stdin is already used for the image):
```
curl -s https://example.com/photo.jpg | ime - --set @tags.json > tagged.jpg
```

# Exit Codes
- Exit code `0` indicates success.
- Exit code `1` indicates a runtime error (I/O error, unsupported/undetected format, corrupt file, invalid `--set` JSON, unknown EXIF tag name in the `exif` section, post-write verification failure, or a failed `--validate` check).
- Exit code `2` indicates a usage error (bad flags, missing file argument, incompatible flag combination such as `--output` with `--recursive`, or both `<file>` and `--set` set to `-` at once).
