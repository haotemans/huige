//! Durable one-image outbox. All entry points are trusted-host APIs: never expose
//! arbitrary scopes, grant/settlement decisions or budget caps as model tools.
//! Queue cursors do not advance the document revision or its undo stack.
use super::{Origin, Store, conflict};
use crate::{
    model::{Backend, Cost, CostUnit},
    prompt_writer::PromptModel,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{Error, ErrorKind, Result},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationKey {
    pub project_id: String,
    pub session_id: String,
    /// Globally unique within the studio, stable across retries of this intent.
    pub operation_id: String,
}

/// One immutable text-to-image input. This is storage, not a serializable permit.
/// No API keys, paths, network endpoints, unrestricted request JSON or auth flags.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationIntent {
    pub key: GenerationKey,
    pub focus_revision: u64,
    pub prompt_version: i64,
    pub positive: String,
    pub negative: String,
    pub prompt_model: PromptModel,
    pub model_id: String,
    pub backend: Backend,
    /// Host-verified upper bound for one output, never a default for unknown cost.
    pub quote: Cost,
    /// Opaque ID of a provider+account credit pool. Absent for studio-wide USD.
    pub credit_pool: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum GenerationPhase {
    Queued = 0,
    /// Claimed before handing off. A crash/timeout here requires reconciliation,
    /// never a fresh request, automatic retry or automatic release of funds.
    AwaitingReceipt = 1,
    Succeeded = 2,
    Cancelled = 3,
    NotSent = 4,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GenerationStatus {
    pub phase: GenerationPhase,
    pub charged: Option<Cost>,
    pub output_id: Option<String>,
}

pub enum Delivery {
    Succeeded {
        output_id: String,
        charged: Cost,
    },
    /// Positive confirmation that nothing was sent or billed. NOT a timeout.
    NotSent,
    Uncertain,
}

pub struct GenerationEvent {
    pub sequence: i64,
    pub operation_id: String,
    pub origin: Origin,
    pub phase: GenerationPhase,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidInput, "请检查生成标识、报价及预算单位")
}

fn damaged() -> Error {
    Error::new(ErrorKind::InvalidData, "生成记录不一致，已停止派发")
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.chars().any(char::is_control)
}

fn pool(order: &GenerationIntent) -> Result<String> {
    match (order.quote.unit, &order.credit_pool) {
        (CostUnit::UsdMicros, None) => Ok("usd_micros".into()),
        (CostUnit::ProviderCredits, Some(id)) if valid_id(id) => Ok(format!("credits:{id}")),
        _ => Err(invalid()),
    }
}

fn phase(code: i64) -> Result<GenerationPhase> {
    use GenerationPhase::*;
    match code {
        0 => Ok(Queued),
        1 => Ok(AwaitingReceipt),
        2 => Ok(Succeeded),
        3 => Ok(Cancelled),
        4 => Ok(NotSent),
        _ => Err(damaged()),
    }
}

// The lifecycle is deliberately finite. A fourth event is invalid. Index by
// (operation_id,seq) so checking one task cannot walk the whole journal.
fn expected_history(phase: GenerationPhase) -> &'static [GenerationPhase] {
    use GenerationPhase::*;
    match phase {
        Queued => &[Queued],
        AwaitingReceipt => &[Queued, AwaitingReceipt],
        Cancelled => &[Queued, Cancelled],
        Succeeded => &[Queued, AwaitingReceipt, Succeeded],
        NotSent => &[Queued, AwaitingReceipt, NotSent],
    }
}

