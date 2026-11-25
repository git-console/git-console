"""Check every GraphQL document ngt sends against GitHub's schemas (NEX-193).

A host refuses a whole query that names a field it does not have. This
script validates each document against the schema of each host it goes
to: github.com, GHE.com, and every supported GitHub Enterprise Server.

Usage: check_graphql_schemas.py DOCS_DIR REPORT

DOCS_DIR holds `<hosts>.<name>.graphql` files, written by
`documents::tests::write_every_document` in `crates/github`. `<hosts>` is
`all`, `cloud` (github.com and GHE.com), `server` (GitHub Enterprise
Server), or `server-from-3_21`, `server-from-3_21-below-3_22`: the
supported GHES versions from 3.21, and below 3.22 (#614). A document
for a range with no supported version is checked against none.

The schemas come from github/docs (`src/graphql/data`), all from one
commit of its `main` branch: GitHub updates them there, and a pinned
commit would never show a change or a new GHES release. The supported
GHES versions come from the same commit
(`src/ghes-releases/lib/enterprise-dates.json`): released, and not
deprecated, today (UTC).

github/docs can list a new GHES release some days before it has its
schema (GHES 3.23, #630). When the newest supported version has no
schema file, the script does not check it: it prints a warning that
names the version, and "not checked" in its summary and report. When
the schema appears, the next run checks it. A missing schema of any
other host or version is an error, and so is a document that goes only
to versions with no schema.

The script also names each field, argument and enum value that a
document asks and that a host's schema marks deprecated, with GitHub's
reason (#697): GitHub removes such a field later, and the host then
refuses the whole query. `PullRequestReviewComment.databaseId` stood
past its stated removal date for more than two years before a review saw
it. Only a deprecation on github.com or GHE.com goes into REPORT:
those schemas change in place, and the field goes one day. The schema
of a GHES release does not change, so a deprecation there only prints a
notice; a later release that drops the field shows as an error.

When a document is not valid on a host, or asks something deprecated,
the script writes REPORT (Markdown) and exits 0. It exits 1 only when it
cannot run. Needs graphql-core (scripts/requirements-graphql.txt).
Tests: `python -m unittest discover -s scripts -p "test_*.py"`.
"""

import datetime
import json
import os
import pathlib
import re
import sys
import urllib.error
import urllib.request

from graphql import TypeInfo, TypeInfoVisitor, Visitor, build_schema, parse, validate, visit
from graphql.language import get_location

DOCS_REPO = "github/docs"
TIMEOUT_S = 60


def fetch(url, headers=None):
    req = urllib.request.Request(url, headers={"User-Agent": "ngt-schema-check", **(headers or {})})
    with urllib.request.urlopen(req, timeout=TIMEOUT_S) as answer:
        return answer.read()


def docs_commit():
    """The commit of github/docs `main` that every file is read from."""
    headers = {"Accept": "application/vnd.github.sha"}
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    sha = fetch(f"https://api.github.com/repos/{DOCS_REPO}/commits/main", headers).decode().strip()
    if len(sha) != 40 or any(c not in "0123456789abcdef" for c in sha):
        raise SystemExit("github/docs did not give a commit SHA")
    return sha


def docs_file(sha, path):
    return fetch(f"https://raw.githubusercontent.com/{DOCS_REPO}/{sha}/{path}").decode()


def supported_ghes(sha, today):
    dates = json.loads(docs_file(sha, "src/ghes-releases/lib/enterprise-dates.json"))
    versions = [
        v
        for v, d in dates.items()
        if d["releaseDate"] <= today < d["deprecationDate"]
    ]
    if not versions:
        raise SystemExit("no supported GHES version")
    return sorted(versions, key=version)


def load_schemas(sha, ghes):
    """The schema of each host, and the GHES hosts with no schema yet."""
    paths = {
        "github.com": "fpt/schema.docs.graphql",
        "GHE.com": "ghec/schema.docs.graphql",
    }
    for v in ghes:
        paths[f"GHES {v}"] = f"ghes-{v}/schema.docs-enterprise.graphql"
    newest = f"GHES {ghes[-1]}"
    schemas, missing = {}, []
    for name, path in paths.items():
        try:
            text = docs_file(sha, f"src/graphql/data/{path}")
        except urllib.error.HTTPError as e:
            # Only a new release can lack its schema. For any other host,
            # a 404 means that the script reads the wrong place.
            if e.code != 404 or name != newest:
                raise
            missing.append(name)
            continue
        # The docs schemas break a rule that does not touch queries (a
        # field deprecated on a type but not on its interface). Skip the
        # schema's own checks; queries are still checked in full.
        schemas[name] = build_schema(text, assume_valid=True, assume_valid_sdl=True)
    return schemas, missing


def deprecated(schema, ast):
    """What `ast` asks that `schema` marks deprecated: a list of (line,
    name, reason). A name is `Type.field`, `Type.field(argument:)` or
    `Enum.VALUE`."""
    info = TypeInfo(schema)
    found = []

    def line(node):
        return get_location(node.loc.source, node.loc.start).line if node.loc else "?"

    class Find(Visitor):
        def __init__(self):
            super().__init__()
            self.fields = []

        def enter_field(self, node, *_):
            self.fields.append(f"{info.get_parent_type().name}.{node.name.value}")
            field = info.get_field_def()
            if field is not None and field.deprecation_reason is not None:
                found.append((line(node), self.fields[-1], field.deprecation_reason))

        def leave_field(self, *_):
            self.fields.pop()

        def enter_argument(self, node, *_):
            arg, directive = info.get_argument(), info.get_directive()
            if arg is None or arg.deprecation_reason is None:
                return
            on = f"@{directive.name}" if directive is not None else self.fields[-1]
            found.append((line(node), f"{on}({node.name.value}:)", arg.deprecation_reason))

        def enter_enum_value(self, node, *_):
            value, enum = info.get_enum_value(), info.get_input_type()
            if value is not None and value.deprecation_reason is not None:
                while hasattr(enum, "of_type"):
                    enum = enum.of_type
                found.append((line(node), f"{enum.name}.{node.value}", value.deprecation_reason))

    visit(ast, TypeInfoVisitor(info, Find()))
    return found


