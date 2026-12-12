"""Measure all report routes against an archived -rich fixture on a fresh API process."""

import argparse
from datetime import date, timedelta
from http.client import HTTPConnection
import json
from pathlib import Path
import random
from time import perf_counter_ns
from urllib.parse import urlencode

SITE = "history-a.bench.test"
ROOT = f"/api/v1/sites/{SITE}/"
DIMENSIONS = """channels sources referrers campaigns campaign_sources campaign_media
campaign_content campaign_terms pages entry_pages exit_pages countries regions cities
browsers operating_systems devices events""".split()
VISIBLE = "channels countries browsers campaigns events".split()


def cases(end):
    period = {"from": end - timedelta(days=30), "to": end, "interval": "day"}
    yield "overview", "/api/v1/overview", period
    yield "stats.day", ROOT + "stats", period
    yield "stats.hour", ROOT + "stats", period | {"interval": "hour"}
    yield "dashboard", ROOT + "dashboard", period
    yield "dashboard.count", ROOT + "dashboard", period | {"measure": "count"}
    for section in DIMENSIONS + ["all", "visible"]:
        for measure in ("count", "visitors"):
            query = period | dict(section=section, measure=measure, include_funnels="false")
            yield f"{section}.{measure}", ROOT + "breakdowns", query
    yield "all.funnels", ROOT + "breakdowns", period | {"include_funnels": "true"}


def fetch(client, url, expected_cache=None):
    start = perf_counter_ns()
    client.request("GET", url)
    response = client.getresponse()
    body = response.read()
    elapsed = round((perf_counter_ns() - start) / 1e6, 3)
    cache = response.getheader("X-Bucketstream-Report-Cache")
    if response.status != 200 or cache != expected_cache:
        raise ValueError((url, response.status, cache, body[:160]))
    return elapsed, json.loads(body), len(body), response.getheader("X-Bucketstream-Archive-Cache")


def validate(name, body, events):
    checks = {}
    if name in ("overview", "dashboard", "dashboard.count", "stats.day", "stats.hour"):
        stats = body.get("stats", body)
        if name == "overview":
            stats = next(row for row in body["reports"] if row["site"] == SITE)
        checks = {key: stats[key] for key in ("events", "pageviews", "unique_visitors", "total_visits")}
        if list(checks.values()) != [events, events * 9 // 10, events // 2, events // 2]:
            raise ValueError((name, checks))
        if sum(row["events"] for row in stats["series"]) != events:
            raise ValueError(f"{name} series total")
        if name not in ("dashboard", "dashboard.count"):
            return checks
        body = body["breakdowns"]
    section = name.split(".")[0]
    expected = DIMENSIONS if section in ("all", "dashboard") else VISIBLE if section == "visible" else [section]
    sections = body["sections"]
    if set(expected) != set(sections) or not all(sections.values()):
        raise ValueError((name, {key: len(rows) for key, rows in sections.items()}))
    for key, rows in sections.items():
        total = sum(row["count"] for row in rows)
        if key != "pages" and not key.endswith("_pages"):
            target = events // 10 if key == "events" else events * 9 // 10
            if total != target:
                raise ValueError((name, key, total, target))
        has_visitors = not name.endswith(".count") and key not in ("entry_pages", "exit_pages", "events")
        if any((row["visitors"] is not None) != has_visitors for row in rows):
            raise ValueError((name, key, "visitor mode"))
    checks["rows"] = {key: len(rows) for key, rows in sections.items()}
    checks["accuracy"] = body["visitor_count_accuracy"]
    if body.get("funnels"):
        checks["funnel"] = body["funnels"][0]["reached"]
    return checks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--address", default="127.0.0.1:8081")
    parser.add_argument("--to", type=date.fromisoformat, required=True, help="exclusive UTC date")
    parser.add_argument("--events", type=int, default=1_000_000, help="multiple of ten, two events per visitor")
    parser.add_argument("--trial", type=int, default=1)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    client = HTTPConnection(args.address, timeout=120)
    jobs = list(cases(args.to))
    random.Random(args.trial).shuffle(jobs)
    errors = 0
    with args.output.open("x") as out:
        for name, path in [("sites", "/api/v1/sites"), ("tracking-setup", "/api/v1/tracking-setup"),
                           ("favicon-config", "/api/v1/favicon-config"), ("realtime", ROOT + "realtime")]:
            times = [fetch(client, path)[0] for _ in range(11)]
            print(json.dumps(dict(trial=args.trial, name=name, direct_ms=times)), file=out, flush=True)
        for name, path, params in jobs:
            url = path + "?" + urlencode(params)
            record = dict(trial=args.trial, name=name, url=url)
            try:
                first, payload, size, archive = fetch(client, url, "MISS")
                record.update(first_ms=first, bytes=size, archive=archive)
                warm, refreshed, _, _ = fetch(client, url + "&refresh=true", "MISS")
                record["refresh_ms"] = warm
                hits = []
                for _ in range(7):
                    ms, cached, _, _ = fetch(client, url, "HIT")
                    hits.append(ms)
                    if cached != refreshed:
                        raise ValueError("cache content changed")
                record["hits_ms"] = hits
                record.update(validate(name, payload, args.events))
                validate(name, refreshed, args.events)
                print(name, first, warm, flush=True)
            except (ValueError, OSError, KeyError) as error:
                record["error"] = str(error)
                errors += 1
                print(name, error, flush=True)
            print(json.dumps(record), file=out, flush=True)
    client.close()
    if errors:
        raise SystemExit(f"{errors} failed report checks")


if __name__ == "__main__":
    main()
