#!/bin/sh
# Cross-compile from Linux with a self-built standard library. On Windows, plain
# `cargo build --release` is all you need.
RUSTC_BOOTSTRAP=1 cargo build --release -Zbuild-std=std,panic_abort --target x86_64-pc-windows-gnu "$@"
