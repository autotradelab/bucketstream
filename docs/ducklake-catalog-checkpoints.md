# DuckLake catalog checkpoints

Run one writer per archive prefix. The collector returns `202` after committing
events to temporary SQLite storage. By default the archive worker flushes
every 30 seconds or when 32,768 events are pending, whichever comes first,
and publishes a catalog checkpoint to S3. A replacement
with empty storage restores the last published checkpoint. Losing local
storage discards any newer events. The window can grow during an outage.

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

## Upgrade an existing deployment

**Archive format change.** For a pre-hourly archive, drain the previous writer using its original version. Preserve its data directory and S3 objects. Use a fresh data directory and a new S3 archive prefix for this release. There is no automatic conversion. The following storage instructions apply only to deployments already using the new schema.

The local SQLite spool may contain accepted events that the writer has
yet to archive. Verify that the backlog has drained before switching.

If you ran commit `deb37fe`, let that version finish replaying its S3
ingest journal and publish a checkpoint before switching versions. This
version reads the published catalog and ignores any remaining journal objects.

1. Pause incoming events. Let the old writer finish its backlog and stop it
   cleanly. Keep its data directory, including SQLite and DuckLake WAL files,
   and preserve the matching bucket. If the old writer is already stopped,
   keep its original volume for the next step. Avoid long-lived backups of
   the daily `visitor-key`.
2. Upgrade with the **original data
   directory mounted**, the original archive prefix and checkpoints enabled.
   Keep traffic paused. Use the same Compose project or Helm release and
   namespace. Never start the replacement alongside the old process.
3. Wait for readiness and a successful archive drain. Verify that SQLite
   `pending` is empty, the remote `_bucketstream/catalog-v1/latest.json`
   watermark covers the last accepted sequence and the expected report
   totals are present. Stop if publication fails or the histories disagree.
4. Stop the upgraded writer cleanly. To switch to ephemeral storage, keep
   the old volume offline and start a single replacement with empty local
   storage. Check the same report totals before resuming traffic. Once S3
   advances, do not restart a stale volume.

**Compose.** For the old RustFS demo, save this as `compose.legacy.yaml`
and run `docker compose -f compose.yaml -f compose.legacy.yaml up --build --wait`
in step 2. Substitute the exact existing volume name from the old API
container's mounts. Marking it external prevents Compose from silently
creating an empty replacement. Keep the RustFS `objects` volume. Use
`docker compose down` without `--volumes` and omit the extra file for step 4.

```yaml
services:
  bucketstream:
    volumes:
      - old-data:/var/lib/bucketstream
volumes:
  old-data:
    external: true
    name: REPLACE_WITH_EXISTING_VOLUME_NAME
```

**Helm.** For a PVC-backed release set `persistence.ephemeral: false`
and retain the old claim settings for step 2. Switching an existing
StatefulSet to `emptyDir` requires a controlled workload replacement.
See the [Helm upgrade instructions](../charts/bucketstream/README.md#storage-upgrades).

**Legacy mode.** Only installations retaining both the local catalog and
SQLite spool can use `BUCKETSTREAM_DUCKLAKE_CHECKPOINTS=false`. This disables
catalog publication. Losing the volume in this mode also loses the catalog.
Both supplied Compose files explicitly enable checkpoints.

## Restart and recovery

Each catalog copy is split into 32 KiB content-addressed chunks. The collector uploads the
changed chunks, then publishes the manifest with a conditional S3 write.
On an empty disk it downloads the latest manifest, verifies each chunk,
and restores the catalog before opening DuckLake. It seeds the fresh
spool from the archive watermark.

A fresh spool rebuilds the retry index and live counts. Active sessions and
the current daily visitor key stay local. On an empty disk, the next event
from the same browser can count as a new visitor and start a new visit even
within the same UTC day. An explicit visitor ID remains stable if sent again,
but its inferred session restarts. Session breaks can split a funnel and
change its traffic attribution. Existing installations retaining their data
directory also retain session state and the current daily key.

If catalog publication fails, the collector keeps the pending rows and
retries publication on the next drain. Keep the same local files to retry after a restart. A restore fails closed if archive files exist but there is
no local catalog or usable S3 checkpoint.

The checkpoint path uses one archive writer. The manifest tracks both the
ingest sequence and the DuckLake snapshot ID, so retention and compaction
can publish changes at the same ingest sequence. The writer publishes
again after snapshot expiration and before deleting eligible Parquet
objects. If publication fails, deletion waits. DuckLake keeps the
seven-day snapshot expiration window and the two-day file cleanup grace
period. Older catalog backups can require files beyond those protected
by the latest checkpoint. S3 lifecycle policies and outside maintenance
must preserve the files needed by any backup you intend to restore.

The local `catalog-checkpoint.json` lineage record binds the data directory to an
exact S3 manifest. Keep it with the DuckLake catalog, WAL and SQLite spool.
Before publishing, the writer durably records the digests of the current and
proposed manifests. A restart can reconcile either result of an interrupted
upload. After confirmation only the new digest is accepted. This also
prevents a superseded volume from silently replacing a newer checkpoint.

On the first upgrade of a volume without a lineage record, Bucketstream temporarily
downloads the published catalog. It checks that the local catalog contains
the same latest published snapshot, including the snapshot timestamp, and
that the published active data files existed on that snapshot locally.
Allow room for one additional catalog. If the histories disagree, stop all
writers and preserve both copies. Check the old volume for pending rows
and unpublished commits before choosing a recovery point. To resume from
S3, start on an empty directory and retain the old volume separately for
reconciliation. Deleting the lineage record or copying only the old spool risks
losing or miscounting accepted events.

The worker starts its next flush interval before it drains the current
batch. Each pass stops at the SQLite sequence it sampled so that maintenance
can run even under continuous load. Shutdown waits for the spool writer
before sampling the final sequence. A maintenance operation that runs past
the deadline can delay a flush. The temporary catalog copy needs space alongside the active
catalog, WAL, spool and query spill.

## Remove obsolete catalog chunks

By default the writer keeps the last **three successful catalog publications**.
Set `BUCKETSTREAM_CHECKPOINT_KEEP` to an integer from 1 to 32. A value of 1
keeps only the current checkpoint. Changes take effect at the next publication.
The conditional write to `latest.json` includes the older manifests in
`previous`, newest first. The writer drops the oldest entries first if the
manifest would exceed 32 MiB. A failed publication does not rotate history.

At startup and after publication, the single archive writer scans
`_bucketstream/catalog-v1/chunks/` in pages of 500. It checks the current
manifest before deleting chunks that no retained publication references,
regardless of age. Cleanup requires list, read and delete permissions.
Failures are logged and retried. Versioned buckets can retain noncurrent
object versions. Never use blanket expiration on live chunks.

Recovery loads the newest checkpoint. Older entries preserve catalog data,
including potentially sensitive inlined rows, and do not pin Parquet files
against DuckLake cleanup. For independent backups, copy the manifests,
chunks and corresponding Parquet files together. Set
`BUCKETSTREAM_CHECKPOINT_GC=false` **before upgrading** if external manifests
depend on the original chunks. Use only one writer and stop it before
restoring an older backup.

### Optional offline cleanup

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
catalogs and the production S3 endpoint are outside this run.
