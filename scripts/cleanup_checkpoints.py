"""Offline, opt-in garbage collection of unreferenced Bucketstream catalog chunks."""

import argparse
import datetime as dt
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import urlsplit


DIGEST = re.compile("[0-9a-f]{64}")
GRACE = dt.timedelta(days=7)


def references(data, archive):
    manifest = json.loads(data)
    protected = set()
    for entry in [manifest, *manifest.get("previous", [])]:
        protected.update(checkpoint_chunks(entry, archive))
    return protected


def checkpoint_chunks(manifest, archive):
    chunks = manifest["chunks"]
    size = manifest["catalog_bytes"]
    if not (
        manifest["format"] == 1
        and manifest["archive"] == archive
        and size > 0
        and isinstance(chunks, list)
        and len(chunks) == (size + 32767) // 32768
        and all(DIGEST.fullmatch(digest) for digest in chunks)
    ):
        raise ValueError("Invalid checkpoint or wrong archive")
    return set(chunks)


def candidates(objects, prefix, protected, now):
    missing = protected.copy()
    stale = []
    for obj in objects:
        key = obj["Key"]
        digest = key.removeprefix(prefix)
        if not key.startswith(prefix) or not DIGEST.fullmatch(digest):
            continue
        if digest in protected:
            missing.discard(digest)
            continue
        modified = dt.datetime.fromisoformat(obj["LastModified"].replace("Z", "+00:00"))
        if modified < now - GRACE:
            stale.append(key)
    if missing:
        raise ValueError("At least one referenced checkpoint chunk is missing")
    return stale


def cleanup(directory, retained, apply):
    archive = os.environ["BUCKETSTREAM_S3_URI"]
    uri = urlsplit(archive)
    path = uri.path.strip("/")
    if uri.scheme != "s3" or not uri.netloc or not path or uri.query or uri.fragment:
        raise ValueError("Expected an s3://bucket/prefix/ archive")
    prefix = f"{path}/_bucketstream/catalog-v1/"
    endpoint = os.environ["BUCKETSTREAM_S3_ENDPOINT"]

    def s3(operation, *arguments):
        result = subprocess.run(
            [
                "aws",
                "--endpoint-url",
                endpoint,
                "--output",
                "json",
                "--no-paginate",
                "s3api",
                operation,
                "--bucket",
                uri.netloc,
                *arguments,
            ],
            check=True,
            stdout=subprocess.PIPE,
            env={**os.environ, "AWS_PAGER": ""},
        )
        return json.loads(result.stdout or b"{}")

    def objects():
        continuation = []
        while True:
            page = s3("list-objects-v2", "--prefix", prefix + "chunks/", *continuation)
            yield from page.get("Contents", [])
            if not page.get("IsTruncated"):
                break
            continuation = ["--continuation-token", page["NextContinuationToken"]]

    if s3("get-bucket-versioning").get("Status"):
        raise ValueError("This command requires an unversioned bucket")
    journal = json.loads((directory / "catalog-checkpoint.json").read_bytes())
    latest = prefix + "latest.json"
    with tempfile.TemporaryDirectory() as scratch:
        output = Path(scratch) / "manifest.json"
        etag = s3("get-object", "--key", latest, str(output))["ETag"]
        data = output.read_bytes()
    if (
        journal["archive"] != archive
        or journal["publishing"] is not None
        or journal["published"] != hashlib.sha256(data).hexdigest()
    ):
        raise ValueError("Local journal and S3 must agree on a completed publication")
    protected = references(data, archive)
    for filename in retained:
        protected.update(references(filename.read_bytes(), archive))
    stale = candidates(
        objects(), prefix + "chunks/", protected, dt.datetime.now(dt.timezone.utc)
    )
    print(
        f"{len(stale)} unreferenced chunks older than seven days. {len(protected)} protected."
    )
    if not apply:
        print("Dry run. No changes.")
        return
    for start in range(0, len(stale), 500):
        if s3("head-object", "--key", latest)["ETag"] != etag:
            raise ValueError(
                "Checkpoint changed during cleanup. Stop all archive writers."
            )
        batch = [{"Key": key} for key in stale[start : start + 500]]
        with tempfile.TemporaryDirectory() as scratch:
            request = Path(scratch) / "delete.json"
            request.write_text(json.dumps({"Objects": batch, "Quiet": True}))
            result = s3("delete-objects", "--delete", request.as_uri())
        if result.get("Errors"):
            raise RuntimeError("Some chunk deletions failed. Check S3 permissions.")
    print(f"Removed {len(stale)} chunks.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--retain-manifest",
        type=Path,
        action="append",
        default=[],
        help="Protect a saved catalog manifest, repeat for additional backups",
    )
    parser.add_argument(
        "--delete-after-stopping-writers",
        action="store_true",
        help="Confirm all writers and restores are stopped and delete stale chunks",
    )
    args = parser.parse_args()
    directory = Path(os.environ["BUCKETSTREAM_DATA_DIR"])
    with (directory / "bucketstream.lock").open("r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        cleanup(directory, args.retain_manifest, args.delete_after_stopping_writers)


if __name__ == "__main__":
    main()
