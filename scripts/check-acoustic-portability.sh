#!/usr/bin/env bash
# Compile the portable acoustic libraries on Linux without linking native hosts.
# Install the two target standard libraries with rustup target add first.
set -euo pipefail
cd "$(dirname "$0")/.."
windows=x86_64-pc-windows-gnu
mac=aarch64-apple-darwin

cargo check --locked --lib --target "$windows" --target "$mac" \
    -p wingfret-acoustic-def -p wingfret-acoustic-core \
    -p wingfret-acoustic-models -p wingfret-acoustic-perform

# A Unix import must compile on macOS and fail specifically on Windows.
# Both positive builds above must succeed even if this probe fails as expected.
probe() {
    rustc --edition 2024 --target "$1" --crate-type lib --emit metadata -o - - >/dev/null <<'RS'
pub use std::os::unix::ffi::OsStrExt;
RS
}
probe "$mac"
if diagnostic=$(probe "$windows" 2>&1); then
    echo "Windows unexpectedly accepted a Unix-only import" >&2
    exit 1
fi
if ! grep -Eq 'error\[E043[23]\]' <<<"$diagnostic" || ! grep -q 'unix' <<<"$diagnostic"; then
    echo "$diagnostic" >&2
    exit 1
fi
echo "Windows rejected the Unix-only import as expected"
