#!/usr/bin/env python3
"""Rename the product placeholder in a checkout (NEX-7, ADR 0043).

Stdlib only. Run it from anywhere; it works on the git checkout given by --root.

    rename.py --from ngt --to gic --package git-console --brand "Git Console"
              --repo git-console/git-console --tap git-console/homebrew-tap
              [--root DIR] [--dry-run] [--inventory] [--allow-dirty]

A product has three names, as ripgrep and `rg` do:
  --to       the command: also the library crates, the variables (GIC_*), the
             folders, the MCP server and the skill
  --package  what a person installs: the binary's crate, the Homebrew formula,
             the release archives and dist's installers (default: --to)
  --brand    the product in words: titles, and the prose of the docs

What it does, in order:
  1. Lists tracked files (git ls-files). Skips history docs (ADRs, research,
     reviews, founder notes), host fixtures (real responses), this folder and
     binary files. In CHANGELOG.md it renames only the part above the first
     released section.
  2. Makes the exact changes in SITES: each must match, or the run stops
     before it writes anything.
  3. Rewrites file contents:
       - protects names that are real host data (the ngt-sandbox repos);
       - re-encodes base64 blobs whose JSON names the old binary (the Cursor
         deeplink);
       - the working title ("next-gen tui", "ngt (working title)") -> brand;
       - the MCP server title -> brand;
       - the tap, and the repo slug (only if given);
       - what only the package has (`-p ngt`, `brew upgrade ngt`, Cellar/ngt,
         ngt-installer.sh, ngt-<target>.tar.gz, NGT_INSTALL_DIR) -> package;
       - in Markdown for people (not AGENTS.md, not CHANGELOG.md): the name in
         prose -> brand. In code, links and tags it stays the command. A
         paragraph that got too wide is wrapped again;
       - "an ngt" -> "a gic";
       - NGT -> <NAME> and ngt -> <name> where the token is not part of a
         longer word ("_" and "-" separate: ngt_core, NGT_LOG, ngt-core,
         CARGO_BIN_EXE_ngt all match; "length" does not).
     The demo's organization changes too (DEMO_ORG).
  4. Moves paths whose components hold the token (crates/ngt, skills/ngt,
     scripts/run-ngt, insta snapshots named after the crate).
  5. Prints a summary.

It does not run cargo. After it: cargo update -w --offline, cargo fmt,
scripts/dist-generate.sh, UPDATE_SCHEMA=1 INSTA_UPDATE=always cargo test
(review every changed .snap).

A later change of the name (a fallback) runs it again with --from gic
--from-package git-console --from-brand "Git Console" and the new names.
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
import textwrap
from pathlib import Path

# Files that are history: they stay as written. A new ADR records the rename.
HISTORY = [
    "docs/adr/*",
    "docs/research/*",
    "docs/research/**",
    "docs/reviews/*",
    "docs/founder-notes.md",
    # This script and its helpers name the old name on purpose.
    "scripts/rename/*",
    # The publish scripts name the private repository and texts of its history.
    "scripts/publish/*.sh",
    "scripts/publish/*.py",
    "scripts/publish/*.txt",
]

# Markdown whose readers work on the code: the command reads better there.
COMMAND_DOCS = ["AGENTS.md", "*/AGENTS.md", "CHANGELOG.md"]
# The notices are made from about.hbs and syntax.rs: the source and the file
# change the same way, and no line is wrapped again.
NOTICES = ["about.hbs", "THIRD-PARTY-NOTICES.md", "THIRD-PARTY-NOTICES-SYNTAXES.md"]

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
OLD_TAP = "torbenlabs97/homebrew-ngt"

# The demo's made-up company had the login of a real organization since
# 2026-12-18. GitHub gives no organization a login with "_", so nobody can
# take the new one. The same length: no screen moves.
# Tests write it in capitals, cut ("ochre-la~") and with a drawn line too.
DEMO_ORG = (re.compile(r"\b([Oo]chre)[-─](?=[Ll])"), r"\1_")

# Exact changes, made before the rules: (path, old text, new text). {to},
# {package}, {brand}, {repo}, {tap} and {tap_name} (as brew names the tap)
# are filled in; {{ and }} are braces.
# Only for the first rename (--from ngt). An old text that does not match
# once stops the run: then the file changed, and the line here needs a look.
SITES = [
    ("crates/core/src/name.rs", 'pub const PACKAGE: &str = "ngt";', 'pub const PACKAGE: &str = "{package}";'),
    ("crates/core/src/name.rs", 'pub const BRAND: &str = "ngt";', 'pub const BRAND: &str = "{brand}";'),
    ("crates/ngt/Cargo.toml", 'name = "ngt"', 'name = "{package}"'),
    ("crates/ngt/Cargo.toml", '\n[dependencies]\n', '\n# The command is short, the package says the name (ADR 0043).\n[[bin]]\nname = "{to}"\npath = "src/main.rs"\n\n[dependencies]\n'),
    ("crates/ngt/Cargo.toml", "The ngt contributors", "The {brand} contributors"),
    ("LICENSE-MIT", "The ngt contributors", "The {brand} contributors"),
    ("crates/ngt/tests/run_script.rs", 'env!("CARGO_PKG_NAME")', '"{to}"'),
    ("crates/cli/src/lib.rs", 'about = "Pull requests, reviews and CI in the terminal"', 'about = "{brand}: pull requests, reviews and CI in the terminal"'),
    ("crates/cli/src/lib.rs", "Pull requests, reviews and CI in the terminal.\n\nStart here", "{brand}: pull requests, reviews and CI in the terminal.\n\nStart here"),
    ("dist-workspace.toml", f'tap = "{OLD_TAP}"\n', 'tap = "{tap}"\n# `git {second}` runs the same binary: git looks for `git-{second}` on the\n# PATH (ADR 0043).\nbin-aliases = {{ {to} = ["git-{second}"] }}\n'),
    ("crates/ngt/tests/terminal.rs", 'create_dir_all(sb.root.join(".config/ngt"))', 'create_dir_all(sb.root.join(".config/{package}"))'),
    ("crates/ngt/tests/terminal.rs", '{{\\"app_name\\":\\"ngt\\",', '{{{{\\"app_name\\":\\"{package}\\",'),
    ("crates/ngt/tests/terminal.rs", "wrote its receipt to `~/.config/ngt`", "wrote its receipt to `~/.config/{package}`"),
    ("crates/core/src/syntax.rs", "\nngt colours code in diffs with", "\n{brand} colours code in diffs with"),
    ("docs/demo/studio/studio.js", 'querySelector(".title").textContent = "ngt"', 'querySelector(".title").textContent = "{brand}"'),
    ("docs/demo/studio/studio.js", '<div>ngt</div>', '<div>{brand}</div>'),
    ("docs/demo/studio/studio.js", 'px">ngt</div>', 'px">{brand}</div>'),
    ("docs/demo/films.js", "brew install torbenlabs97/ngt/ngt", "brew install {tap_name}/{package}"),
    (".claude-plugin/marketplace.json", '"name": "ngt",\n  "owner": { "name": "ngt"', '"name": "{package}",\n  "owner": {{ "name": "{brand}"'),
    (".claude-plugin/marketplace.json", '"name": "ngt",\n      "description": "The ngt skill', '"name": "{package}",\n      "description": "The {brand} skill'),
    ("README.md", "claude plugin install ngt@ngt", "claude plugin install {package}@{package}"),
    ("docs/demo/studio/index.html", "<title>ngt demo studio</title>", "<title>{brand} demo studio</title>"),
    ("integrations/herdr/herdr-plugin.toml", 'name = "ngt"', 'name = "{brand}"'),
    ("integrations/herdr/herdr-plugin.toml", 'title = "ngt"\n', 'title = "{brand}"\n'),
    ("integrations/herdr/herdr-plugin.toml", 'title = "ngt: read the counts again"', 'title = "{brand}: read the counts again"'),
    ("Cargo.lock", 'name = "ngt"\n', 'name = "{package}"\n'),
    ("README.md", "brew install torbenlabs97/ngt/ngt\n", "brew install {tap_name}/{package}\n"),
    ("README.md", "cd next-gen-tui\n", "cd {package}\n"),
    ("README.md", "ngt is pre-alpha, and `ngt` is a working name. It works", "ngt is pre-alpha. It works"),
    ("README.md", "\n`ngt` opens your PR sections:", "\n`{to}` opens your PR sections (`git {second}` does the same when Homebrew or an\ninstaller installed it):"),
    ("README.md", "an installer puts it\n  in `~/.cargo/bin`), then delete the three folders above (Windows:", "an installer puts\n  `{to}` and `{package}` in `~/.cargo/bin`), then delete the three folders above and\n  the installer's receipt in `~/.config/{package}` (Windows:"),
    ("README.md", "and `%LOCALAPPDATA%\\ngt`)", "`%LOCALAPPDATA%\\ngt` and `%LOCALAPPDATA%\\{package}`)"),
    ("docs/specs/cli.md", "delete the file the\ninstaller put on your PATH, in `~/.cargo/bin`)", "delete `{to}`\nand `{package}`, which the installer put in `~/.cargo/bin`)"),
    ("docs/specs/cli.md", "| Cache | `$XDG_CACHE_HOME/ngt`", "| The installer's receipt | `$XDG_CONFIG_HOME/{package}`, else `~/.config/{package}` | `%LOCALAPPDATA%\\{package}` |\n| Cache | `$XDG_CACHE_HOME/ngt`"),
    ("docs/handoff-brief.md", ' Working title is "next-gen tui" until a name is chosen.', ""),
    ("docs/handoff-brief.md", '| Name | Open | Working title "next-gen tui" | Needs: short, lowercase, non-host-specific; crates.io, GitHub org and domain free together |', "| Name | Decided 2026-12-30 | {brand}; the command is `{to}`, the package `{package}` | ADR 0043. `ngt` in older ADRs, research and reviews means `{to}` |"),
    ("AGENTS.md", "Crate and binary names carry the placeholder prefix `ngt` until the name is decided.", "The product is {brand}. The command, the crates' prefix and the variables are\n`{to}`; the package is `{package}` (ADR 0043). `ngt` in older ADRs, research and\nreviews means `{to}`."),
    ("crates/ngt/Cargo.toml", " No `homepage` until the name is chosen (NEX-225).", ""),
    ("CHANGELOG.md", "\n### Changed\n", "\n### Changed\n- The product has its name: {brand}. The command is `{to}`, and `git {second}`\n  works too when Homebrew or an installer installed it (NEX-7, ADR 0043). The\n  folders, the variables, the MCP server and the skill have the command's\n  name. The placeholder's folders are not read: move your config and state,\n  and delete the old cache.\n"),
    ("skills/ngt/SKILL.md", "with the ngt CLI", "with {brand} (the `{to}` CLI)"),
]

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
    def __init__(self, old: str, new: str, brand: str, repo: str | None, package: str, tap: str | None):
        self.old, self.new, self.brand, self.repo = old, new, brand, repo
        self.package, self.tap = package, tap
        self.OLD, self.NEW = old.upper(), new.upper()
        self.counts: collections.Counter[str] = collections.Counter()
        b = r"(?<![A-Za-z0-9])"
        e = r"(?![A-Za-z0-9])"
        self.re_upper = re.compile(b + re.escape(self.OLD) + e)
        self.re_plural = re.compile(b + re.escape(old) + r"s\b")
        self.re_lower = re.compile(b + re.escape(old) + e)
        o, pkg = re.escape(old), package
        var = pkg.upper().replace("-", "_")
        # Names that only the package has. dist takes the app's name from
        # the crate: archives, installers, the receipt and its folder, and
        # the variables its installers read.
        self.re_package = [
            (re.compile(r"(?<=-p )" + o + r"(?![A-Za-z0-9_-])"), pkg),
            (re.compile(r"(?<=cargo uninstall )" + o + e), pkg),
            (re.compile(r"((?:brew|scoop|winget) (?:install|upgrade|uninstall) )" + o + e), r"\g<1>" + pkg),
            (re.compile(r"(?<=Cellar/)" + o + e), pkg),
            (re.compile(b + o + r"([/\\])" + o + r"(?=-receipt)"), pkg + r"\g<1>" + pkg),
            (re.compile(b + o + r"(?=-(?:installer|receipt)\b)"), pkg),
            (re.compile(b + o + r"(?=-(?:aarch64|x86_64|<target>|\$TARGET))"), pkg),
            (re.compile(b + o + r"(?=\.rb\b)"), pkg),
            (re.compile(r'("app_name": ?")' + o + '"'), r"\g<1>" + pkg + '"'),
            (re.compile(b + self.OLD + r"(?=_(?:INSTALL_DIR|UNMANAGED_INSTALL|DISABLE_UPDATE|NO_MODIFY_PATH)\b)"), var),
        ]
        # What starts with `ngt: ` in quotes is a desktop alert or a title.
        self.re_prefix = re.compile(r"""(?<=["`;])""" + o + r"(?=: [a-zA-Z])")
        # "an ngt" is said "an en-gee-tee"; the new name starts with a consonant.
        vowel = new[0] in "aeiou"
        self.re_an = None if vowel else re.compile(r"\b([Aa])n((?:\s|///?!?|\*)+[`\"(]?)(?=" + o + e + ")")
        # The link to a heading that names the product: `#how-ngt-compares`.
        self.re_anchor = re.compile(r"(?<=\]\(#)([^)\s]*?)" + b + o + e)
        self.re_prose = re.compile(r"(?<![A-Za-z0-9_/.\-$@])" + o + r"(?![A-Za-z0-9_/\-]|\.[a-z])")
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

    def markdown(self, text: str) -> str:
        """The name in prose -> brand. Code, links, tags and front matter keep the command."""
        code = re.compile(
            r"\A---\n.*?\n---\n"                  # front matter
            r"|^(?P<fence>[ \t]*(?:```+|~~~+))[^\n]*\n.*?^(?P=fence)[ \t]*$"
            r"|(?<!`)(?P<tick>`+)(?!`)(?:(?!\n[ \t]*\n).)+?(?<!`)(?P=tick)(?!`)"
            r"|<!--.*?-->"
            r"|\]\([^)\n]*\)|^\[[^\]\n]+\]:[^\n]*"  # link targets
            r"|https?://[^\s)>]+",
            re.S | re.M,
        )
        tag = re.compile(r"<[A-Za-z/][^>]*>")
        alt = re.compile(r'(?<=alt=")[^"]*')

        def prose(s: str) -> str:
            out, at = [], 0
            for m in tag.finditer(s):
                out.append(self._sub("prose -> brand", self.re_prose, self.brand, s[at:m.start()]))
                out.append(alt.sub(lambda a: self._sub("prose -> brand", self.re_prose, self.brand, a.group(0)), m.group(0)))
                at = m.end()
            out.append(self._sub("prose -> brand", self.re_prose, self.brand, s[at:]))
            return "".join(out)

        # "an ngt release" -> "a Git Console release", before the name goes.
        if self.re_an:
            text = self._sub("an -> a", self.re_an, r"\1\2", text)
        out, at = [], 0
        for m in code.finditer(text):
            out += [prose(text[at:m.start()]), m.group(0)]
            at = m.end()
        out.append(prose(text[at:]))
        return "".join(out)

    def text(self, text: str, md: bool = False) -> str:
        keep = {}
        for i, name in enumerate(PROTECTED):
            token = f"\x00KEEP{i}\x00"
            keep[token] = name
            text = self._sub("protected (kept)", re.compile(re.escape(name)), token, text)
        text = self._sub("base64 candidates scanned", self.re_b64, self._b64, text)
        for pattern, repl in self.re_working:
            text = self._sub("working title -> brand", pattern, repl, text)
        text = self._sub("MCP title -> brand", self.re_title, f'.with_title("{self.brand}")', text)
        if self.tap:
            text = self._sub("tap", re.compile(re.escape(OLD_TAP)), self.tap, text)
        for pattern, repl in self.re_package:
            text = self._sub("package", pattern, repl, text)
        text = self._sub("alert -> brand", self.re_prefix, self.brand, text)
        if md:
            text = self._sub("anchor -> brand", self.re_anchor, r"\1" + self.brand.lower().replace(" ", "-"), text)
            text = self.markdown(text)
        if self.re_an:
            text = self._sub("an -> a", self.re_an, r"\1\2", text)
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


MARK = re.compile(r"^(\s*)((?:[-*+]|\d+[.)])\s+)?")
# A line that is no plain prose: heading, table, quote, tag, fence, rule.
NOT_PROSE = re.compile(r"^\s*(?:#|\||>|<|```|~~~|\[[^\]]+\]:|[-=*_]{3,}\s*$)")
WIDE = 80


def rewrap(old: str, new: str, brand: str) -> str:
    """Wrap again each Markdown paragraph that the longer name made too wide."""
    a, b = old.split("\n"), new.split("\n")
    if len(a) != len(b):
        return new
    out: list[str] = []
    fence = None
    i = 1 + b.index("---", 1) if b[0] == "---" else 0
    out += b[:i]
    while i < len(b):
        line = b[i]
        m = re.match(r"\s*(```+|~~~+)", line)
        if m and (fence is None or m.group(1).startswith(fence)):
            fence = None if fence else m.group(1)
        if m or fence or not line.strip() or NOT_PROSE.match(line):
            out.append(line)
            i += 1
            continue
        j = i + 1
        while j < len(b) and b[j].strip() and not NOT_PROSE.match(b[j]) and not MARK.match(b[j]).group(2):
            j += 1
        block, was = b[i:j], a[i:j]
        wide = any(x != y and len(x) > WIDE for x, y in zip(block, was))
        # Leave text that its author did not wrap, and hard line breaks.
        if wide and max(map(len, was)) <= WIDE + 4 and not any(x.endswith(("  ", "\\")) for x in block):
            space, mark = MARK.match(line).groups()
            rest = re.match(r"\s*", block[1]).group(0) if len(block) > 1 else space + " " * len(mark or "")
            words = " ".join(x.strip() for x in [line[len(space) + len(mark or ""):], *block[1:]])
            lines = textwrap.wrap(
                words.replace(brand, brand.replace(" ", "\x01")), WIDE - 1, initial_indent=space + (mark or ""), subsequent_indent=rest,
                break_long_words=False, break_on_hyphens=False,
            )
            lines = [x.replace("\x01", " ") for x in lines]
            # A word at the start of a line can turn into a list or a heading.
            if not any(MARK.match(x).group(2) or NOT_PROSE.match(x) for x in lines[1:]):
                block = lines
        out += block
        i = j
    return "\n".join(out)


def sites(root: Path, names: dict[str, str]) -> dict[str, str]:
    """The files of SITES with their exact changes. Stops when one does not match once."""
    texts: dict[str, str] = {}
    bad = []
    for path, old, new in SITES:
        text = texts.get(path) or (root / path).read_text(encoding="utf-8")
        if text.count(old) != 1:
            bad.append(f"  {path}: {text.count(old)} times: {old!r}")
        texts[path] = text.replace(old, new.format(**names))
    if bad:
        sys.exit("these lines of SITES do not match once; nothing was written:\n" + "\n".join(bad))
    return texts


def leftovers(root: Path, old: str, brand: str) -> list[str]:
    """What the rules missed: the old name, and the brand where a command goes."""
    name = re.compile(rf"(?<![A-Za-z0-9])(?:{old}|{old.upper()})(?![A-Za-z0-9])")
    command = re.compile(r"`" + re.escape(brand) + r" [a-z-]+|" + re.escape(brand) + r"[_/]")
    found = []
    for f in (f for f in git(root, "ls-files", "-z").split("\0") if f):
        if category(f) in ("history", "fixture") or not (root / f).is_file():
            continue
        try:
            text = (root / f).read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        for keep in PROTECTED:
            text = text.replace(keep, "")
        for n, line in enumerate(text.split("\n"), 1):
            if name.search(line) or command.search(line):
                found.append(f"  {f}:{n}: {line.strip()[:140]}")
    return found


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
    ap.add_argument("--package", help="what a person installs: crate, formula, archives (default: --to)")
    ap.add_argument("--tap", help="new owner/homebrew-<tap>")
    ap.add_argument("--from-package", help="with a --from that is not ngt: the package now")
    ap.add_argument("--from-brand", help="with a --from that is not ngt: the brand now")
    ap.add_argument("--from-repo", help="with a --from that is not ngt: the owner/repo now")
    ap.add_argument("--root", default=".", type=Path)
    ap.add_argument("--dry-run", action="store_true", help="change nothing; print what would change")
    ap.add_argument("--inventory", action="store_true", help="count each occurrence class and stop")
    ap.add_argument("--allow-dirty", action="store_true", help="run on a checkout with changes (a second pass)")
    args = ap.parse_args()

    if not re.fullmatch(r"[a-z][a-z0-9]{1,30}", args.new):
        # A hyphen would need a second form for identifiers (foo-bar vs foo_bar)
        # and for env vars; add that rule before using such a name.
        ap.error("--to must be lowercase letters and digits only")
    package = args.package or args.new
    if not re.fullmatch(r"[a-z][a-z0-9-]{1,38}", package):
        ap.error("--package must be lowercase letters, digits and hyphens")
    first = args.old == "ngt"
    if not first and not (args.from_package and args.from_brand):
        ap.error("--from-package and --from-brand say what to replace")
    if first and not args.tap:
        ap.error("--tap says where the Homebrew formula goes")

    root = args.root.resolve()
    files = [f for f in git(root, "ls-files", "-z").split("\0") if f]

    if args.inventory:
        inventory(root, files)
        return 0

    if git(root, "status", "--porcelain").strip() and not (args.dry_run or args.allow_dirty):
        print("the checkout has changes; commit or stash them first", file=sys.stderr)
        return 1

    r = Renamer(args.old, args.new, args.brand, args.repo, package, args.tap)
    names = {
        "to": args.new, "package": package, "brand": args.brand,
        "repo": args.repo or OLD_REPO, "tap": args.tap or OLD_TAP,
        "tap_name": (args.tap or OLD_TAP).replace("/homebrew-", "/"),
        "second": package.removeprefix("git-"),
    }
    edited = sites(root, names) if first else {}
    # A second rename: the brand and the package have names of their own.
    known = [] if first else [
        (o, n) for o, n in (
            (args.from_repo, args.repo), (args.from_brand, args.brand), (args.from_package, package),
            *([] if not args.from_package else [
                (args.from_package.upper().replace("-", "_"), package.upper().replace("-", "_"))]),
        ) if o and n
    ]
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
        base = edited.get(f, text)
        if first:
            base, n = DEMO_ORG[0].subn(DEMO_ORG[1], base)
            r.counts["demo organization"] += n
        for o, n in known:
            base = base.replace(o, n)
        made = matches(f, NOTICES)
        md = first and (made or f.endswith(".md")) and not matches(f, COMMAND_DOCS)
        new_text = r.changelog(base) if f == "CHANGELOG.md" else r.text(base, md)
        if md and not made:
            new_text = rewrap(base, new_text, args.brand)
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

    print(
        f"{'(dry run) ' if args.dry_run else ''}{args.old} -> {args.new}, package {package}, "
        f"brand {args.brand!r}, repo {args.repo or 'unchanged'}, tap {args.tap or 'unchanged'}"
    )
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
    if not args.dry_run and (left := leftovers(root, args.old, args.brand)):
        print(f"to read by hand ({len(left)}):\n" + "\n".join(left))
    print(
        "next: cargo update -w --offline; cargo fmt; scripts/dist-generate.sh; cargo clippy --workspace --all-targets --locked -- -D warnings;\n"
        "      UPDATE_SCHEMA=1 INSTA_UPDATE=always cargo test --workspace --locked (read every changed .snap); dist plan"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
