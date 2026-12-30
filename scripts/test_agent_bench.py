"""Tests for the agent benchmark's checker (scripts/agent_bench.py)."""

import tempfile
import unittest
from pathlib import Path

import agent_bench as bench


def expected():
    q = bench.load_questions()
    return q, {item["id"]: item["answer"] for item in q["questions"]}


class Score(unittest.TestCase):
    def test_the_expected_answers_are_all_right(self):
        q, answers = expected()
        rows = bench.score(q, answers)
        self.assertEqual([r["result"] for r in rows], ["right"] * len(q["questions"]))
        self.assertGreaterEqual(len(rows), 8)

    def test_forms_of_the_same_answer_are_right(self):
        q, answers = expected()
        answers["q01"] = "7"
        answers["q02"] = "https://github.com/Ochre_Labs/infra/pull/311"
        answers["q06"] = "@Lena-Ochre"
        answers["q08"] = list(reversed(answers["q08"]))
        answers["q09"] = "`Test (Linux)`"
        rows = {r["id"]: r["result"] for r in bench.score(q, answers)}
        for qid in ["q01", "q02", "q06", "q08", "q09"]:
            self.assertEqual(rows[qid], "right", qid)

    def test_a_wrong_or_missing_answer_is_not_right(self):
        q, answers = expected()
        answers["q03"] = "ochre_labs/web-app#9921"
        answers["q08"] = answers["q08"][:1]
        answers["q10"] = True
        del answers["q11"]
        rows = {r["id"]: r["result"] for r in bench.score(q, answers)}
        self.assertEqual(rows["q03"], "wrong")
        self.assertEqual(rows["q08"], "wrong")
        self.assertEqual(rows["q10"], "wrong")
        self.assertEqual(rows["q11"], "missing")

    def test_refused_reads_are_counted_from_the_log(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(bench.refused_reads(d), 0)
            logs = Path(d) / "state" / "logs"
            logs.mkdir(parents=True)
            (logs / "gic.log").write_text('a code="auth"\nb code="auth"\nc code="other"\n')
            self.assertEqual(bench.refused_reads(d), 2)


if __name__ == "__main__":
    unittest.main()
