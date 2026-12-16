"""Run with python3 -B -m unittest discover -s scripts."""

import datetime as dt
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit

import cleanup_checkpoints as gc


ARCHIVE = "s3://bucket/events/"
PREFIX = "events/_bucketstream/catalog-v1/chunks/"
LIVE = "a" * 64
SAVED = "b" * 64
STALE = "c" * 64
RECENT = "d" * 64


def manifest(chunk):
    return json.dumps(
        {"format": 1, "archive": ARCHIVE, "catalog_bytes": 32768, "chunks": [chunk]}
    ).encode()


def entry(name, age=30):
    timestamp = dt.datetime.now(dt.timezone.utc) - dt.timedelta(days=age)
    return {"Key": PREFIX + name, "LastModified": timestamp.isoformat()}


@patch.dict(
    "os.environ",
    BUCKETSTREAM_S3_URI=ARCHIVE,
    BUCKETSTREAM_S3_ENDPOINT="https://storage.invalid",
)
class CleanupTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.directory = Path(scratch.name)
        self.backup = self.directory / "backup.json"
        self.backup.write_bytes(manifest(SAVED))
        journal = {
            "archive": ARCHIVE,
            "publishing": None,
            "published": hashlib.sha256(manifest(LIVE)).hexdigest(),
        }
        (self.directory / "catalog-checkpoint.json").write_text(json.dumps(journal))
        self.deleted = []
        self.head = "head"
        self.versioning = {}
        self.objects = [
            entry(LIVE),
            entry(SAVED),
            entry(STALE),
            entry(RECENT, 1),
            entry("other"),
        ]
        mock = patch.object(gc.subprocess, "run", side_effect=self.request)
        self.addCleanup(mock.stop)
        mock.start()

    def request(self, args, **kwargs):
        operation = args[args.index("s3api") + 1]
        if operation == "get-bucket-versioning":
            response = self.versioning
        elif operation == "get-object":
            Path(args[-1]).write_bytes(manifest(LIVE))
            response = {"ETag": "head"}
        elif operation == "list-objects-v2":
            if "--continuation-token" in args:
                response = {"Contents": self.objects[:1]}
            else:
                response = {
                    "Contents": self.objects[1:],
                    "IsTruncated": True,
                    "NextContinuationToken": "second",
                }
        elif operation == "head-object":
            response = {"ETag": self.head}
        elif operation == "delete-objects":
            payload = json.loads(Path(urlsplit(args[-1]).path).read_text())
            self.deleted.extend(row["Key"] for row in payload["Objects"])
            response = {}
        else:
            self.fail(operation)
        return subprocess.CompletedProcess(args, 0, json.dumps(response).encode())

    def test_embedded_history_is_protected(self):
        head = json.loads(manifest(LIVE))
        head["previous"] = [json.loads(manifest(SAVED))]
        self.assertEqual(gc.references(json.dumps(head), ARCHIVE), {LIVE, SAVED})

    def test_only_old_unreferenced_chunks_across_all_pages_are_removed(self):
        gc.cleanup(self.directory, [self.backup], False)
        self.assertEqual(self.deleted, [])
        gc.cleanup(self.directory, [self.backup], True)
        self.assertEqual(self.deleted, [PREFIX + STALE])

    def test_incomplete_inventory_or_changed_manifest_blocks_deletion(self):
        self.head = "replaced"
        with self.assertRaisesRegex(ValueError, "changed"):
            gc.cleanup(self.directory, [], True)
        self.head = "head"
        self.objects.pop(0)
        with self.assertRaisesRegex(ValueError, "missing"):
            gc.cleanup(self.directory, [], True)
        self.assertEqual(self.deleted, [])

    def test_unsupported_bucket_or_bad_backup_blocks_deletion(self):
        self.versioning = {"Status": "Suspended"}
        with self.assertRaisesRegex(ValueError, "unversioned"):
            gc.cleanup(self.directory, [], True)
        self.versioning = {}
        self.backup.write_bytes(manifest("invalid"))
        with self.assertRaisesRegex(ValueError, "Invalid"):
            gc.cleanup(self.directory, [self.backup], True)
        self.assertEqual(self.deleted, [])


if __name__ == "__main__":
    unittest.main()
