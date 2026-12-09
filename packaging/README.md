# Arch packaging

This directory contains the Arch Linux PKGBUILD for the downstream
[XWayland Satellite](https://github.com/joaobzrr/xwayland-satellite) fork.

## Versioning

| Item | Value |
|---|---|
| Source tag | `v0.8.3-downstream.1` |
| Package name | `xwayland-satellite-patched` |
| Package version | `0.8.3.1-1` |
| Upstream executable version | `0.8.3` |

The source tag is based on upstream `0.8.3` with downstream window-metadata
fixes. The package version uses a fourth component (`0.8.3.1`) so it sorts
newer than the official `xwayland-satellite 0.8.3-1` package.

The executable reports `0.8.3` because it is built from a source archive
without Git metadata; the upstream version function falls back to
`CARGO_PKG_VERSION`. The package version and executable version are therefore
intentionally different.

## Dependencies

Runtime dependencies:

| Dependency | Purpose |
|---|---|
| `glibc` | C library, `libm`, and the ELF interpreter |
| `libgcc` | `libgcc_s` runtime |
| `libxcb` | Direct XCB library |
| `xcb-util-cursor` | XCB cursor support |
| `xorg-xwayland` | The `Xwayland` server executable |

Build dependencies:

| Dependency | Purpose |
|---|---|
| `cargo` | Rust build orchestration and dependency fetch |
| `clang` | bindgen/clang-sys native build path |
| `pkgconf` | Native XCB dependency discovery |

## Build procedure

Build in a clean chroot using Arch's official devtools:

```bash
sudo pacman -S devtools
cd packaging/arch
extra-x86_64-build
```

This fetches the pinned source, verifies its checksum, resolves the declared
dependencies inside the chroot, and builds the package offline. The output
includes the main package and, under the standard makepkg debug configuration,
a separate optional debug package.

## Installation

Install the generated package with pacman:

```bash
sudo pacman -U xwayland-satellite-patched-0.8.3.1-1-x86_64.pkg.tar.zst
```

The custom package conflicts with the official `xwayland-satellite` package.
Pacman will ask you to resolve that conflict before installation. Do not install
both packages simultaneously.

## Source integrity

The PKGBUILD fetches a pinned GitHub source tag and verifies the archive with a
SHA-256 checksum.

To update the source:

1. Update the tag in `source=`.
2. Download the new archive.
3. Compute its SHA-256 with `sha256sum`.
4. Replace the value in `sha256sums=`.
5. Validate the updated recipe with a clean-chroot build.

## Debug artifacts

The optional debug package contains detached symbols and source references for
diagnosing crashes. It is useful during development and troubleshooting but is
not required at runtime.

## Maintenance

- Do not commit generated package archives, debug archives, source tarballs, or
  makepkg build directories.
- Keep build logs and temporary build directories outside the repository.
- Validate PKGBUILD changes with a clean-chroot build.
- AUR publication is a separate decision and is not currently supported by this
  documentation.
