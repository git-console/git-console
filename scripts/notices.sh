#!/bin/sh
# Write THIRD-PARTY-NOTICES.md with cargo-about, from about.hbs,
# about.toml and Cargo.lock (ADR 0042). dist puts the file into every
# release archive. With --check, write nothing and fail when the
# committed file differs (the Notices workflow).
set -eu

version=0.9.3
cd "$(dirname "$0")/.."

found=$(cargo about --version 2>/dev/null || true)
if [ "$found" != "cargo-about $version" ]; then
    echo "error: this needs cargo-about $version (found: ${found:-none})." >&2
    echo "Install it: cargo install --locked cargo-about@$version --features cli" >&2
    exit 1
fi

raw=$(mktemp)
out=$(mktemp)
log=$(mktemp)
trap 'rm -f "$raw" "$out" "$log"' EXIT

if ! cargo about generate --locked --fail --workspace -o "$raw" about.hbs 2>"$log"; then
    cat "$log" >&2
    exit 1
fi
# A clarified file whose text changed gives only a warning, and the
# licence's standard text then replaces the crate's own (about.toml).
if grep -q -E 'WARN|ERROR' "$log"; then
    cat "$log" >&2
    echo "error: cargo-about warned. Fix about.toml, then run this again." >&2
    exit 1
fi
# Some crates' licence files have CRLF line ends. Git stores LF
# (.gitattributes), so the file must have LF only.
tr -d '\r' <"$raw" >"$out"

# When cargo-about cannot read a crate's licence file, it can put the
# licence's standard text with no copyright line, and it logs that only
# at debug level. That text holds placeholders such as `<year> <owner>`:
# fail on them. Two exceptions, each exact: the example line of the
# Apache licence's appendix (part of its text, one line after the
# appendix heading), and aws-lc-sys's BSD-3-Clause text (its copyright
# lines are in AWS-LC's notice under ISC; see about.toml).
placeholders=$(awk '
    /^````text$/ { fenced = 1; appendix = 0; next }
    /^````$/ { fenced = 0; next }
    !fenced && /^### / { licence = substr($0, 5); crates = ""; next }
    !fenced && /^- / { crates = crates " " $2; next }
    !fenced { next }
    /^[ \t]*APPENDIX: How to apply the Apache License to your work\.$/ { appendix = 1; next }
    {
        l = tolower($0)
        if (l !~ /<year>|<owner>|<copyright holders?>|<organization>|<name of author>|[[{]yyyy[]}]|[[{]year[]}]|[[{]fullname[]}]|[[{]name of copyright owner[]}]/)
            next
        if (appendix && $0 ~ /^[ \t]*Copyright (\[yyyy\] \[name of copyright owner\]|\{yyyy\} \{name of copyright owner\})$/) {
            appendix = 0
            next
        }
        if (licence == "BSD 3-Clause \"New\" or \"Revised\" License" && crates == " aws-lc-sys" && $0 == "Copyright (c) <year> <owner>. ")
            next
        print "  line " NR " (" licence ":" crates "): " $0
    }' "$out")
if [ -n "$placeholders" ]; then
    echo "$placeholders" >&2
    echo "error: a licence text has a placeholder instead of a copyright line." >&2
    echo "cargo-about used the standard text: add a clarification to about.toml." >&2
    exit 1
fi

if [ "${1:-}" = "--check" ]; then
    if ! cmp -s "$out" THIRD-PARTY-NOTICES.md; then
        diff -u THIRD-PARTY-NOTICES.md "$out" | head -60 >&2 || true
        echo "error: THIRD-PARTY-NOTICES.md is not current." >&2
        echo "Run scripts/notices.sh and commit the file." >&2
        exit 1
    fi
    echo "THIRD-PARTY-NOTICES.md is current."
else
    cp "$out" THIRD-PARTY-NOTICES.md
fi
