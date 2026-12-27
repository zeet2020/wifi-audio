#!/bin/sh
# Builds both packages for PC, 64-bit Raspberry Pi and 32-bit Raspberry Pi (from the very first on).
# Needs: rustup targets below, cargo-deb, zig and cargo-zigbuild.
set -e
cd "$(dirname "$0")"
for cpu in x86_64:musl:gnu aarch64:musl:gnu arm:musleabihf:gnueabihf; do
    IFS=: read -r cpu static dynamic <<END
$cpu
END
    cargo build -q --release --bin wifi-audio-receiver --target "$cpu-unknown-linux-$static"
    cargo deb -q --no-build --no-strip --variant headless --target "$cpu-unknown-linux-$static" -o target/debs/
    cargo zigbuild -q --release --target "$cpu-unknown-linux-$dynamic.2.31"
    cargo deb -q --no-build --no-strip --target "$cpu-unknown-linux-$dynamic" -o target/debs/
done
ls -l target/debs