def version(text):
    return tuple(int(p) for p in text.split("."))


def hosts_of(code, ghes):
    cloud = ["github.com", "GHE.com"]
    server = [f"GHES {v}" for v in ghes]
    m = re.fullmatch(r"server-from-(\d+)_(\d+)(?:-below-(\d+)_(\d+))?", code)
    if m:
        low = (int(m[1]), int(m[2]))
        high = (int(m[3]), int(m[4])) if m[3] else None
        return [
            n
            for n in server
            if version(n.removeprefix("GHES ")) >= low
            and (high is None or version(n.removeprefix("GHES ")) < high)
        ]
    return {"all": cloud + server, "cloud": cloud, "server": server}.get(code)


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    docs_dir, report = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
    docs = sorted(docs_dir.glob("*.graphql"))
    if not docs:
        raise SystemExit(f"no documents in {docs_dir}")
    today = datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    sha = docs_commit()
    ghes = supported_ghes(sha, today)
    schemas, missing = load_schemas(sha, ghes)
    for host in missing:
        print(
            f"::warning title=GraphQL schema missing::{host} is released, but github/docs "
            f"has no GraphQL schema for it yet. The documents were not checked against {host}."
        )
    failures = []
    # (document, name) -> [line, reason, hosts]: one row for all hosts.
    old = {}
    for doc in docs:
        code, _, name = doc.stem.partition(".")
        hosts = hosts_of(code, ghes)
        if hosts is None or not name:
            raise SystemExit(f"{doc.name}: the name does not start with all., cloud., server. or server-from-")
        checked = [h for h in hosts if h in schemas]
        if hosts and not checked:
            raise SystemExit(f"{doc.name}: goes only to {', '.join(hosts)}, which has no schema yet")
        ast = parse(doc.read_text())
        for host in checked:
            for e in validate(schemas[host], ast):
                line = e.locations[0].line if e.locations else "?"
                failures.append((doc.stem, host, line, e.message))
            for line, name, reason in deprecated(schemas[host], ast):
                old.setdefault((doc.stem, name), [line, reason, []])[2].append(host)
    not_checked = "".join(f"; not checked: {h} (no schema yet)" for h in missing)
    old, server_only = cloud_deprecations(old)
    for (stem, name), (_, reason, hosts) in sorted(old.items()):
        print(f"::warning title=Deprecated GraphQL field::{stem} asks {name}, deprecated on {', '.join(hosts)}: {cell(reason)}")
    for (stem, name), (_, reason, hosts) in sorted(server_only.items()):
        print(f"::notice title=Deprecated on GHES only::{stem} asks {name}, deprecated on {', '.join(hosts)}: {cell(reason)}")
    print(
        f"github/docs {sha}; GHES {', '.join(ghes)}; {len(docs)} documents; "
        f"{len(failures)} errors; {len(old)} deprecated{not_checked}"
    )
    if not failures and not old:
        return
    report.write_text(report_text(sha, today, ghes, missing, failures, old))
    print(f"report: {report}")


def cloud_deprecations(old):
    """`old` split in two: what a cloud host marks deprecated, and what
    only GHES releases do."""
    cloud = {k: v for k, v in old.items() if {"github.com", "GHE.com"} & set(v[2])}
    return cloud, {k: v for k, v in old.items() if k not in cloud}


def cell(text):
    return str(text).replace("|", "\\|").replace("\n", " ")


def report_text(sha, today, ghes, missing, failures, old):
    out = [
        "A GraphQL document that ngt sends is not valid on a GitHub host, or asks",
        "what GitHub marks deprecated (NEX-193, #697). A host refuses the whole",
        "query that names a field it does not have: the feature that sends it",
        "fails there. A deprecated field goes later.",
        "",
        f"Schemas: github/docs `{sha}` (`src/graphql/data`), {today}.",
        f"Supported GHES versions: {', '.join(ghes)}.",
    ]
    out += [f"Not checked: {h} (no schema yet)." for h in missing]
    if failures:
        out += [
            "",
            "| Document | Host | Line | Error |",
            "|---|---|---|---|",
        ]
        for stem, host, line, message in failures:
            out.append(f"| `{stem}` | {host} | {line} | {cell(message)} |")
        out += [
            "",
            "Build the query for that host without the field (see `Queries` in",
            "`crates/github/src/lib.rs`), or stop sending it there.",
        ]
    if old:
        out += [
            "",
            "Deprecated:",
            "",
            "| Document | Asks | Line | Hosts | GitHub's reason |",
            "|---|---|---|---|---|",
        ]
        for (stem, name), (line, reason, hosts) in sorted(old.items()):
            out.append(f"| `{stem}` | `{name}` | {line} | {', '.join(hosts)} | {cell(reason)} |")
        out += [
            "",
            "Ask what the reason names in place of it, on the hosts that have it.",
        ]
    out.append("")
    return "\n".join(out)


if __name__ == "__main__":
    try:
        main()
    except urllib.error.HTTPError as e:
        raise SystemExit(f"cannot read github/docs: {e} ({e.url})")
    except OSError as e:
        raise SystemExit(f"cannot read github/docs: {e}")
