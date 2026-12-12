"""Compare the dashboard APIs against equal DuckLake datasets on local MinIO."""

import argparse
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import time
from urllib.error import URLError
from urllib.parse import urlencode
from urllib.request import urlopen
import uuid

import boto3
import duckdb


ROOT = Path(__file__).resolve().parents[1]
DAY = 1796083200  # 2026-12-01 UTC
SITE = "example.com"
BUCKET = "schema-benchmark"
BASE_COLUMNS = "seq,event_id,site,host,name,path,received_second,details"


def fixture(data, prefix, typed, endpoint, s3):
    data.mkdir()
    with duckdb.connect() as db:
        db.execute(f"""LOAD httpfs; LOAD aws; LOAD ducklake;
            SET threads=2;
            CREATE SECRET bench (TYPE s3, PROVIDER credential_chain,
                ENDPOINT '{endpoint}', USE_SSL false, URL_STYLE 'path');
            ATTACH 'ducklake:{data / "catalog.duckdb"}' AS archive
                (DATA_PATH 's3://{BUCKET}/{prefix}/events/');
            CREATE TABLE archive.ingest_commits (last_seq BIGINT NOT NULL);
            CREATE TEMP TABLE stage (
                seq BIGINT, event_id VARCHAR, site VARCHAR, host VARCHAR, name VARCHAR,
                path VARCHAR, received_second BIGINT, details VARCHAR
            );""")
        if typed:
            db.execute((ROOT / "src/archive/sql/schema/events.sql").read_text())
        else:
            db.execute("""
            CREATE TABLE archive.events (
                seq BIGINT NOT NULL, event_id UUID NOT NULL, site VARCHAR NOT NULL,
                host VARCHAR NOT NULL, name VARCHAR NOT NULL, path VARCHAR NOT NULL,
                received_second BIGINT NOT NULL, details VARCHAR, visitor_id UUID
            ) WITH (data_inlining_row_limit=0);""")
        site = {
            "id": SITE,
            "host": SITE,
            "funnels": [
                {
                    "name": "signup",
                    "steps": [
                        {"kind": "page", "value": "/article/1"},
                        {"kind": "event", "value": "signup"},
                    ],
                }
            ],
        }
        s3.put_object(
            Bucket=BUCKET, Key=f"{prefix}/sites.json", Body=json.dumps([site]).encode()
        )
        archive = (
            (ROOT / "src/archive/sql/ingest/archive_events.sql").read_text()
            + "INSERT INTO archive.events BY NAME SELECT * FROM batch; DROP TABLE batch;"
            if typed
            else f"""
            INSERT INTO archive.events ({BASE_COLUMNS}, visitor_id)
            SELECT seq,event_id::UUID,site,host,name,path,received_second,details,
                   json_extract_string(details, '$.visitor_id')::UUID FROM stage"""
        )
        for batch in range(24):
            db.execute(f"""DELETE FROM stage;
                INSERT INTO stage
                SELECT seq, lpad(to_hex(seq), 32, '0')::UUID::VARCHAR, '{SITE}',
                       '{SITE}', CASE WHEN seq % 17 = 0 THEN 'signup' ELSE 'pageview' END,
                       '/article/' || (seq % 601), {DAY} + {batch // 4} * 86400 + seq % 82000,
                       json_object('visitor_id', lpad(to_hex(seq % 170001), 32, '0')::UUID,
                           'session_id', hash(seq // 5),
                           'channel', ['Direct','Referral','Search'][1 + seq % 3],
                           'source', ['Direct','Example','Google'][1 + seq % 3],
                           'browser', ['Chrome','Safari','Firefox'][1 + seq % 3],
                           'operating_system', ['Windows','macOS','Linux'][1 + seq % 3],
                           'device', ['Desktop','Mobile','Tablet'][1 + seq % 3],
                           'country', ['US','DE','FR'][1 + seq % 3],
                           'campaign', CASE WHEN seq % 7 = 0 THEN 'Launch ' || (seq % 189) END,
                           'referrer_host_recorded', true, 'referrer_host',
                           CASE WHEN seq % 3 = 1 THEN 'ref.example' END)
                FROM range({batch*50000+1}, {(batch+1)*50000+1}) t(seq);""")
            db.execute(archive)
        db.execute("INSERT INTO archive.ingest_commits VALUES (1200000)")
        return db.execute("""SELECT count(*),sum(data_file_size_bytes)
            FROM ducklake_list_files('archive','events')""").fetchone()


def request(port, route, query):
    url = f"http://127.0.0.1:{port}/api/v1/sites/{SITE}/{route}?{urlencode(query)}"
    start = time.perf_counter()
    with urlopen(url, timeout=90) as response:
        payload = json.load(response)
        elapsed_ms = (time.perf_counter() - start) * 1000
        return elapsed_ms, response.headers.get("X-Bucketstream-Report-Cache"), payload


