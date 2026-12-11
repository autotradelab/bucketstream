# DuckLake catalog checkpoints

Bucketstream uses DuckDB to run SQL and as DuckLake's embedded catalog
database. DuckLake puts raw event files in Parquet under the configured S3
archive URI. Its DuckDB catalog stores the table layout, active file
references, snapshots and any inlined rows. A DuckLake snapshot is a commit
record in that catalog and supports time travel while the catalog and its
referenced files exist.

The DuckLake backup guide recommends a consistent catalog backup together
with preservation of the corresponding data files. Bucketstream copies the
attached DuckLake metadata database with `COPY FROM DATABASE`. The archive
worker runs the copy after the DuckLake transaction commits and before it
reclaims the corresponding pending events from SQLite. The bootstrap path
also publishes the current catalog before starting the collector when a
backup needs to be established.

[DuckLake backup and recovery](https://ducklake.select/docs/stable/duckdb/guides/backups_and_recovery) ·
[DuckLake snapshots](https://ducklake.select/docs/stable/duckdb/usage/snapshots) ·
[DuckLake catalog configuration](https://ducklake.select/docs/stable/duckdb/usage/connecting)

Checkpoints are enabled by default. When upgrading an existing archive, start
Bucketstream with its current catalog volume attached so it can publish the
first checkpoint. Set `BUCKETSTREAM_DUCKLAKE_CHECKPOINTS=false` to opt out and
retain the local catalog across container replacements.

## Restart and recovery

Each catalog copy is split into 32 KiB content-addressed chunks. The collector uploads the
changed chunks, then publishes the manifest with a conditional S3 write.
On an empty disk it downloads the latest manifest, verifies each chunk,
and restores the catalog before opening DuckLake. It seeds the fresh
spool from the archive watermark.

If S3 publication fails while the volume is still attached, the collector
keeps the affected pending SQLite rows and retries publication on the next
drain. A fresh disk can recover through the last successful publication.
Events still in the spool or committed locally after that publication are
outside the recovery point. A restore fails closed if archive files exist
but there is no local catalog or usable S3 checkpoint.

The checkpoint path uses one archive writer. The manifest tracks both the
ingest sequence and the DuckLake snapshot ID, so retention and compaction
can publish changes at the same ingest sequence. The writer publishes
again after snapshot expiration and before deleting eligible Parquet
objects. If publication fails, deletion waits. DuckLake keeps the
seven-day snapshot expiration window and the two-day file cleanup grace
period. Older catalog backups can require files beyond those protected
by the latest checkpoint. S3 lifecycle policies and outside maintenance
must preserve the files needed by any backup you intend to restore.

The local `catalog-checkpoint.json` journal binds the data directory to an
exact S3 manifest. Keep it with the DuckLake catalog, WAL and SQLite spool.
Before publishing, the writer durably records the digests of the current and
proposed manifests. A restart can reconcile either result of an interrupted
upload. After confirmation only the new digest is accepted. This also
prevents a superseded volume from silently replacing a newer checkpoint.

On the first upgrade of a volume without a journal, Bucketstream temporarily
downloads the published catalog. It checks that the local catalog contains
the same latest published snapshot, including the snapshot timestamp, and
that the published active data files existed on that snapshot locally.
Allow room for one additional catalog. If the histories disagree, stop all
writers and preserve both copies. Check the old volume for pending rows
and unpublished commits before choosing a recovery point. To resume from
S3, start on an empty directory and retain the old volume separately for
reconciliation. Deleting the journal or copying only the old spool risks
losing or miscounting accepted events.

The worker starts its next flush interval before it drains the current
batch. Each pass stops at the SQLite sequence it sampled so that maintenance
can run even under continuous load. Shutdown waits for the spool writer
before sampling the final sequence. A maintenance operation that runs past
the deadline can delay a flush. The temporary catalog copy needs space alongside the active
catalog, WAL, spool and query spill.

## Remove obsolete catalog chunks

DuckLake retention removes rows from the active archive. Old checkpoint
chunks can still contain inlined data, including session and visitor IDs,
until you remove them. A blanket age rule can damage a current checkpoint
because unchanged chunks are reused.

For an unversioned bucket, stop **every** writer and restore operation using
the archive, including on other machines. Keep them stopped through cleanup.
Use a POSIX host with Python 3.9+ and the AWS CLI, with the same credentials,
`BUCKETSTREAM_S3_ENDPOINT`, `BUCKETSTREAM_S3_URI` and explicit
`BUCKETSTREAM_DATA_DIR` as the stopped writer. The command needs permission
to read bucket versioning, list the archive, read the latest manifest and
delete obsolete chunks. The file lock only protects the local directory.

Run the preview first. Supply `--retain-manifest path/to/saved-latest.json`
on **both** commands for every additional backup whose chunks must be kept.
The script knows only about the live manifest and these explicit copies.
Keep the corresponding Parquet objects separately for older backups.

```sh
python3 scripts/cleanup_checkpoints.py
python3 scripts/cleanup_checkpoints.py --delete-after-stopping-writers
```

The script checks the completed local journal, checks that all referenced
chunks appear in the inventory, and rechecks the live ETag before each
deletion batch. Only unreferenced chunks last written more than seven days
ago are eligible. Schedule this offline maintenance according to your
retention needs. Versioned buckets need a separate version-aware policy.

## Local trial

Run [the restart proof](development.md#verify-recovery) for a disposable
RustFS test of fresh-disk recovery, retry handling and stale-volume refusal.

## Earlier 30-second flush trial

The collector published checkpoints through sequences 3 and 4 exactly
30 seconds apart. After SIGKILL and replacement of the first disk, it
restored sequence 4 and reported four events and three pageviews. It
accepted one more event and automatically published sequence 5. A
second fresh 10 GB disk restored five events and three pageviews.

The trial passed against local RustFS with a small event fixture. Large
catalogs and the production S3 endpoint are outside this run. Production
keeps its existing catalog on the retained volume.