fn verify_history(
    db: &Connection,
    id: &str,
    unit: &str,
    payload: &str,
    status: &GenerationStatus,
    charge: Option<i64>,
) -> Result<()> {
    let mut stmt = db
        .prepare_cached(
            "SELECT seq,state,pool,queued_payload,charged,output_id,origin
         FROM generation_events WHERE operation_id=? ORDER BY seq LIMIT 4",
        )
        .map_err(Error::other)?;
    let mut rows = stmt.query([id]).map_err(Error::other)?;
    for expected in expected_history(status.phase) {
        let row = rows.next().map_err(Error::other)?.ok_or_else(damaged)?;
        let is_queued = *expected == GenerationPhase::Queued;
        let is_success = *expected == GenerationPhase::Succeeded;
        let evidence_unit: String = row.get(2).map_err(Error::other)?;
        let evidence_payload: Option<String> = row.get(3).map_err(Error::other)?;
        let evidence_charge: Option<i64> = row.get(4).map_err(Error::other)?;
        let evidence_output: Option<String> = row.get(5).map_err(Error::other)?;
        if row.get::<_, i64>(0).map_err(Error::other)? <= 0
            || phase(row.get(1).map_err(Error::other)?)? != *expected
            || evidence_unit != unit
            || evidence_payload.as_deref() != is_queued.then_some(payload)
            || evidence_charge != if is_success { charge } else { None }
            || evidence_output.as_ref()
                != if is_success {
                    status.output_id.as_ref()
                } else {
                    None
                }
            || !matches!(row.get::<_, i64>(6).map_err(Error::other)?, 0..=2)
        {
            return Err(damaged());
        }
    }
    if rows.next().map_err(Error::other)?.is_some() {
        return Err(damaged());
    }
    Ok(())
}

fn valid_intent(order: &GenerationIntent) -> bool {
    let key = &order.key;
    [
        &key.operation_id,
        &key.project_id,
        &key.session_id,
        &order.model_id,
    ]
    .iter()
    .all(|s| valid_id(s))
        && order.prompt_version >= 0
        && !order.positive.trim().is_empty()
        && order.quote.amount <= i64::MAX as u64
}

struct IntentRow {
    payload: String,
    unit: String,
    reserved: i64,
    state: i64,
    charged: Option<i64>,
    output_id: Option<String>,
}

impl IntentRow {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            payload: r.get(0)?,
            unit: r.get(1)?,
            reserved: r.get(2)?,
            state: r.get(3)?,
            charged: r.get(4)?,
            output_id: r.get(5)?,
        })
    }
}

fn load(
    db: &Connection,
    key: &GenerationKey,
) -> Result<Option<(GenerationIntent, GenerationStatus)>> {
    let row = db
        .prepare_cached(
            "SELECT payload,unit,reserved,state,charged,output_id FROM generation_intents
         WHERE operation_id=? AND project_id=? AND session_id=?",
        )
        .map_err(Error::other)?
        .query_row(
            params![key.operation_id, key.project_id, key.session_id],
            IntentRow::read,
        )
        .optional()
        .map_err(Error::other)?;
    let Some(row) = row else { return Ok(None) };
    let order: GenerationIntent = serde_json::from_str(&row.payload).map_err(|_| damaged())?;
    if &order.key != key
        || !valid_intent(&order)
        || u64::try_from(row.reserved).map_err(|_| damaged())? != order.quote.amount
        || row.unit != pool(&order).map_err(|_| damaged())?
    {
        return Err(damaged());
    }
    let charged = row
        .charged
        .map(u64::try_from)
        .transpose()
        .map_err(|_| damaged())?
        .map(|amount| Cost {
            unit: order.quote.unit,
            amount,
        });
    let status = GenerationStatus {
        phase: phase(row.state)?,
        charged,
        output_id: row.output_id,
    };
    if match status.phase {
        GenerationPhase::Succeeded => {
            charged.is_none() || !status.output_id.as_deref().is_some_and(valid_id)
        }
        _ => charged.is_some() || status.output_id.is_some(),
    } {
        return Err(damaged());
    }
    verify_history(
        db,
        &key.operation_id,
        &row.unit,
        &row.payload,
        &status,
        row.charged,
    )?;
    Ok(Some((order, status)))
}

fn existing(db: &Connection, key: &GenerationKey) -> Result<(GenerationIntent, GenerationStatus)> {
    load(db, key)?.ok_or_else(|| Error::new(ErrorKind::NotFound, "找不到该会话的生成任务"))
}

