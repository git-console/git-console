#!/usr/bin/env python3
"""Rename the product placeholder in a checkout (rehearsal for NEX-7 / NEX-19 item 6).

Stdlib only. Run it from anywhere; it works on the git checkout given by --root.

    rename.py --from ngt --to <name> --brand "<Brand>" [--repo owner/repo]
              [--root DIR] [--dry-run] [--inventory]

What it does, in order:
  1. Lists tracked files (git ls-files). Skips history docs (ADRs, research,
     reviews, founder notes), host fixtures (real responses) and binary files.
     In CHANGELOG.md it renames only the part above the first released section.
  2. Rewrites file contents:
       - protects names that are real host data (the ngt-sandbox repos);
       - re-encodes base64 blobs whose JSON names the old binary (the Cursor
         deeplink);
       - the working title ("next-gen tui", "ngt (working title)") -> brand;
       - the MCP server title -> brand;
       - the repo slug torbenlabs97/next-gen-tui -> --repo (only if given);
       - NGT -> <NAME> and ngt -> <name> where the token is not part of a
         longer word ("_" and "-" separate: ngt_core, NGT_LOG, ngt-core,
         CARGO_BIN_EXE_ngt all match; "length" does not).
  3. Moves paths whose components hold the token (crates/ngt, skills/ngt,
     scripts/run-ngt, insta snapshots named after the crate).
  4. Prints a summary.

It does not run cargo. After it: cargo update -w --offline, cargo fmt,
INSTA_UPDATE=always cargo test (review every changed .snap), dist plan.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import collections
import fnmatch
import os
import re
import subprocess
import sys
from pathlib import Path

# Files that are history: they stay as written. A new ADR records the rename.
HISTORY = [
    "docs/adr/*",
    "docs/research/*",
    "docs/research/**",
    "docs/reviews/*",
    "docs/founder-notes.md",
]

# Real host responses. They never carry our name, only real repo names.
FIXTURES = [
    "crates/*/tests/fixtures/*",
    "crates/*/tests/fixtures/**",
]

# Real GitHub repositories whose names hold the placeholder. They exist on
# github.com and the weekly contract and fixtures name them: keep them.
PROTECTED = [
    "ngt-write-sandbox",
    "ngt-sandbox",
]

OLD_REPO = "torbenlabs97/next-gen-tui"

# Inventory classes: (label, regex). Counted per file category.
CLASSES = [
    ("crate/package names (ngt-core, name = \"ngt\")", r'(?<![A-Za-z0-9])ngt-(?:core|proto|github|tui|cli|mcp)\b|name = "ngt"'),
    ("Rust paths (ngt_core::, use ngt_proto)", r"(?<![A-Za-z0-9])ngt_(?:core|proto|github|tui|cli|mcp)\b"),
    ("env var names (NGT_*)", r"(?<![A-Za-z0-9])NGT_[A-Z_]*"),
    ("CARGO_BIN_EXE_ngt", r"CARGO_BIN_EXE_ngt\b"),
    ("crate dir crates/ngt", r"crates/ngt\b"),
    ("data dirs (.config/ngt, .cache/ngt, state/ngt, AppData\\ngt)", r"(?:\.config|\.cache|state|Roaming|Local)[/\\\\]ngt\b|\"\.config\", \"ngt\"|\"\.cache\", \"ngt\"|\"state\", \"ngt\""),
    ("skill paths and files (skills/ngt, .ngt-install.json, .ngt-tmp)", r"skills/ngt\b|\.ngt-install\.json|\.ngt-tmp"),
    ("log files and threads (ngt.<day>.log, ngt-log, ngt-cache)", r"ngt\.\{day\}\.log|ngt\.YYYY|\"ngt\.\"|ngt-log\b|ngt-cache(?:-read)?\b"),
    ("user agent (ngt/<version>)", r'"ngt/"|ngt/<version>|ngt-schema-check'),
    ("MCP server name and setup lines", r'Implementation::new\("ngt"|mcp add[^\n]*ngt|"name":"ngt"|name=ngt'),
    ("Homebrew (brew upgrade ngt, Cellar/ngt, the tap homebrew-ngt)", r"brew (?:upgrade|install) ngt|Cellar/ngt|homebrew-ngt"),
    ("temp dir prefixes in tests (ngt-<x>-<pid>)", r'"ngt-[a-z-]*\{|"ngt-[a-z]+-|/ngt-(?!(?:write-)?sandbox)'),
    ("protected real repos (ngt-sandbox)", r"ngt-(?:write-)?sandbox"),
    ("working title (next-gen tui)", r"(?i)next-gen tui"),
    ("repo slug (torbenlabs97/next-gen-tui)", r"torbenlabs97/next-gen-tui"),
    ("any ngt token (all of the above and prose)", r"(?<![A-Za-z0-9])(?:ngt|NGT)(?![A-Za-z0-9])|(?<![A-Za-z0-9])ngts\b"),
]


def git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(root), *args], check=True, capture_output=True, text=True
    ).stdout


def matches(path: str, globs: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(path, g) for g in globs)


def category(path: str) -> str:
    if matches(path, HISTORY):
        return "history"
    if matches(path, FIXTURES):
        return "fixture"
    if path.endswith(".snap"):
        return "snapshot"
    if path.startswith("crates/") and ("/tests/" in path or "/benches/" in path):
        return "test"
    if path.startswith("crates/"):
        return "src"
    if path.startswith((".github/", "scripts/")) or path in ("dist-workspace.toml", "Cargo.toml", "Cargo.lock", "deny.toml"):
        return "build/ci"
    if path.startswith("skills/"):
        return "skill"
    return "doc"


class Renamer:
    def __init__(self, old: str, new: str, brand: str, repo: str | None):
        self.old, self.new, self.brand, self.repo = old, new, brand, repo
        self.OLD, self.NEW = old.upper(), new.upper()
        self.counts: collections.Counter[str] = collections.Counter()
        b = r"(?<![A-Za-z0-9])"
        e = r"(?![A-Za-z0-9])"
        self.re_upper = re.compile(b + re.escape(self.OLD) + e)
        self.re_plural = re.compile(b + re.escape(old) + r"s\b")
        self.re_lower = re.compile(b + re.escape(old) + e)
        self.re_b64 = re.compile(r"[A-Za-z0-9+/]{16,}={0,2}")
        self.re_title = re.compile(r'\.with_title\("' + re.escape(old) + r'"\)')
        self.re_working = [
            (re.compile(r"next-gen tui \(working title\)"), brand),
            (re.compile(b + re.escape(old) + r" \(working title\)"), brand),
            (re.compile(r"Next-gen tui"), brand),
            (re.compile(r"next-gen tui"), brand),
        ]

    def _sub(self, rule: str, pattern: re.Pattern[str], repl, text: str) -> str:
        text, n = pattern.subn(repl, text)
        self.counts[rule] += n
        return text

    def _b64(self, m: re.Match[str]) -> str:
        blob = m.group(0)
        if len(blob) % 4:
            return blob
        try:
            raw = base64.b64decode(blob, validate=True).decode("utf-8")
        except (binascii.Error, UnicodeDecodeError, ValueError):
            return blob
        if f'"{self.old}"' not in raw:
            return blob
        self.counts["base64 blob re-encoded"] += 1
        return base64.b64encode(raw.replace(f'"{self.old}"', f'"{self.new}"').encode()).decode()

    def text(self, text: str) -> str:
        keep = {}
        for i, name in enumerate(PROTECTED):
            token = f"\x00KEEP{i}\x00"
            keep[token] = name
            text = self._sub("protected (kept)", re.compile(re.escape(name)), token, text)
        text = self._sub("base64 candidates scanned", self.re_b64, self._b64, text)
        for pattern, repl in self.re_working:
            text = self._sub("working title -> brand", pattern, repl, text)
        text = self._sub("MCP title -> brand", self.re_title, f'.with_title("{self.brand}")', text)
        if self.repo:
            text = self._sub("repo slug", re.compile(re.escape(OLD_REPO) + r"(?![A-Za-z0-9-])"), self.repo, text)
        text = self._sub(f"{self.OLD} -> {self.NEW}", self.re_upper, self.NEW, text)
        text = self._sub(f"{self.old}s -> {self.new}s", self.re_plural, self.new + "s", text)
        text = self._sub(f"{self.old} -> {self.new}", self.re_lower, self.new, text)
        for token, name in keep.items():
            text = text.replace(token, name)
        return text

    def changelog(self, text: str) -> str:
        # Rename only what is not released yet: the part above the first
        # "## <version>" heading that is not "## Unreleased".
        m = re.search(r"^## (?!Unreleased).*$", text, flags=re.M)
        if not m:
            return self.text(text)
        return self.text(text[: m.start()]) + text[m.start():]

    def path(self, path: str) -> str:
        parts = []
        for part in path.split("/"):
            if any(p in part for p in PROTECTED):
                parts.append(part)
                continue
            parts.append(self.re_lower.sub(self.new, part))
        return "/".join(parts)


def inventory(root: Path, files: list[str]) -> None:
    cats = ["src", "test", "snapshot", "fixture", "build/ci", "skill", "doc", "history"]
    table: dict[str, collections.Counter[str]] = {label: collections.Counter() for label, _ in CLASSES}
    filecount: dict[str, collections.Counter[str]] = {label: collections.Counter() for label, _ in CLASSES}
    for f in files:
        try:
            text = (root / f).read_text(encoding="utf-8")
        except (UnicodeDecodeError, IsADirectoryError, FileNotFoundError):
            continue
        cat = category(f)
        for label, rx in CLASSES:
            n = len(re.findall(rx, text))
            if n:
                table[label][cat] += n
                filecount[label][cat] += 1
    width = max(len(label) for label, _ in CLASSES)
    print(f"{'class':<{width}}  " + "  ".join(f"{c:>9}" for c in cats) + "      total (files)")
    for label, _ in CLASSES:
        row = table[label]
        print(
            f"{label:<{width}}  "
            + "  ".join(f"{row[c]:>9}" for c in cats)
            + f"  {sum(row.values()):>8} ({sum(filecount[label].values())})"
        )
    paths = [f for f in files if re.search(r"(?<![A-Za-z0-9])ngt(?![A-Za-z0-9])", f)]
    print(f"\npaths that hold the token: {len(paths)}")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--from", dest="old", default="ngt")
    ap.add_argument("--to", dest="new", required=True)
    ap.add_argument("--brand", required=True, help="the name in prose titles, for example Zzrename")
    ap.add_argument("--repo", help="new owner/repo for the releases repo and repository links")
    ap.add_argument("--root", default=".", type=Path)
    ap.add_argument("--dry-run", action="store_true", help="change nothing; print what would change")
    ap.add_argument("--inventory", action="store_true", help="count each occurrence class and stop")
    ap.add_argument("--allow-dirty", action="store_true", help="run on a checkout with changes (a second pass)")
    args = ap.parse_args()

    if not re.fullmatch(r"[a-z][a-z0-9]{1,30}", args.new):
        # A hyphen would need a second form for identifiers (foo-bar vs foo_bar)
        # and for env vars; add that rule before using such a name.
        ap.error("--to must be lowercase letters and digits only")
    if args.old != "ngt":
        ap.error("the protected names and the inventory are written for --from ngt")

    root = args.root.resolve()
    files = [f for f in git(root, "ls-files", "-z").split("\0") if f]

    if args.inventory:
        inventory(root, files)
        return 0

    if git(root, "status", "--porcelain").strip() and not (args.dry_run or args.allow_dirty):
        print("the checkout has changes; commit or stash them first", file=sys.stderr)
        return 1

    r = Renamer(args.old, args.new, args.brand, args.repo)
    changed, moved, skipped = [], [], collections.Counter()
    for f in files:
        cat = category(f)
        if cat in ("history", "fixture"):
            skipped[cat] += 1
            continue
        p = root / f
        if p.is_symlink() or not p.is_file():
            continue
        data = p.read_bytes()
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            skipped["binary"] += 1
            continue
        new_text = r.changelog(text) if f == "CHANGELOG.md" else r.text(text)
        new_path = r.path(f)
        if new_text != text:
            changed.append(f)
            if not args.dry_run:
                p.write_text(new_text, encoding="utf-8")
        if new_path != f:
            moved.append((f, new_path))

    if not args.dry_run:
        for src, dst in moved:
            (root / dst).parent.mkdir(parents=True, exist_ok=True)
            git(root, "mv", src, dst)
        # Remove directories the moves left empty (git does not track them).
        for src, _ in moved:
            d = (root / src).parent
            while d != root and d.exists() and not any(d.iterdir()):
                d.rmdir()
                d = d.parent

    print(f"{'(dry run) ' if args.dry_run else ''}{args.old} -> {args.new}, brand {args.brand!r}, repo {args.repo or 'unchanged'}")
    print(f"files with changed text: {len(changed)}")
    print(f"paths moved: {len(moved)}")
    for src, dst in moved:
        if not dst.endswith(".snap"):
            print(f"  {src} -> {dst}")
    snaps = sum(1 for _, d in moved if d.endswith(".snap"))
    if snaps:
        print(f"  ... and {snaps} insta snapshot files renamed")
    print("skipped: " + ", ".join(f"{k} {v}" for k, v in sorted(skipped.items())))
    print("replacements:")
    for rule, n in sorted(r.counts.items()):
        if n:
            print(f"  {rule}: {n}")
    print(
        "next: cargo update -w --offline; cargo fmt; cargo clippy --workspace --all-targets --locked -- -D warnings;\n"
        "      INSTA_UPDATE=always cargo test --workspace --locked (read every changed .snap); dist plan"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
