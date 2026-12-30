import unittest
from datetime import date

import metrics


def got(views=(), id=1):
    return {
        "id": id, "stars": 1, "forks": 0, "clones": [], "referrers": [],
        "paths": [], "downloads": {},
        "views": [
            {"timestamp": f"{d}T00:00:00Z", "count": c, "uniques": u}
            for d, c, u in views
        ],
    }


class Metrics(unittest.TestCase):
    def test_a_day_grows_and_never_shrinks_or_goes(self):
        store = metrics.add({}, got([("2027-01-01", 5, 2)]), date(2027, 1, 1))
        metrics.add(store, got([("2027-01-01", 9, 3)]), date(2027, 1, 2))
        metrics.add(store, got([("2027-01-01", 4, 1)]), date(2027, 1, 14))
        metrics.add(store, got([("2027-01-20", 1, 1)]), date(2027, 1, 20))
        self.assertEqual(store["views"]["2027-01-01"], {"count": 9, "uniques": 3})

    def test_another_repository_is_refused(self):
        store = metrics.add({}, got(), date(2027, 1, 1))
        with self.assertRaises(SystemExit):
            metrics.add(store, got(id=2), date(2027, 1, 2))

    def test_the_report_names_the_days_no_read_saw(self):
        store = metrics.add({}, got(), date(2027, 1, 1))
        # The read of the 14th sees the 1st to the 14th.
        metrics.add(store, got(), date(2027, 1, 14))
        self.assertEqual(metrics.uncovered(store, date(2027, 1, 14)), [])
        # The read of the 29th starts at the 16th.
        metrics.add(store, got(), date(2027, 1, 29))
        self.assertEqual(
            metrics.uncovered(store, date(2027, 1, 29)),
            [date(2027, 1, 14), date(2027, 1, 15)],
        )

    def test_a_week_no_read_saw_whole_is_not_a_zero(self):
        # The read of Wednesday the 20th sees from Thursday the 7th.
        store = metrics.add({}, got([("2027-01-12", 3, 1)]), date(2027, 1, 20))
        rows = metrics.report(store, date(2027, 1, 20)).split("\n")[1:4]
        self.assertEqual([r[:10] for r in rows], ["2027-01-04", "2027-01-11", "2027-01-18"])
        self.assertEqual(["not known" in r for r in rows], [True, False, False])


if __name__ == "__main__":
    unittest.main()
