//! The request log (`usage-ledger-requests.mjs`): individual requests, newest first, a page at
//! a time, read through an index ordered by time (all requests, one status, or one route) and
//! stopping after the page.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use rusqlite::types::Value as Sql;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;

use crate::db::Connection;
use crate::db::OptionalExtension;
use crate::db::params_from_iter;
use crate::error::Result;
use crate::measure::{NO_USAGE_COST_SOURCE, is_unmeasuring_provider, js_number};

pub const REQUEST_STATUSES: [&str; 4] = ["completed", "substituted", "retried", "failed"];
const DEFAULT_PAGE: i64 = 50;
const MAX_PAGE: i64 = 200;

// A provider-local retry's abandoned attempts are part of their request, never a request of
// their own.
const NOT_ABANDONED: &str = "NOT (substr(e.id,1,1)=X'01' AND instr(e.id, CAST(':abandoned:' AS BLOB))>0)";
const COLUMNS: &str = "e.id,e.ts,e.route,e.session,e.input,e.output,e.cache_read,e.cache_write,e.cost_usd,e.duration_ms,
    r.requested_model,r.status,r.attempts,r.elapsed_ms,
    (SELECT f.ttft_ms FROM usage_request_first_output f WHERE f.id=e.id) AS first_output_ms,
    (SELECT p.provider FROM usage_request_requested_provider p WHERE p.id=e.id) AS requested_provider,
    s.value,os.value";
const COMPLETED: &str = "(r.status IS NULL OR r.status='completed')";
const LISTED: &str = "(r.status IS NULL OR r.status<>'cancelled')";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Time,
    Status,
    Route,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestQuery {
    #[serde(default)]
    pub from_ms: i64,
    pub to_ms: i64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: i64,
}

struct Cursor {
    ts: i64,
    id: Vec<u8>,
}

fn decode_cursor(cursor: Option<&str>) -> Option<Cursor> {
    let (ts, id) = cursor?.split_once(':')?;
    let valid = !ts.is_empty()
        && ts.bytes().all(|b| b.is_ascii_digit())
        && !id.is_empty()
        && id.len() % 2 == 0
        && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return None;
    }
    let id = (0..id.len()).step_by(2).map(|i| u8::from_str_radix(&id[i..i + 2], 16).unwrap_or(0)).collect();
    Some(Cursor { ts: ts.parse().ok()?, id })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Row {
    id: Vec<u8>,
    ts: i64,
    route: i64,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    cost_usd: Option<f64>,
    duration_ms: f64,
    requested_model: Option<String>,
    status: Option<String>,
    attempts: Option<i64>,
    elapsed_ms: Option<f64>,
    first_output_ms: Option<f64>,
    requested_provider: Option<String>,
    session_id: Option<String>,
    owner_session_id: Option<String>,
}

const SESSION_JOINS: &str =
    "LEFT JOIN usage_sessions s ON s.id=e.session LEFT JOIN usage_session_owners o ON o.session=e.session LEFT JOIN usage_sessions os ON os.id=o.owner";

pub fn page_sql(source: Source, cursor: bool, completed: bool, routes: usize) -> String {
    let alias = if source == Source::Status { "r" } else { "e" };
    let from = match source {
        Source::Status => format!("usage_requests r INDEXED BY usage_requests_status_time CROSS JOIN usage_events e ON e.id=r.id {SESSION_JOINS}"),
        _ => format!(
            "usage_events e INDEXED BY {} LEFT JOIN usage_requests r ON r.id=e.id {SESSION_JOINS}",
            if source == Source::Route { "usage_events_route_time" } else { "usage_events_time" }
        ),
    };
    let mut wheres: Vec<String> = Vec::new();
    if source == Source::Status {
        wheres.push("r.status=? AND r.status<>'completed'".to_string());
    }
    if source == Source::Route {
        wheres.push("e.route=?".to_string());
    }
    wheres.push(format!("{alias}.ts>=?"));
    wheres.push(format!("{alias}.ts<=?"));
    if cursor {
        wheres.push(format!("({alias}.ts<? OR {alias}.id<?)"));
    }
    wheres.push(NOT_ABANDONED.to_string());
    if source != Source::Status {
        wheres.push(if completed { COMPLETED } else { LISTED }.to_string());
    }
    if routes > 0 {
        wheres.push(format!("e.route IN ({})", vec!["?"; routes].join(",")));
    }
    format!("SELECT {COLUMNS} FROM {from} WHERE {} ORDER BY {alias}.ts DESC, {alias}.id DESC LIMIT ?", wheres.join(" AND "))
}

