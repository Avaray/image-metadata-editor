# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [2.3.3] - 2026-12-19

### Fixed
- **Python module minimum version**: wheels were built as `abi3-py311` with `requires-python >= 3.11`, so the package did not install on Python 3.10 (which ComfyUI still supports). Wheels are now `abi3-py310` with `requires-python >= 3.10`; the same wheel still installs on Python 3.11+.

## [2.3.2] - 2026-12-19

### Fixed
- **Python module CI**: module wheel uploads looked for wheels in the workspace-root `dist/`, but maturin wrote them to `python-module/dist/` (its working directory), so no artifacts were uploaded and the publish step found an empty `dist/`; the upload path now points at `python-module/dist/*.whl`.

## [2.3.1] - 2026-12-19

### Fixed
- **Python module CI**: the module wheel builds in the release workflow failed on every platform because the job never checked out the sources (`cwd …/python-module does not exist`); the build job now checks out the repository like the binary wheel job.

## [2.3.0] - 2026-12-19

### Added
- **Python module**: the library is now also published to PyPI as [`image-metadata-editor-py`](https://pypi.org/project/image-metadata-editor-py/) (import name `ime`, Python ≥ 3.11), exposing `read_metadata`, `info`, `set_metadata`, and `wipe_metadata` functions that return dicts and raise `ValueError`/`RuntimeError` instead of exiting.

## [2.2.0] - 2026-12-19

### Added
- **MCP server mode**: `ime --mcp` serves `ime_read_metadata`, `ime_info`, `ime_set_metadata`, and `ime_wipe_metadata` tools over the Model Context Protocol (stdio JSON-RPC) for AI agents, with JSON Schema inputs.
- **ComfyUI workflow flags**: `--extract-comfyui-workflow <path>` writes the embedded ComfyUI workflow (`PngText.workflow` on PNG, `UserComment.workflow` elsewhere) as JSON; `--embed-comfyui-workflow <path>` embeds a workflow document, replacing any previously embedded one as a whole.
- **TIFF reading**: TIFF files (including DNG) are now recognized by magic bytes and their metadata can be read, with dimensions from IFD0. TIFF stays read-only — `--set` and `--wipe` refuse it with a clear error.

### Fixed
- **APNG-safe wipe**: `--wipe` no longer drops the `acTL`/`fcTL`/`fdAT` animation chunks, which silently turned animated PNGs into static images. `--info` now reports `animated`, and post-write verification covers `fdAT` frame data, so a rewrite that would lose animation frames fails cleanly instead.

## [2.1.3] - 2026-12-19

### Fixed
- **Stack overflow on deeply nested JSON**: a `--set` payload or a stored metadata string nesting objects/arrays deeper than 128 levels crashed the process with a stack overflow (the recursive JSON5 parser has no depth limit of its own). Payloads past the cap are now rejected with a runtime error, and stored strings past the cap are returned unembedded instead of recursing into an abort.
- **Compressed text chunk zip bombs**: PNG `zTXt`/`iTXt` and raw-profile chunks were inflated without bound — a 389 KB file could expand to 400 MB and stall the read for tens of seconds. Decompression is now capped at 32 MiB per chunk; chunks past the cap are treated as undecodable and skipped, like corrupt ones.
- **File permissions on rewrite**: the atomic in-place rewrite swapped in a fresh temp file with umask-based permissions, so a `0600` file came back world-readable. The destination's permissions are now carried over to the temp file before the rename.
- **PyPI provenance**: wheels are again published with attestations, directly from the release workflow. (2.1.2 was published without provenance while the reusable-workflow attestation mismatch — token publisher vs. signer workflow — was worked around; the publish job now runs inline in `release.yml` so both sides agree.)

## [2.1.2] - 2026-12-19

### Fixed
- **PyPI wheel glibc compatibility**: the Linux wheel is now built against `manylinux_2_28` (previously `manylinux_2_39`), so it installs on older distributions (e.g. Ubuntu 22.04). A Linux `aarch64` wheel is published as well.

## [2.1.1] - 2026-12-19

### Fixed
- **PNG `--wipe` transparency**: `--wipe` no longer drops the `tRNS` chunk. For palette (and grayscale/truecolor) PNGs, transparency is stored in `tRNS` rather than in the pixels, so removing it turned transparent pixels opaque. `tRNS` is now kept like the critical chunks (#1).

## [2.1.0] - 2026-12-17

### Added
- **PNG `UserComment` support**: PNG files carrying an EXIF `UserComment` tag (e.g. produced by a format converter) now expose it as `custom.UserComment`, like JPEG/WebP, and the payload is preserved across unrelated EXIF edits instead of being silently dropped by the encoder.
- **Non-UTF-8 path support**: file arguments, `--output`, and `--set @file` now keep the raw filename bytes instead of lossy UTF-8 replacement characters.
- **Unknown-tag warnings**: writes that rewrite EXIF now warn when EXIF tags the encoder does not recognize are dropped (stderr for the CLI, status line in the TUI).
- **TUI power mode completion**: `--power` now also saves every valid edit immediately, in addition to skipping confirmations and auto-saving on quit.
- **Agent-friendly CLI**: `--json-errors` prints every failure (including usage errors while parsing) as a JSON envelope (`error`, `kind`, `exit_code`) on stderr.
- **Run reports**: `--report <path>` writes a JSON outcome document (totals plus per-file status, changed flag, unknown-tag count, and error) for single-file and batch runs.
- **Change preview trio**: `--diff` prints only the keys a `--set`/`--wipe` would change as `from`/`to` pairs; `--validate` checks a `--set` payload without writing and reports per-tag diagnostics as JSON (exit `1` when invalid); `--list-tags` prints the catalog of writable EXIF tags with their accepted value types.
- **Smaller reads**: `--select <path,...>`, `--no-exif`, `--no-custom`, and `--truncate <chars>` shrink read output to the listed dotted paths, the wanted sections, or capped string lengths for context-limited callers.
- **File facts**: `--info` prints format, size, header dimensions (PNG/WebP/JPEG headers, `null` when absent), and metadata tag counts as JSON without dumping the tags themselves.
- **Write backups**: `--backup` copies each file about to be rewritten to `<file>.bak` before `--set`/`--wipe` writes it (including batch runs and overwritten `--output` destinations); `--dry-run`/`--diff` and no-op writes create no backup.

### Changed
- **Release pipeline reliability**: releases are now assembled as unpublished drafts and go public only once every platform binary is attached; a scheduled watchdog re-runs just the failed builds when a builder never starts (e.g. during macOS runner shortages), spaced at least 3 hours apart and capped at 6 attempts. A draft superseded by a newer version is discarded instead of published, so an older version can never take over the npm `latest` tag.

### Fixed
- **JPEG XMP handling**: files whose first `APP1` segment is an XMP packet now read and write correctly instead of failing, and XMP segments survive `--set` operations.
- **Symlinked destinations**: in-place writes, `--output`, and batch writes through a symlink now modify the target file and preserve the link itself.
- **TUI reliability**: failed preview loads no longer leave the previous file active for save/wipe (and their error is no longer masked by the placeholder); file search jumps respect unsaved changes; deleting an embedded JSON document removes its key instead of writing literal `null` text; clipboard copies retain the selection and no longer print arboard warnings onto the screen; overlay dialogs follow the panel frame spacing rules (spaced titles, content inset from the borders); the Right arrow on the `..` entry is now a no-op (Enter still goes up).
- **Rational validation**: out-of-range unsigned rational components are now rejected instead of silently wrapping to a different value.
- **Windows atomic writes**: the write path now relies on `std::fs::rename` replacing the destination on Windows too, closing a window where a failed rename could lose the original file entirely.

## [2.0.0] - 2026-10-05

### Added
- **Interactive Terminal User Interface (TUI)** for visual metadata browsing and editing (`--tui` flag or running `ime` with no arguments).
  - Dual-panel layout (Files and Metadata) with fast keyword search (`/`).
  - Native editors for deep JSON structures, multiline strings, and standard values.
  - In-memory explicit save model (`Ctrl+S`) allowing safe, atomic modifications before committing to disk.
  - `--expand` / `-x` flag for inline branch previews (showing object keys and array previews without drilling in).
  - Fast background file scanning using extension-sniffing for instant rendering, followed by magic-byte resolution.
  - Smart history path tracking: `Ctrl+Left` to instantly jump back to root, and `Ctrl+Right` to re-trace the deep path you came from.
- **Batch Processing & Directory Scanning**: Stage-3 architecture enabling `--set` and `--wipe` operations across entire directories (with `--recursive` support).
- **Dry Run Mode**: Added `--dry-run` to preview the resulting metadata JSON of `--set` and `--wipe` actions without writing changes to disk.
- **Native Custom Metadata Storage**: Replaced the previous monolithic `ime:custom` block with transparent mapping to native image storage. Custom metadata now natively writes to `zTXt`/`iTXt` chunks (PNG) and standard markers (JPEG/WebP).
- **JSON5 Fallback**: Embedded JSON strings (such as ComfyUI `workflow` payloads) containing non-standard tokens like `NaN` are now parsed seamlessly.

### Changed
- Total internal repository restructure and refactor transitioning from v1 to v2.
- Updated documentation and README to reflect the TUI and extended batch capabilities.
- Removed arbitrary extensions blocking; format detection relies purely on binary magic signatures (preventing mismatched file extensions from breaking edits).

## [1.6.0] - 2026-09-30

_Changes prior to 2.0.0 are excluded from this log._
