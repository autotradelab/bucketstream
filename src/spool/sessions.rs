//! Assign sessions and retain the acquisition data from the landing event.
use super::encode;
use crate::{
    config::{SESSION_IDLE_SECONDS, UTC_DAY_SECONDS},
    model::{Event, UnixSecond},
    telemetry::{Acquisition, Details},
};
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(super) fn infer_session(
    tx: &Transaction<'_>,
    event: &Event,
    telemetry: &mut Details,
    daily_visitor: Option<Uuid>,
) -> rusqlite::Result<()> {
    let explicit_visitor = telemetry.visitor_id;
    telemetry.visitor_id = explicit_visitor.or(daily_visitor);
    if telemetry.session_id.is_some() {
        return Ok(());
    }
    if let Some(visitor) = explicit_visitor {
        let mut key = Sha256::new();
        key.update(b"bucketstream explicit visitor session v1\0");
        key.update(event.site.as_str().as_bytes());
        key.update([0]);
        key.update(event.host.as_str().as_bytes());
        key.update([0]);
        key.update(event.received.0.div_euclid(UTC_DAY_SECONDS).to_be_bytes());
        key.update(visitor.as_bytes());
        assign_session(tx, &key.finalize(), event.received, telemetry)?;
    } else if let Some(visitor) = daily_visitor {
        assign_session(tx, visitor.as_bytes(), event.received, telemetry)?;
    }
    Ok(())
}

pub(super) fn assign_session(
    tx: &Transaction<'_>,
    visitor: &[u8],
    received: UnixSecond,
    telemetry: &mut Details,
) -> rusqlite::Result<()> {
    let existing = tx.prepare_cached(
        "SELECT session_id, acquisition FROM active_sessions WHERE visitor_id = ?1 AND last_seen > ?2",
    )?
    .query_row(params![visitor, received.0 - SESSION_IDLE_SECONDS], |row| {
        let session = u64::from_be_bytes(row.get(0)?);
        let acquisition: String = row.get(1)?;
        let acquisition: Acquisition = serde_json::from_str(&acquisition)
            .map_err(|error| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(error)))?;
        Ok((session, acquisition))
    })
    .optional()?;
    if let Some((session, acquisition)) = existing
        && !telemetry.acquisition.starts_new_campaign(&acquisition)
    {
        tx.prepare_cached(
            "UPDATE active_sessions SET last_seen = max(last_seen, ?2) WHERE visitor_id = ?1",
        )?
        .execute(params![visitor, received.0])?;
        telemetry.session_id = Some(session);
        telemetry.acquisition = acquisition;
        return Ok(());
    }

    let mut session_bytes = [0; 8];
    getrandom::fill(&mut session_bytes).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(error.to_string())))
    })?;
    let session = u64::from_be_bytes(session_bytes);
    tx.prepare_cached(
        "INSERT INTO active_sessions VALUES (?1,?2,?3,?4)
         ON CONFLICT(visitor_id) DO UPDATE SET
         session_id = excluded.session_id, last_seen = max(last_seen, excluded.last_seen),
         acquisition = excluded.acquisition",
    )?
    .execute(params![
        visitor,
        session_bytes.as_slice(),
        received.0,
        encode(&telemetry.acquisition)?
    ])?;
    telemetry.session_id = Some(session);
    Ok(())
}