fn budget_in_use(db: &Connection, unit: &str) -> Result<u64> {
    // Either side can identify a potentially affected pool. Never silently drop
    // a reservation just because the intent row was retagged, deleted, or
    // changed to Cancelled/NotSent without matching lifecycle evidence.
    let mut stmt = db
        .prepare_cached(
            "SELECT j.project_id,j.session_id,i.operation_id
         FROM (
             SELECT operation_id FROM generation_intents WHERE unit=?
             UNION
             SELECT operation_id FROM generation_events WHERE pool=?
         ) i LEFT JOIN generation_intents j ON i.operation_id=j.operation_id",
        )
        .map_err(Error::other)?;
    let mut rows = stmt.query(params![unit, unit]).map_err(Error::other)?;
    let mut used = 0u64;
    while let Some(row) = rows.next().map_err(Error::other)? {
        let key = GenerationKey {
            project_id: row.get(0).map_err(|_| damaged())?,
            session_id: row.get(1).map_err(|_| damaged())?,
            operation_id: row.get(2).map_err(Error::other)?,
        };
        let (order, status) = load(db, &key)?.ok_or_else(damaged)?;
        if pool(&order).map_err(|_| damaged())? != unit {
            return Err(damaged());
        }
        let amount = match status.phase {
            GenerationPhase::Queued | GenerationPhase::AwaitingReceipt => order.quote.amount,
            GenerationPhase::Succeeded => status.charged.ok_or_else(damaged)?.amount,
            GenerationPhase::Cancelled | GenerationPhase::NotSent => 0,
        };
        used = used.checked_add(amount).ok_or_else(damaged)?;
    }
    Ok(used)
}

fn guard(db: &Connection, order: &GenerationIntent, limit: Cost, additional: u64) -> Result<()> {
    if limit.unit != order.quote.unit || limit.amount > i64::MAX as u64 {
        return Err(invalid());
    }
    let text = Store::read_text(db)?;
    if Store::version(db)? != order.prompt_version
        || text.positive != order.positive
        || text.negative != order.negative
    {
        return Err(Error::new(ErrorKind::WouldBlock, conflict()));
    }
    let used = budget_in_use(db, &pool(order)?)?;
    if additional > limit.amount || used > limit.amount - additional {
        return Err(Error::new(ErrorKind::PermissionDenied, "超出生成预算"));
    }
    Ok(())
}

fn sql_charge(status: &GenerationStatus) -> Result<Option<i64>> {
    status
        .charged
        .map(|c| i64::try_from(c.amount))
        .transpose()
        .map_err(|_| invalid())
}

fn notify(
    db: &Connection,
    order: &GenerationIntent,
    status: &GenerationStatus,
    origin: Origin,
    initial: Option<&str>,
) -> Result<()> {
    let source = match origin {
        Origin::Gui => 0,
        Origin::Cli => 1,
        Origin::Agent => 2,
    };
    let inserted = db.execute(
        "INSERT INTO generation_events(operation_id,state,origin,pool,queued_payload,charged,output_id)
         VALUES(?,?,?,?,?,?,?)",
        params![order.key.operation_id,status.phase as i64,source,pool(order)?,initial,
            sql_charge(status)?,status.output_id]
    ).map_err(Error::other)?;
    if inserted != 1 {
        return Err(damaged());
    }
    // Check the appended record and projection together before committing the
    // write; a failed or suppressed event may not leak a claimed send.
    let (persisted, observed) = load(db, &order.key)?.ok_or_else(damaged)?;
    if persisted != *order || observed != *status {
        return Err(damaged());
    }
    Ok(())
}

fn transition(
    db: &Connection,
    order: &GenerationIntent,
    status: &GenerationStatus,
    origin: Origin,
) -> Result<()> {
    let key = &order.key;
    let rows = db
        .execute(
            "UPDATE generation_intents SET state=?,charged=?,output_id=?
         WHERE operation_id=? AND project_id=? AND session_id=?",
            params![
                status.phase as i64,
                sql_charge(status)?,
                status.output_id,
                key.operation_id,
                key.project_id,
                key.session_id
            ],
        )
        .map_err(Error::other)?;
    if rows != 1 {
        return Err(damaged());
    }
    notify(db, order, status, origin, None)
}

