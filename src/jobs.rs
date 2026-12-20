//! Batch history. Persist only known operation names, numeric IDs and outcome enums.
//! The existing handler remains the sole executor. History never replays a request.
use crate::{
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/jobs", get(list))
        .route("/api/jobs/clear", post(clear))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn boot() -> i64 {
    static START: OnceLock<i64> = OnceLock::new();
    *START.get_or_init(now)
}

fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS batch_jobs (
      id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT NOT NULL, kind TEXT NOT NULL,
      start_ms INTEGER NOT NULL, end_ms INTEGER, run INTEGER NOT NULL, results TEXT NOT NULL
    ); CREATE INDEX IF NOT EXISTS jobs_by_owner ON batch_jobs(owner,id)",
    )?;
    // An interrupted batch cannot be assumed to have completed or failed.
    db.execute(
        "UPDATE batch_jobs SET end_ms=0 WHERE run!=?1 AND end_ms IS NULL",
        [boot()],
    )?;
    Ok(())
}
fn trim(db: &Connection, owner: &str) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM batch_jobs WHERE owner=?1 AND end_ms IS NOT NULL AND id NOT IN
      (SELECT id FROM batch_jobs WHERE owner=?1 AND end_ms IS NOT NULL ORDER BY id DESC LIMIT 30)",
        [owner],
    )?;
    Ok(())
}
fn store<T>(
    st: &AppState,
    action: impl FnOnce(&Connection, &str) -> rusqlite::Result<T>,
) -> ApiResult<T> {
    let err = || ApiError::internal("任务记录暂不可用");
    let db = st.db.0.lock().map_err(|_| err())?;
    init(&db).map_err(|_| err())?;
    action(&db, &st.config.ui_user).map_err(|_| err())
}
async fn list(State(st): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    store(&st, |db, owner| {
        trim(db, owner)?;
        let mut stmt=db.prepare("SELECT id,kind,start_ms,end_ms,results FROM batch_jobs WHERE owner=?1 ORDER BY id DESC")?;
        let rows=stmt.query_map([owner],|row|{
            let end=row.get::<_,Option<i64>>(3)?;
            let results:Value=serde_json::from_str(&row.get::<_,String>(4)?).unwrap_or(json!([]));
            Ok(json!({"key":row.get::<_,i64>(0)?,"kind":row.get::<_,String>(1)?,"start":row.get::<_,i64>(2)?,
            "end":end,"done":end.is_some(),"devices":results}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(json!({"items":rows})))
    })
}
async fn clear(State(st): State<Arc<AppState>>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let ids = body["ids"]
        .as_array()
        .filter(|a| a.len() <= 30)
        .ok_or_else(|| ApiError::bad_request("请指定要清除的任务"))?;
    store(&st, |db, owner| {
        let tx = db.unchecked_transaction()?;
        for id in ids.iter().filter_map(Value::as_i64) {
            tx.execute(
                "DELETE FROM batch_jobs WHERE owner=?1 AND id=?2 AND end_ms IS NOT NULL",
                params![owner, id],
            )?;
        }
        tx.commit()?;
        Ok(Json(json!({"ok":true})))
    })
}
fn targets(bytes: &[u8]) -> Option<Vec<i64>> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let mut ids = vec![];
    for n in data["device_ids"].as_array()? {
        let id = n.as_i64().filter(|id| *id > 0)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
        if ids.len() > 64 {
            return None;
        }
    }
    (!ids.is_empty()).then_some(ids)
}
fn summarize(ids: &[i64], body: &Value, code: u16) -> Value {
    let rows = body["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    Value::Array(
        ids.iter()
            .map(|id| {
                let mut found = rows.iter().filter(|r| r["id"].as_i64() == Some(*id));
                let first = found.next();
                let row = if found.next().is_none() { first } else { None };
                let status = match row {
                    None if matches!(code, 400 | 403 | 404 | 409 | 422 | 429) => "failed",
                    None => "unknown",
                    Some(r) => match r["status"].as_str() {
                        Some("latest") => "latest",
                        Some("accepted") => "accepted",
                        Some("unknown" | "pending" | "unconfirmed") => "unknown",
                        Some("failed" | "error") => "failed",
                        _ if r["pending"] == true || r["unconfirmed"] == true => "unknown",
                        _ if r["ok"] == true => "success",
                        _ if r["ok"] == false => "failed",
                        _ => "unknown",
                    },
                };
                let mut out = json!({"id":id,"status":status});
                if let Some(r) = row {
                    if let Some(rb @ ("ok" | "failed" | "conflict")) = r["rollback"].as_str() {
                        out["rollback"] = json!(rb);
                    }
                    if let Some(n) = r["snapshot_id"].as_i64() {
                        out["snapshot_id"] = json!(n);
                    }
                }
                out
            })
            .collect(),
    )
}

struct Pending {
    st: Arc<AppState>,
    id: i64,
}
impl Pending {
    fn finish(&mut self, end: i64, results: Option<String>) {
        if self.id == 0 {
            return;
        }
        if store(&self.st,|db,owner|{
        db.execute("UPDATE batch_jobs SET end_ms=?1,results=COALESCE(?2,results) WHERE id=?3 AND owner=?4",
            params![end,results,self.id,owner])?;
        trim(db,owner)
    }).is_ok(){self.id=0;}else{eprintln!("批量任务结果未能保存");}
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.finish(0, None)
    }
}

pub async fn record(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let kind = req
        .uri()
        .path()
        .strip_prefix("/api/devices/batch/")
        .unwrap_or("");
    if req.method() != Method::POST
        || !matches!(
            kind,
            "delete"
                | "wifi"
                | "sim"
                | "forward"
                | "enhanced-forward"
                | "config/write"
                | "config/preset/write"
                | "ota/upgrade"
                | "restart"
                | "slot-restart"
        )
    {
        return next.run(req).await;
    }
    let kind = kind.to_owned();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 2 * 1024 * 1024).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let ids = targets(&bytes);
    let req = Request::from_parts(parts, Body::from(bytes));
    let Some(ids) = ids else {
        return next.run(req).await;
    };
    let id = store(&st, |db, owner| {
        db.execute(
            "INSERT INTO batch_jobs(owner,kind,start_ms,run,results) VALUES(?1,?2,?3,?4,?5)",
            params![
                owner,
                kind,
                now(),
                boot(),
                summarize(&ids, &Value::Null, 0).to_string()
            ],
        )?;
        Ok(db.last_insert_rowid())
    });
    let Ok(id) = id else {
        eprintln!("批量任务记录暂不可用");
        return next.run(req).await;
    };
    let mut job = Pending { st, id };
    // Only the bounded JSON responses of the batch routes reach this point.
    let (parts, body) = next.run(req).await.into_parts();
    let Ok(bytes) = to_bytes(body, 2 * 1024 * 1024).await else {
        return ApiError::internal("任务返回中断，请核查设备").into_response();
    };
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    job.finish(
        now(),
        Some(summarize(&ids, &body, parts.status.as_u16()).to_string()),
    );
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn records_only_status_and_ids() {
        let value = summarize(
            &[1, 2, 3],
            &json!({"results":[{"id":1,"ok":false,"rollback":"conflict","snapshot_id":4,"error":"private"},{"id":2,"ok":true,"ip":"private","snapshot_id":5,"rollback":"not_needed"}]}),
            200,
        );
        assert_eq!(
            value,
            json!([{"id":1,"status":"failed","rollback":"conflict","snapshot_id":4},{"id":2,"status":"success","snapshot_id":5},{"id":3,"status":"unknown"}])
        );
        assert_eq!(targets(br#"{"device_ids":[2,1,2]}"#), Some(vec![2, 1]));
    }
    #[test]
    fn retain_finished_per_owner_and_preserve_running() {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        for i in 1..=32 {
            db.execute("INSERT INTO batch_jobs(owner,kind,start_ms,end_ms,run,results) VALUES('a','wifi',?1,?1,0,'[]')",[i]).unwrap();
        }
        db.execute("INSERT INTO batch_jobs(owner,kind,start_ms,run,results) VALUES('a','wifi',0,?1,'[]'),('b','wifi',0,0,'[]')",[boot()]).unwrap();
        init(&db).unwrap();
        trim(&db, "a").unwrap();
        let n = db
            .query_row(
                "SELECT count(*),count(end_ms),sum(end_ms=0) FROM batch_jobs",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(n, (32, 31, 1));
    }

    #[tokio::test]
    async fn batch_history_survives_reopen_and_clears_only_selected() {
        use crate::config::Config;
        use tower::ServiceExt;
        let path =
            std::env::temp_dir().join(format!("job-{}-{}.sqlite", std::process::id(), now()));
        let create = || {
            let cfg = Config::from_map(&std::collections::HashMap::from([
                ("BMDB".into(), path.display().to_string()),
                ("BMUIPASS".into(), "mock-only-example-55".into()),
            ]))
            .unwrap();
            let st = AppState::new(cfg).unwrap();
            router().route("/api/devices/batch/config/write",post(|Json(data):Json<Value>|async move{
                assert_eq!(data["device_ids"],json!([8]));
                Json(json!({"results":[{"id":8,"ok":false,"rollback":"ok","error":"private"}]}))
            })).layer(axum::middleware::from_fn_with_state(st.clone(),record)).with_state(st)
        };
        async fn send(app: Router, path: &str, method: Method, body: Value) -> Value {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            serde_json::from_slice(&to_bytes(res.into_body(), 10000).await.unwrap()).unwrap()
        }
        let result = send(
            create(),
            "/api/devices/batch/config/write",
            Method::POST,
            json!({"device_ids":[8]}),
        )
        .await;
        assert_eq!(result["results"][0]["error"], "private");
        let app = create();
        let saved = send(app.clone(), "/api/jobs", Method::GET, Value::Null).await;
        assert_eq!(
            saved["items"][0]["devices"][0],
            json!({"id":8,"status":"failed","rollback":"ok"})
        );
        assert!(!saved.to_string().contains("private"));
        send(
            app.clone(),
            "/api/jobs/clear",
            Method::POST,
            json!({"ids":[saved["items"][0]["key"]]}),
        )
        .await;
        assert_eq!(
            send(app, "/api/jobs", Method::GET, Value::Null).await["items"],
            json!([])
        );
        let _ = std::fs::remove_file(path);
    }
}