fn run_page(conn: &Connection, sql: &str, params: Vec<Sql>, cached: bool) -> Result<Vec<Row>> {
    if cached {
        let mut stmt = conn.prepare_cached(sql)?;
        query_page_rows(&mut stmt, params)
    } else {
        let mut stmt = conn.prepare(sql)?;
        query_page_rows(&mut stmt, params)
    }
}

fn query_page_rows(stmt: &mut rusqlite::Statement<'_>, params: Vec<Sql>) -> Result<Vec<Row>> {
    let rows = stmt.query_map(params_from_iter(params), |row| {
        Ok(Row {
            id: row.get(0)?,
            ts: row.get(1)?,
            route: row.get(2)?,
            input: row.get(4)?,
            output: row.get(5)?,
            cache_read: row.get(6)?,
            cache_write: row.get(7)?,
            cost_usd: row.get(8)?,
            duration_ms: row.get(9)?,
            requested_model: row.get(10)?,
            status: row.get(11)?,
            attempts: row.get(12)?,
            elapsed_ms: row.get(13)?,
            first_output_ms: row.get(14)?,
            requested_provider: row.get(15)?,
            session_id: row.get(16)?,
            owner_session_id: row.get(17)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Default)]
struct RouteInfo {
    provider: String,
    model: String,
    kind: String,
    source_type: String,
    cost_source: String,
    input_unknown: bool,
    output_unknown: bool,
}

fn text(value: Option<String>) -> Value {
    Value::from(value.unwrap_or_default())
}

pub const MODEL_ROUTES_SQL: &str = "SELECT id FROM usage_routes WHERE json_extract(signature,'$[1]')=?";
pub const ROUTE_INFO_SQL: &str = "SELECT json_extract(signature,'$[0]'),json_extract(signature,'$[1]'),json_extract(signature,'$[2]'),
            json_extract(signature,'$[3]'),json_extract(signature,'$[4]'),
            COALESCE(json_extract(json_extract(signature,'$[5]'),'$.inputTokensKnown'),1)=0,
            COALESCE(json_extract(json_extract(signature,'$[5]'),'$.outputTokensKnown'),1)=0
     FROM usage_routes WHERE id=?";
pub const SESSION_SQL: &str = "SELECT value FROM usage_sessions WHERE id=?";
pub const OWNER_SQL: &str = "SELECT s.value FROM usage_session_owners o JOIN usage_sessions s ON s.id=o.owner WHERE o.session=?";
/// Every route: the models list visits all of them, so it is not a bounded read.
pub const MODELS_ROUTES_SQL: &str = "SELECT id,json_extract(signature,'$[1]') FROM usage_routes";

/// One indexed probe per route: does any request of it fall in the period?
pub fn models_probe_sql() -> String {
    format!(
        "SELECT 1 FROM usage_events e INDEXED BY usage_events_route_time LEFT JOIN usage_requests r ON r.id=e.id
             WHERE e.route=? AND e.ts>=? AND e.ts<=? AND {NOT_ABANDONED} AND {LISTED} LIMIT 1"
    )
}

impl RequestQuery {
    /// The first page (no usable cursor) also carries the models list.
    pub fn is_first_page(&self) -> bool {
        decode_cursor(self.cursor.as_deref()).is_none()
    }
}

/// Every model that answered within the period. It visits every route and probes the events
/// of each (a route whose requests are all abandoned or cancelled is skipped row by row), so
/// its cost grows with the ledger: the reader runs it on the maintenance lane.
pub(crate) fn read_request_models(conn: &Connection, from_ms: i64, to_ms: i64) -> Result<Value> {
    let mut probe = conn.prepare_cached(&models_probe_sql())?;
    let mut found: Vec<String> = Vec::new();
    let mut routes = conn.prepare_cached(MODELS_ROUTES_SQL)?;
    let list: Vec<(i64, Option<String>)> = routes.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
    for (id, model) in list {
        let Some(model) = model.filter(|m| !m.is_empty()) else {
            continue;
        };
        if !found.contains(&model) && probe.exists([Sql::Integer(id), Sql::Integer(from_ms), Sql::Integer(to_ms)])? {
            found.push(model);
        }
    }
    found.sort_by(|a, b| easyhub_js::locale_compare(a, b));
    Ok(Value::from(found))
}

/// `{requests, nextCursor}` for one page, read through the time-ordered indexes and stopping
/// after the page: bounded by the page size, whatever the ledger holds.
pub(crate) fn read_request_rows(conn: &Connection, query: &RequestQuery) -> Result<Value> {
    let (rows, more) = fetch_request_page(conn, query)?;
    let mut route_cache: BTreeMap<i64, RouteInfo> = BTreeMap::new();
    let mut requests = Vec::with_capacity(rows.len());
    for row in &rows {
        requests.push(request_value(conn, row, &mut route_cache)?);
    }
    let next = match rows.last() {
        Some(last) if more => Value::from(format!("{}:{}", last.ts, hex(&last.id))),
        _ => Value::Null,
    };
    let mut out = Map::new();
    out.insert("requests".into(), Value::Array(requests));
    out.insert("nextCursor".into(), next);
    Ok(Value::Object(out))
}

fn fetch_request_page(conn: &Connection, query: &RequestQuery) -> Result<(Vec<Row>, bool)> {
    let limit = if query.limit > 0 { query.limit.min(MAX_PAGE) } else { DEFAULT_PAGE };
    let status = if REQUEST_STATUSES.contains(&query.status.as_str()) { query.status.as_str() } else { "" };
    let cursor = decode_cursor(query.cursor.as_deref());
    let mut range = vec![Sql::Integer(query.from_ms), Sql::Integer(cursor.as_ref().map_or(query.to_ms, |c| query.to_ms.min(c.ts)))];
    if let Some(c) = &cursor {
        range.push(Sql::Integer(c.ts));
        range.push(Sql::Blob(c.id.clone()));
    }
    let model_routes: Option<Vec<i64>> = match query.model.as_deref().filter(|m| !m.is_empty()) {
        Some(model) => Some(conn.prepare_cached(MODEL_ROUTES_SQL)?.query_map([model], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?),
        None => None,
    };
    let has_cursor = cursor.is_some();
    let run = |source: Source, completed: bool, routes: usize, mut params: Vec<Sql>| -> Result<Vec<Row>> {
        params.push(Sql::Integer(limit + 1));
        run_page(conn, &page_sql(source, has_cursor, completed, routes), params, routes == 0)
    };
    let mut rows = match &model_routes {
        Some(routes) if routes.is_empty() => Vec::new(),
        routes if !status.is_empty() && status != "completed" => {
            let routes = routes.as_deref().unwrap_or(&[]);
            let mut params = vec![Sql::Text(status.to_string())];
            params.extend(range.clone());
            params.extend(routes.iter().map(|r| Sql::Integer(*r)));
            run(Source::Status, false, routes.len(), params)?
        }
        Some(routes) => {
            let mut all = Vec::new();
            for route in routes {
                let mut params = vec![Sql::Integer(*route)];
                params.extend(range.clone());
                all.extend(run(Source::Route, !status.is_empty(), 0, params)?);
            }
            all.sort_by(|a, b| (Reverse(a.ts), Reverse(&a.id)).cmp(&(Reverse(b.ts), Reverse(&b.id))));
            all.truncate(usize::try_from(limit + 1).unwrap_or(usize::MAX));
            all
        }
        None => run(Source::Time, !status.is_empty(), 0, range.clone())?,
    };
    let more = rows.len() as i64 > limit;
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok((rows, more))
}

fn request_value(conn: &Connection, row: &Row, route_cache: &mut BTreeMap<i64, RouteInfo>) -> Result<Value> {
    if let std::collections::btree_map::Entry::Vacant(slot) = route_cache.entry(row.route) {
        let info = conn
            .prepare_cached(ROUTE_INFO_SQL)?
            .query_row([row.route], |r| {
                Ok(RouteInfo {
                    provider: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    model: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    kind: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    source_type: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    cost_source: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    input_unknown: r.get(5)?,
                    output_unknown: r.get(6)?,
                })
            })
            .optional()?
            .unwrap_or_default();
        slot.insert(info);
    }
    let route = &route_cache[&row.route];
    let non_empty = |v: &Option<String>| v.clone().filter(|s| !s.is_empty());
    let duration = if row.duration_ms != 0.0 { row.duration_ms } else { row.elapsed_ms.unwrap_or(0.0) };
    let mut out = Map::new();
    out.insert("id".into(), Value::from(hex(&row.id)));
    out.insert("ts".into(), Value::from(row.ts));
    out.insert("provider".into(), Value::from(route.provider.as_str()));
    out.insert("model".into(), Value::from(route.model.as_str()));
    out.insert("requestedModel".into(), Value::from(non_empty(&row.requested_model).unwrap_or_else(|| route.model.clone())));
    out.insert("requestedProvider".into(), text(non_empty(&row.requested_provider)));
    out.insert("kind".into(), Value::from(route.kind.as_str()));
    out.insert("sourceType".into(), Value::from(route.source_type.as_str()));
    out.insert("costSource".into(), Value::from(route.cost_source.as_str()));
    out.insert("sessionId".into(), text(row.session_id.clone()));
    out.insert("ownerSessionId".into(), text(row.owner_session_id.clone()));
    // Accounting uses zero placeholders. The request log must not turn them into readings.
    let has_usage = route.cost_source != NO_USAGE_COST_SOURCE;
    let output_known = has_usage && !route.output_unknown;
    let prompt_known = output_known && !route.input_unknown && !is_unmeasuring_provider(&route.provider);
    let measured = |known, tokens| if known { js_number(tokens) } else { Value::Null };
    out.insert("input".into(), measured(prompt_known, row.input));
    out.insert("output".into(), measured(output_known, row.output));
    out.insert("cacheRead".into(), measured(prompt_known, row.cache_read));
    out.insert("cacheWrite".into(), measured(prompt_known, row.cache_write));
    out.insert("tokens".into(), measured(prompt_known, row.input + row.output + row.cache_read + row.cache_write));
    out.insert("costUsd".into(), row.cost_usd.map_or(Value::Null, js_number));
    out.insert("durationMs".into(), js_number(duration));
    out.insert("ttftMs".into(), row.first_output_ms.map_or(Value::Null, js_number));
    out.insert("attempts".into(), Value::from(row.attempts.filter(|a| *a != 0).unwrap_or(1)));
    out.insert("status".into(), Value::from(non_empty(&row.status).unwrap_or_else(|| "completed".to_string())));
    Ok(Value::Object(out))
}

/// Forward cursor over `usage_events` ordered by `(ts, id)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncrementalCursor {
    pub ts: i64,
    pub id: Vec<u8>,
}

/// One newly appended ledger event returned by [`read_events_after`].
#[derive(Clone, Debug, PartialEq)]
pub struct IncrementalEvent {
    pub id: Vec<u8>,
    pub ts: i64,
    pub provider: String,
    pub model: String,
    pub source_type: String,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub cost_usd: Option<f64>,
    pub duration_ms: f64,
}

/// Reads ONLY ledger records appended strictly after `cursor` (ordered by `(ts, id)` via
/// `usage_events_time`), returning the newly appended records and the advanced cursor.
pub fn read_events_after(
    conn: &Connection,
    cursor: Option<&IncrementalCursor>,
    through_ts: i64,
    limit: usize,
) -> Result<(Vec<IncrementalEvent>, Option<IncrementalCursor>)> {
    let cap = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
    let rows: Vec<IncrementalEvent> = match cursor {
        Some(c) => {
            let mut stmt = conn.prepare_cached(
                "SELECT e.id,e.ts,json_extract(r.signature,'$[0]'),json_extract(r.signature,'$[1]'),
                        json_extract(r.signature,'$[3]'),e.input,e.output,e.cache_read,e.cache_write,
                        e.cost_usd,e.duration_ms
                 FROM usage_events e INDEXED BY usage_events_time
                 JOIN usage_routes r ON r.id=e.route
                 WHERE e.ts>=?1 AND e.ts<=?2 AND (e.ts>?1 OR e.id>?3)
                 ORDER BY e.ts ASC, e.id ASC LIMIT ?4",
            )?;
            stmt.query_map(rusqlite::params![c.ts, through_ts, c.id, cap], |row| {
                Ok(IncrementalEvent {
                    id: row.get(0)?,
                    ts: row.get(1)?,
                    provider: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    model: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    source_type: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    input: row.get(5)?,
                    output: row.get(6)?,
                    cache_read: row.get(7)?,
                    cache_write: row.get(8)?,
                    cost_usd: row.get(9)?,
                    duration_ms: row.get(10)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?
        }
        None => {
            let mut stmt = conn.prepare_cached(
                "SELECT e.id,e.ts,json_extract(r.signature,'$[0]'),json_extract(r.signature,'$[1]'),
                        json_extract(r.signature,'$[3]'),e.input,e.output,e.cache_read,e.cache_write,
                        e.cost_usd,e.duration_ms
                 FROM usage_events e INDEXED BY usage_events_time
                 JOIN usage_routes r ON r.id=e.route
                 WHERE e.ts<=?1
                 ORDER BY e.ts ASC, e.id ASC LIMIT ?2",
            )?;
            stmt.query_map(rusqlite::params![through_ts, cap], |row| {
                Ok(IncrementalEvent {
                    id: row.get(0)?,
                    ts: row.get(1)?,
                    provider: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    model: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    source_type: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    input: row.get(5)?,
                    output: row.get(6)?,
                    cache_read: row.get(7)?,
                    cache_write: row.get(8)?,
                    cost_usd: row.get(9)?,
                    duration_ms: row.get(10)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?
        }
    };
    let next_cursor = rows.last().map(|r| IncrementalCursor { ts: r.ts, id: r.id.clone() }).or_else(|| cursor.cloned());
    Ok((rows, next_cursor))
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "test fixture: temporary ledger files")]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::append::{UsageRecord, append_batch};
    use crate::schema::prepare;

    #[test]
    fn read_request_rows_executes_no_per_row_session_or_owner_queries() {
        unsafe extern "C" fn count_stmt(_t: u32, ctx: *mut std::ffi::c_void, _p: *mut std::ffi::c_void, _x: *mut std::ffi::c_void) -> std::ffi::c_int {
            // SAFETY: ctx points to an AtomicUsize outliving the trace registration.
            unsafe { &*ctx.cast::<AtomicUsize>() }.fetch_add(1, Ordering::Relaxed);
            0
        }
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("ledger.sqlite")).unwrap();
        prepare(&mut conn).unwrap();
        let mut recs = Vec::new();
        for i in 0..120_u64 {
            let sess = format!("sess_{}", i % 60);
            let mut v = serde_json::json!({
                "id": format!("{:064x}", i + 1), "ts": 1_700_000_000_000_i64 + (i as i64) * 1000,
                "day": "2026-11-05", "provider": "p", "model": if i % 2 == 0 { "m1" } else { "m2" },
                "kind": "api", "sessionId": sess, "sourceType": "lead",
                "input": 10, "output": 5, "cacheRead": 0, "cacheWrite": 0,
                "costUsd": 0.01, "costSource": "catalog", "origin": "live", "durationMs": 50
            });
            if (i % 60) % 2 == 0 {
                v["ownerSessionId"] = serde_json::json!(format!("owner_{}", (i % 60) / 2));
            }
            recs.push(serde_json::from_value::<UsageRecord>(v).unwrap());
        }
        append_batch(&mut conn, &recs).unwrap();

        let stmt_count = AtomicUsize::new(0);
        // SAFETY: conn is exclusively owned on this thread and trace is cleared before stmt_count drops.
        unsafe {
            rusqlite::ffi::sqlite3_trace_v2(
                conn.handle(),
                rusqlite::ffi::SQLITE_TRACE_STMT,
                Some(count_stmt),
                std::ptr::from_ref(&stmt_count).cast_mut().cast(),
            );
        }
        let query = RequestQuery { from_ms: 0, to_ms: 2_000_000_000_000, status: String::new(), model: None, cursor: None, limit: 120 };
        let page = read_request_rows(&conn, &query).unwrap();
        let stmts = stmt_count.load(Ordering::Relaxed);
        // SAFETY: deregistering trace handler.
        unsafe {
            rusqlite::ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
        }
        let rows = page["requests"].as_array().unwrap();
        assert_eq!(rows.len(), 120);
        assert_eq!(rows[0]["sessionId"], "sess_59");
        assert_eq!(rows[0]["ownerSessionId"], "");
        assert_eq!(rows[1]["sessionId"], "sess_58");
        assert_eq!(rows[1]["ownerSessionId"], "owner_29");
        // 1 page query + 2 route cache misses = 3 statements (down from 1 + 2 + 240 = 243).
        assert_eq!(stmts, 3, "expected 3 statements (1 page + 2 routes), got {stmts}");
    }
}