impl Store {
    /// Called from the host's single-use authorization gate. Does no delivery.
    pub fn queue_generation(
        &mut self,
        order: &GenerationIntent,
        limit: Cost,
        origin: Origin,
    ) -> Result<GenerationStatus> {
        let key = &order.key;
        if !valid_intent(order) {
            return Err(invalid());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        if let Some((prior, status)) = load(&tx, key)? {
            return if prior == *order {
                Ok(status)
            } else {
                Err(conflict())
            };
        }
        guard(&tx, order, limit, order.quote.amount)?;
        let sql = "INSERT INTO generation_intents
             (operation_id,project_id,session_id,payload,unit,reserved,state)
             VALUES(?,?,?,?,?,?,0) ON CONFLICT(operation_id) DO NOTHING";
        let payload = serde_json::to_string(order)?;
        let rows = tx
            .execute(
                sql,
                params![
                    key.operation_id,
                    key.project_id,
                    key.session_id,
                    payload,
                    pool(order)?,
                    i64::try_from(order.quote.amount).map_err(|_| invalid())?
                ],
            )
            .map_err(Error::other)?;
        if rows != 1 {
            return Err(conflict());
        }
        let status = GenerationStatus {
            phase: GenerationPhase::Queued,
            charged: None,
            output_id: None,
        };
        notify(&tx, order, &status, origin, Some(&payload))?;
        tx.commit().map_err(Error::other)?;
        Ok(status)
    }

    /// Full local content. Require read authorization for this project and session.
    pub fn generation(&self, key: &GenerationKey) -> Result<(GenerationIntent, GenerationStatus)> {
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        existing(&tx, key)
    }

    /// Claim one operation, not the next unknown job on disk. The trusted host
    /// must recheck live focus, route, authorization, price and cap. No provider
    /// or approval callback is run inside a SQLite write transaction.
    pub fn dispatch_generation(
        &mut self,
        key: &GenerationKey,
        origin: Origin,
        authorize: impl FnOnce(&GenerationIntent) -> Option<Cost>,
        send: impl FnOnce(&GenerationIntent) -> Delivery,
    ) -> Result<GenerationStatus> {
        let (order, previous) = self.generation(key)?;
        if previous.phase != GenerationPhase::Queued {
            return Ok(previous);
        }
        let limit = authorize(&order)
            .ok_or_else(|| Error::new(ErrorKind::PermissionDenied, "当前未授权生成"))?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let (current, mut status) = existing(&tx, key)?;
        if current != order {
            return Err(conflict());
        }
        if status.phase != GenerationPhase::Queued {
            return Ok(status);
        }
        guard(&tx, &order, limit, 0)?;
        status.phase = GenerationPhase::AwaitingReceipt;
        transition(&tx, &order, &status, origin)?;
        tx.commit().map_err(Error::other)?;
        self.reconcile_generation(key, send(&order), origin)
    }

    /// Before claim only; never pretend that cancellation stopped a remote call.
    pub fn cancel_generation(
        &mut self,
        key: &GenerationKey,
        origin: Origin,
    ) -> Result<GenerationStatus> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let (order, mut status) = existing(&tx, key)?;
        match status.phase {
            GenerationPhase::Cancelled => return Ok(status),
            GenerationPhase::Queued => status.phase = GenerationPhase::Cancelled,
            _ => {
                return Err(Error::new(
                    ErrorKind::WouldBlock,
                    "任务已派发或结束，不能撤回",
                ));
            }
        }
        transition(&tx, &order, &status, origin)?;
        tx.commit().map_err(Error::other)?;
        Ok(status)
    }