def sample(binary, root, prefix, endpoint, query, route, log, port):
    local = log.with_suffix("")
    local.mkdir()
    shutil.copyfile(root / "catalog.duckdb", local / "catalog.duckdb")
    env = os.environ | {
        "BUCKETSTREAM_DATA_DIR": str(local),
        "BUCKETSTREAM_S3_ENDPOINT": f"http://{endpoint}",
        "BUCKETSTREAM_S3_URI": f"s3://{BUCKET}/{prefix}/events/",
        "BUCKETSTREAM_SITES_S3_URI": f"s3://{BUCKET}/{prefix}/sites.json",
        "BUCKETSTREAM_REPORT_AUTH": "off",
        "BUCKETSTREAM_FLUSH_SECONDS": "30",
        "BUCKETSTREAM_COMPACT_SECONDS": "0",
        "BUCKETSTREAM_DUCKLAKE_CHECKPOINTS": "false",
        "BUCKETSTREAM_BIND": f"127.0.0.1:{port-1}",
        "BUCKETSTREAM_DASHBOARD_BIND": f"127.0.0.1:{port}",
        "BUCKETSTREAM_DEVICE_RULES_DIR": str(ROOT / "vendor/device-detector/regexes"),
        "BUCKETSTREAM_REFERRER_RULES": str(
            ROOT / "vendor/snowplow-referer-parser/referers.yml"
        ),
    }
    cached_extensions = Path.home() / ".duckdb/extensions"
    (local / "extensions").symlink_to(cached_extensions)
    with log.open("w") as output:
        server = subprocess.Popen(
            [binary], env=env, cwd=ROOT, stdout=output, stderr=output
        )
    try:
        until = time.monotonic() + 30
        while True:
            try:
                with urlopen(f"http://127.0.0.1:{port-1}/healthz", timeout=1):
                    break
            except URLError:
                if server.poll() is not None or time.monotonic() > until:
                    raise RuntimeError(log.read_text())
                time.sleep(0.1)
        return [
            request(port, route, query | {"from": f"2026-11-30T23:59:{sec}Z"})
            for sec in (58, 59)
        ]
    finally:
        if server.poll() is None:
            server.terminate()
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--endpoint", default="127.0.0.1:19090")
    parser.add_argument("--pairs", type=int, default=3)
    args = parser.parse_args()
    args.output = args.output.resolve()
    args.output.mkdir()
    s3 = boto3.client(
        "s3", endpoint_url=f"http://{args.endpoint}", region_name="us-east-1"
    )
    if BUCKET not in {b["Name"] for b in s3.list_buckets()["Buckets"]}:
        s3.create_bucket(Bucket=BUCKET)
    run = uuid.uuid4().hex[:12]
    results = {"storage": {}, "samples": {}, "medians_ms": {}}
    variants = {"baseline": args.baseline.resolve(), "typed": args.candidate.resolve()}
    for label in variants:
        files, size = fixture(
            args.output / label, f"{run}-{label}", label == "typed", args.endpoint, s3
        )
        results["storage"][label] = {"files": files, "bytes": size}
    for report, route, extra in (
        ("headline", "stats", {"interval": "day"}),
        ("browser", "breakdowns", {"section": "browsers", "measure": "visitors"}),
        ("combined", "breakdowns", {"section": "all", "measure": "visitors"}),
    ):
        measurements = {label: {"cold": [], "warm": []} for label in variants}
        reference = {}
        for pair in range(args.pairs):
            order = tuple(variants) if pair % 2 == 0 else tuple(reversed(variants))
            for label in order:
                log = args.output / f"{report}-{label}-{pair}.log"
                queries = sample(
                    variants[label],
                    args.output / label,
                    f"{run}-{label}",
                    args.endpoint,
                    {"to": "2026-12-07"} | extra,
                    route,
                    log,
                    19093,
                )
                for temperature, (elapsed, cache, payload) in zip(
                    ("cold", "warm"), queries
                ):
                    assert cache == "MISS", (report, label, temperature, cache)
                    if report == "headline":
                        assert not payload.pop("approximate_visitors", False)
                    assert payload == reference.setdefault(temperature, payload), (
                        report,
                        label,
                        temperature,
                    )
                    measurements[label][temperature].append(round(elapsed, 2))
                print(report, label, [round(q[0], 2) for q in queries], flush=True)
        results["samples"][report] = measurements
        results["medians_ms"][report] = {
            label: {
                temperature: statistics.median(times)
                for temperature, times in series.items()
            }
            for label, series in measurements.items()
        }
        if report == "headline":
            reference = reference["cold"]
            assert reference["events"] == 1200000
            assert reference["pageviews"] == 1200000 - 1200000 // 17
            results["headline_counts"] = {
                key: reference[key] for key in ("events", "pageviews")
            }
        (args.output / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
