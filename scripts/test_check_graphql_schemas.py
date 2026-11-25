"""Tests of check_graphql_schemas.py with a small schema (#697).

Run: python -m unittest discover -s scripts -p "test_*.py"
Needs graphql-core (scripts/requirements-graphql.txt). No network.
"""

import unittest

from graphql import build_schema, parse

import check_graphql_schemas as check

SCHEMA = build_schema(
    """
    type Query { pullRequest(number: Int!, old: Boolean @deprecated(reason: "No longer read.")): PullRequest }
    type PullRequest {
      title: String
      comments(order: Order): [Comment]
    }
    type Comment {
      body: String
      databaseId: Int @deprecated(reason: "Use `fullDatabaseId` instead. Removal on 2024-07-01 UTC.")
      fullDatabaseId: String
    }
    enum Order { NEWEST OLDEST @deprecated(reason: "Ask NEWEST.") }
    """
)


class Deprecated(unittest.TestCase):
    def test_a_document_that_asks_nothing_deprecated_gives_nothing(self):
        doc = parse("query { pullRequest(number: 1) { title comments(order: NEWEST) { body fullDatabaseId } } }")
        self.assertEqual(check.deprecated(SCHEMA, doc), [])

    def test_a_deprecated_field_argument_and_enum_value_are_named_with_their_reason(self):
        doc = parse(
            "query {\n"
            "  pullRequest(number: 1, old: true) {\n"
            "    comments(order: OLDEST) {\n"
            "      databaseId\n"
            "    }\n"
            "  }\n"
            "}\n"
        )
        self.assertEqual(
            check.deprecated(SCHEMA, doc),
            [
                (2, "Query.pullRequest(old:)", "No longer read."),
                (3, "Order.OLDEST", "Ask NEWEST."),
                (4, "Comment.databaseId", "Use `fullDatabaseId` instead. Removal on 2024-07-01 UTC."),
            ],
        )

    def test_the_report_has_one_row_for_all_hosts_of_a_deprecated_field(self):
        old = {("all.pr", "Comment.databaseId"): [4, "Use a|b.", ["github.com", "GHES 3.21"]]}
        text = check.report_text("0" * 40, "2026-11-25", ["3.21"], [], [], old)
        self.assertIn("| `all.pr` | `Comment.databaseId` | 4 | github.com, GHES 3.21 | Use a\\|b. |", text)
        self.assertNotIn("| Document | Host | Line | Error |", text)

    def test_only_a_deprecation_on_a_cloud_host_goes_into_the_report(self):
        cloud = ("all.pr", "Comment.databaseId")
        server = ("server.search", "SearchType.ISSUE_ADVANCED")
        old = {cloud: [4, "Gone soon.", ["github.com", "GHES 3.19"]], server: [2, "Later.", ["GHES 3.19"]]}
        self.assertEqual(check.cloud_deprecations(old), ({cloud: old[cloud]}, {server: old[server]}))


if __name__ == "__main__":
    unittest.main()