    /// Trusted, verified receipts only. An overrun is recorded as actually billed;
    /// it cannot be hidden by capping the charge to the preflight quote.
    pub fn reconcile_generation(
        &mut self,
        key: &GenerationKey,
        delivery: Delivery,
        origin: Origin,
    ) -> Result<GenerationStatus> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let (order, status) = existing(&tx, key)?;
        let next = match delivery {
            Delivery::Uncertain => return Ok(status),
            Delivery::NotSent => GenerationStatus {
                phase: GenerationPhase::NotSent,
                charged: None,
                output_id: None,
            },
            Delivery::Succeeded { output_id, charged } => {
                if charged.unit != order.quote.unit
                    || charged.amount > i64::MAX as u64
                    || !valid_id(&output_id)
                {
                    return Err(invalid());
                }
                GenerationStatus {
                    phase: GenerationPhase::Succeeded,
                    charged: Some(charged),
                    output_id: Some(output_id),
                }
            }
        };
        if next == status {
            return Ok(status);
        }
        if status.phase != GenerationPhase::AwaitingReceipt {
            return Err(conflict());
        }
        transition(&tx, &order, &next, origin)?;
        tx.commit().map_err(Error::other)?;
        Ok(next)
    }

    /// Resume from the last returned sequence within an authorized scope.
    /// Gaps are normal; replay from zero if switching database roots. An
    /// inconsistent page returns no IDs or statuses, not partial results.
    pub fn generation_changes(
        &self,
        project_id: &str,
        session_id: &str,
        after: i64,
    ) -> Result<Vec<GenerationEvent>> {
        if after < 0 || !valid_id(project_id) || !valid_id(session_id) {
            return Err(invalid());
        }
        #[derive(Deserialize)]
        struct ScopeEvidence {
            key: GenerationKey,
        }

        // Build at most one page before the indexed evidence lookups. One SQL
        // statement keeps the candidate page and evidence in a single snapshot.
        // The mutable row selects candidates but cannot prove their scope.
        let mut query = self
            .0
            .prepare_cached(
                "WITH page AS MATERIALIZED (
                 SELECT e.seq,e.operation_id,e.state,e.origin,e.pool
                 FROM generation_events e
                 JOIN generation_intents j ON j.operation_id=e.operation_id
                 WHERE e.seq>? AND j.project_id=? AND j.session_id=?
                 ORDER BY e.seq LIMIT 128
             )
             SELECT page.seq,page.operation_id,page.state,page.origin,
                CASE WHEN first.seq>0 AND first.seq<=page.seq AND first.state=0
                     AND first.pool=page.pool AND first.pool=j.unit
                     AND first.queued_payload=j.payload
                     THEN first.queued_payload END
             FROM page JOIN generation_intents j USING(operation_id)
             LEFT JOIN generation_events first ON first.seq=(
                 SELECT seq FROM generation_events
                 WHERE operation_id=page.operation_id ORDER BY seq LIMIT 1
             )
             ORDER BY page.seq",
            )
            .map_err(Error::other)?;
        let mut rows = query
            .query(params![after, project_id, session_id])
            .map_err(Error::other)?;
        let mut events = Vec::new();
        let mut checked = HashSet::new();
        while let Some(row) = rows.next().map_err(Error::other)? {
            let operation_id: String = row.get(1).map_err(|_| damaged())?;
            let body = row
                .get_ref(4)
                .map_err(|_| damaged())?
                .as_str()
                .map_err(|_| damaged())?;
            if checked.insert(operation_id.clone()) {
                let evidence: ScopeEvidence = serde_json::from_str(body).map_err(|_| damaged())?;
                if !valid_id(&operation_id)
                    || evidence.key.operation_id != operation_id
                    || evidence.key.project_id != project_id
                    || evidence.key.session_id != session_id
                {
                    return Err(damaged());
                }
            }
            let origin = match row.get::<_, i64>(3).map_err(|_| damaged())? {
                0 => Origin::Gui,
                1 => Origin::Cli,
                2 => Origin::Agent,
                _ => return Err(damaged()),
            };
            events.push(GenerationEvent {
                sequence: row.get(0).map_err(|_| damaged())?,
                operation_id,
                phase: phase(row.get(2).map_err(|_| damaged())?)?,
                origin,
            });
        }
        Ok(events)
    }
}
