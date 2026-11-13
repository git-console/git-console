#!/usr/bin/env python3
"""Summarize the stored preview samples, in milliseconds."""
import csv
import math
import json
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def percentile(values, fraction):
    return sorted(values)[max(0, math.ceil(len(values) * fraction) - 1)]


def timings(rows, start, end):
    values = [
        (int(row[end]) - int(row[start])) / 1000
        for row in rows
        if row[start] and row[end]
    ]
    return statistics.median(values), percentile(values, .95), percentile(values, .99)


def main():
    with (ROOT / 'journey.csv').open() as data:
        rows = list(csv.DictReader(data))
    assert not [r for r in rows if r['superseded'] != 'true' and not r['shown_us']], 'an unreplaced selection was not shown'
    summaries = json.loads((ROOT / 'summaries.json').read_text())
    assert all(s['stale_displays'] == 0 for s in summaries), 'a stale preview appeared'
    print('| Variant | Scenario | Samples | Key to shown median / p95 / p99 | Read to arrived median / p95 / p99 |')
    print('|---|---|---:|---|---|')
    for variant in ['baseline', 'read']:
        for scenario in ['idle_settled', 'burst_settled']:
            selected = [row for row in rows if row['variant'] == variant and row['scenario'] == scenario]
            key = ' / '.join(f'{v:.3f}' for v in timings(selected, 'key_us', 'shown_us'))
            read = ' / '.join(f'{v:.3f}' for v in timings(selected, 'cmd_us', 'arrived_us'))
            print(f'| {variant} | {scenario} | {len(selected)} | {key} | {read} |')
    with (ROOT / 'frames.csv').open() as data:
        rows = list(csv.DictReader(data))
    print('\n| Variant | Median of run medians | Median of run p99s |')
    print('|---|---:|---:|')
    for variant in ['read', 'final']:
        selected = [row for row in rows if row['variant'] == variant]
        median = statistics.median(float(row['median_ms']) for row in selected)
        p99 = statistics.median(float(row['p99_ms']) for row in selected)
        print(f'| {variant} | {median:.3f} | {p99:.3f} |')


if __name__ == '__main__':
    main()
