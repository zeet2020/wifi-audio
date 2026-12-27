#!/bin/sh
# Rewrites THIRD-PARTY.txt, the notices that go into every package. Run it after changing dependencies.
# Fails when a library has a licence that is not in the accepted list below.
# Needs: cargo-about.
set -e
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cat > "$tmp/about.toml" <<'END'
accepted = ["MIT", "Apache-2.0", "BSD-3-Clause", "Unicode-3.0", "Unlicense"]
ignore-build-dependencies = true
ignore-dev-dependencies = true
END
cat > "$tmp/about.hbs" <<'END'
{{#each licenses}}
--------------------------------------------------------------------------------
{{#each used_by}}{{{crate.name}}} {{{crate.version}}}  {{{crate.repository}}}
{{/each}}
{{{text}}}

{{/each}}
END

section() { printf '\n%s\n%s\n%s\n\n' "$line" "$1" "$line"; }
line="================================================================================"
{
    echo "WiFi Audio contains the software below. Its own licence is in the file LICENSE."
    while read -r folder target title; do
        section "$title"
        cargo about generate --offline --locked --fail -c "$tmp/about.toml" --target "$target" \
            -m "$folder/Cargo.toml" "$tmp/about.hbs" 2> "$tmp/log" || { cat "$tmp/log" >&2; exit 1; }
    done <<'END'
android-wifi-audio-receiver/rust aarch64-linux-android Android receiver
linux-wifi-audio-receiver x86_64-unknown-linux-gnu Linux receiver
wifi-audio-driver x86_64-unknown-linux-gnu Linux sender
END
    section "All of them: the Rust standard library. Linux receiver without a window: musl"
    echo "Copyright (c) The Rust Project Developers, https://thanks.rust-lang.org"
    echo "Copyright (c) 2005-2020 Rich Felker, et al."
    sed '1,/^Copyright/d' LICENSE
} > "$tmp/out"
# A few libraries come without a licence file, so cargo-about uses the blank form.
sed 's/<year> <copyright holders>/the authors of the software named above/' "$tmp/out" > THIRD-PARTY.txt
