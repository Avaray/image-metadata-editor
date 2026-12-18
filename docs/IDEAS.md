# Ideas

Proposals that are not implemented yet, kept here for later consideration.

## Embedded executable icon (Windows only)

**Status:** proposal, not implemented.

Give the Windows binary its own icon so it is recognizable in Explorer,
shortcuts, Alt-Tab, and Task Manager instead of showing the generic
executable icon. The other platforms cannot carry an icon on a bare CLI
binary:

- **Windows** — works by embedding an `.ico` file as an `RT_ICON` resource
  at build time. A small `build.rs` guarded by `cfg(windows)` plus a
  build-only dependency (`embed-resource` or `winres`) compiles the icon
  resource with the Windows RC compiler. Linux and macOS builds are
  untouched, and there is no runtime cost.
- **macOS** — a bare executable has no icon; Finder shows a generic one.
  A real icon would require shipping an `.app` bundle (or `.dmg`) with
  `Info.plist` and an `.icns` file instead of a raw binary. That changes
  the distribution format, which is a poor fit for a CLI tool.
- **Linux** — file managers do not read icons from ELF binaries. An icon
  would only work via a `.desktop` entry in a packaged install
  (deb/rpm/Flatpak), outside the current bare-binary distribution model.

### Size impact

Measured from the v2.0.0 release assets (2026-12-17): the Windows binary
is 1,773,568 bytes (~1.69 MiB), macOS arm64 1,649,488 bytes, Linux amd64
2,228,128 bytes. A full `.ico` (16–256 px, PNG-compressed entries) is
roughly 40–100 KB depending on the artwork, i.e. about +2–6% on the
Windows binary; a minimal set (16/32/48 px) is ~10 KB, under +1%.

### Open questions

- Source artwork: who designs the icon, and from what source image?
- Minimal icon set (16/32/48) or the full ladder up to 256 px?
- Confirm on the first Windows CI build that the RC compiler path works
  with the `embed-resource`/`winres` choice.
