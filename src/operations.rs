//! Read-only fleet dashboard. Sampling reads SQLite only and never contacts devices.
use crate::{db::now_ts, devices::derived_status_with_window, error::ApiError, AppState};
use axum::{
    extract::{Query, State},
    Json,
};
use rusqlite::{Connection, Result};
use serde_json::{json, Value};
use std::sync::Arc;

const DAY: i64 = 86400;
const ZONE: i64 = 8 * 3600;
pub fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS fleet_samples(
          ts INTEGER PRIMARY KEY, total INTEGER NOT NULL, online INTEGER NOT NULL,
          signal_sum INTEGER NOT NULL, signal_n INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS fleet_history(
           device_id INTEGER NOT NULL, ts INTEGER NOT NULL, online INTEGER NOT NULL,
           issues TEXT NOT NULL, signal INTEGER, change TEXT NOT NULL,
           PRIMARY KEY(device_id,ts));
         CREATE INDEX IF NOT EXISTS fleet_history_ts ON fleet_history(ts);
         CREATE INDEX IF NOT EXISTS ops_sent_created ON sms_sent(created_ts);
         CREATE INDEX IF NOT EXISTS ops_calls_started ON call_records(started_ts);",
    )
}

#[derive(Default)]
struct Fleet {
    total: i64,
    online: i64,
    signal: i64,
    count: i64,
    warnings: Vec<Value>,
    devices: Vec<Value>,
}

fn fleet(db: &Connection, now: i64, window: i64, details: bool) -> Result<Fleet> {
    let mut out = Fleet::default();
    let mut stmt = db.prepare(
        "SELECT id, COALESCE(NULLIF(alias,''),NULLIF(devId,''),ip,''),
         CAST(COALESCE(lastSeen,0) AS INTEGER), COALESCE(sim1_status,''),COALESCE(sim2_status,''),
         CAST(COALESCE(sim1signal,0) AS INTEGER), CAST(COALESCE(sim2signal,0) AS INTEGER),
         COALESCE(identity_unconfirmed,0) FROM devices ORDER BY id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        out.total += 1;
        let last: i64 = r.get(2)?;
        let online = derived_status_with_window(last, now, window) == "online";
        let start_signal = out.signal;
        let start_count = out.count;
        let mut issues = Vec::new();
        if r.get::<_, i64>(7)? != 0 {
            issues.push("设备身份未确认".to_owned());
        }
        if !online {
            issues.push(
                if last == 0 {
                    "尚无在线记录"
                } else {
                    "超过在线时间窗"
                }
                .into(),
            );
        } else {
            out.online += 1;
            for slot in 0..2 {
                let state = r.get::<_, String>(slot + 3)?.to_ascii_uppercase();
                let signal: i64 = r.get(slot + 5)?;
                let reason = match state.as_str() {
                    "NOSIM" => "未检测到卡",
                    "NS" => "未注册网络",
                    "PIN" => "卡被锁定",
                    "LT" => "服务受限",
                    // Legacy databases use zero for absent samples.
                    "OK" if (1..=99).contains(&signal) => {
                        out.signal += signal;
                        out.count += 1;
                        if signal < 20 {
                            "信号弱"
                        } else {
                            continue;
                        }
                    }
                    _ => continue,
                };
                issues.push(format!("SIM{} · {reason}", slot + 1));
            }
        }
        let id: i64 = r.get(0)?;
        let n = out.count - start_count;
        let signal = (n > 0).then(|| (out.signal - start_signal) / n);
        if !details {
            record(db, id, now, online, &issues.join(" / "), signal)?;
        } else {
            out.devices
                .push(json!({"id":id,"name":r.get::<_,String>(1)?,"online":online}));
        }
        if details && !issues.is_empty() {
            out.warnings
                .push(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
                "last":last,"online":online,"issues":issues}));
        }
    }
    Ok(out)
}

fn record(
    db: &Connection,
    id: i64,
    now: i64,
    online: bool,
    issues: &str,
    signal: Option<i64>,
) -> Result<()> {
    use rusqlite::OptionalExtension;
    let previous = db.prepare_cached("SELECT online, issues, signal FROM fleet_history WHERE device_id=?1 ORDER BY ts DESC LIMIT 1")?
        .query_row([id], |r| Ok((r.get::<_,bool>(0)?, r.get::<_,String>(1)?, r.get::<_,Option<i64>>(2)?))).optional()?;
    let change = match previous {
        None => "首次采样",
        Some((was, _, _)) if was != online => {
            if online {
                "恢复在线"
            } else {
                "设备离线"
            }
        }
        Some((_, old, _)) if old != issues => {
            if issues.is_empty() {
                "异常解除"
            } else {
                "告警变化"
            }
        }
        Some((_, _, old)) if old != signal => "信号变化",
        _ => return Ok(()),
    };
    db.prepare_cached("INSERT OR REPLACE INTO fleet_history(device_id,ts,online,issues,signal,change) VALUES(?1,?2,?3,?4,?5,?6)")?
        .execute(rusqlite::params![id,now,online,issues,signal,change])?;
    Ok(())
}
fn history(db: &Connection, id: Option<i64>) -> Result<Vec<Value>> {
    let filter = if id.is_some() {
        "WHERE h.device_id=?1"
    } else {
        ""
    };
    let sql = format!("SELECT h.device_id, h.ts, h.online, h.issues, h.signal, h.change
        FROM fleet_history h JOIN devices d ON h.device_id=d.id {filter} ORDER BY h.ts DESC, h.device_id DESC LIMIT 100");
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(id), |r| Ok(json!({
        "id":r.get::<_,i64>(0)?,"ts":r.get::<_,i64>(1)?,"online":r.get::<_,bool>(2)?,
        "issues":r.get::<_,String>(3)?,"signal":r.get::<_,Option<i64>>(4)?,"change":r.get::<_,String>(5)?
    })))?;
    rows.collect()
}
fn sample(conn: &Connection, now: i64, window: i64) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let db = &tx;
    db.execute("DELETE FROM fleet_history WHERE ts<?1", [now - 31 * DAY])?;
    let f = fleet(db, now, window, false)?;
    db.execute(
        "INSERT OR REPLACE INTO fleet_samples VALUES(?1,?2,?3,?4,?5)",
        [now / 300 * 300, f.total, f.online, f.signal, f.count],
    )?;
    db.execute("DELETE FROM fleet_samples WHERE ts<?1", [now - 31 * DAY])?;
    tx.commit()
}

pub fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(300));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let st = state.clone();
            let result = tokio::task::spawn_blocking(move || {
                st.db.0.lock().ok().is_some_and(|db| {
                    sample(&db, now_ts(), st.config.heartbeat_window_secs).is_ok()
                })
            })
            .await;
            if !matches!(result, Ok(true)) {
                eprintln!("设备汇总采样失败，下一周期重试");
            }
        }
    });
}

// Two bounded range queries for the rolling series, including the current hour.
fn hourly(db: &Connection, now: i64) -> Result<Vec<Value>> {
    let start = now.div_euclid(3600) * 3600 - 23 * 3600;
    let mut hours: Vec<_> = (0..24)
        .map(|i| json!({"hour":start+i*3600,"incoming":0,"outgoing":0}))
        .collect();
    for (field, sql) in [
        ("incoming", "SELECT (received_ts-?1)/3600, COUNT(*) FROM sms_inbox WHERE received_ts BETWEEN ?1 AND ?2 GROUP BY 1"),
        ("outgoing", "SELECT (created_ts-?1)/3600, COUNT(*) FROM sms_sent WHERE created_ts BETWEEN ?1 AND ?2 GROUP BY 1"),
    ] {
        let mut stmt = db.prepare(sql)?;
        let mut rows = stmt.query([start, now])?;
        while let Some(row) = rows.next()? {
            if let Some(hour) = hours.get_mut(row.get::<_, usize>(0)?) {
                hour[field] = json!(row.get::<_, i64>(1)?);
            }
        }
    }
    Ok(hours)
}

pub(crate) fn week_start(now: i64) -> i64 {
    (now + ZONE).div_euclid(DAY) * DAY - ZONE - 6 * DAY
}

fn summary(db: &Connection, now: i64, window: i64) -> Result<Value> {
    let f = fleet(db, now, window, true)?;
    // Match the unfiltered numbers page, including offline cards with known numbers.
    let sim_count: i64 = db.query_row(
        "SELECT COUNT(NULLIF(TRIM(sim1number),'')) + COUNT(NULLIF(TRIM(sim2number),'')) FROM devices",
        [], |row| row.get(0),
    )?;
    let hours = hourly(db, now)?;
    let start = week_start(now);
    let mut days = Vec::new();
    for i in 0..7 {
        let a = start + i * DAY;
        let range = [a, (a + DAY).min(now + 1)];
        let count = |sql: &str| db.query_row(sql, range, |r| r.get::<_, i64>(0));
        let incoming = count(
            "SELECT COUNT(*) + COALESCE((SELECT total FROM ops_expired_incoming WHERE day=?1),0)
                   FROM sms_inbox WHERE received_ts>=?1 AND received_ts<?2",
        )?;
        let calls =
            count("SELECT COUNT(*) FROM call_records WHERE started_ts>=?1 AND started_ts<?2")?;
        let (sent, failed, delivered): (i64, i64, i64) = db.query_row(
            "SELECT COUNT(*),COUNT(CASE WHEN status='failed' THEN 1 END),
            COUNT(CASE WHEN status='delivered' THEN 1 END) FROM sms_sent
            WHERE created_ts>=?1 AND created_ts<?2",
            range,
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let (online, signal): (Option<f64>, Option<f64>) = db.query_row(
            "SELECT round(100.0*sum(online)/nullif(sum(total),0),1),
            round(1.0*sum(signal_sum)/nullif(sum(signal_n),0),1)
            FROM fleet_samples WHERE ts>=?1 AND ts<?2",
            range,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        days.push(
            json!({"day":a,"incoming":incoming,"outgoing":sent,"failed":failed,
            "delivered":delivered,"calls":calls,"online":online,"signal":signal}),
        );
    }
    Ok(
        json!({"ok":true,"ts":now,"window":window,"total":f.total,"online":f.online,
        "warnings":f.warnings,"hours":hours,"sim_count":sim_count,"days":days,"devices":f.devices}),
    )
}

#[derive(serde::Deserialize)]
pub struct HistoryQuery {
    device_id: Option<i64>,
}
pub async fn overview(
    Query(query): Query<HistoryQuery>,
    State(st): State<Arc<AppState>>,
) -> std::result::Result<Json<Value>, ApiError> {
    let err = || ApiError::internal("运维数据读取失败");
    tokio::task::spawn_blocking(move || {
        let db = st.db.0.lock().map_err(|_| err())?;
        let mut data =
            summary(&db, now_ts(), st.config.heartbeat_window_secs).map_err(|_| err())?;
        data["history"] = Value::Array(history(&db, query.device_id).map_err(|_| err())?);
        Ok(Json(data))
    })
    .await
    .map_err(|_| err())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracks_changes_without_duplicate_reminders() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE devices(id INTEGER PRIMARY KEY);INSERT INTO devices VALUES(1),(2);CREATE TABLE sms_sent(created_ts);CREATE TABLE call_records(started_ts);").unwrap();
        init(&db).unwrap();
        record(&db, 1, 100, true, "", Some(80)).unwrap();
        record(&db, 1, 400, true, "", Some(80)).unwrap();
        record(&db, 1, 700, false, "离线", None).unwrap();
        record(&db, 1, 1000, true, "信号弱", Some(12)).unwrap();
        record(&db, 1, 1300, true, "", Some(60)).unwrap();
        record(&db, 1, 1600, true, "", Some(90)).unwrap();
        record(&db, 2, 1600, true, "", Some(70)).unwrap();
        let h = history(&db, Some(1)).unwrap();
        assert_eq!(h.len(), 5);
        assert_eq!(h[0]["change"], "信号变化");
        assert_eq!(h[1]["change"], "异常解除");
        assert_eq!(h[2]["change"], "恢复在线");
        assert_eq!(h[3]["change"], "设备离线");
        assert_eq!(history(&db, None).unwrap().len(), 6);
    }
    #[test]
    fn aggregates_calendar_and_signals_without_filling_gaps() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE devices(id,alias,devId,ip,lastSeen,sim1_status,sim2_status,sim1signal,sim2signal,identity_unconfirmed,sim1number,sim2number);
        CREATE TABLE sms_sent(created_ts,status); CREATE TABLE sms_inbox(received_ts,is_read); CREATE TABLE ops_expired_incoming(day INTEGER PRIMARY KEY,total);
        CREATE TABLE call_records(started_ts);
        INSERT INTO devices VALUES(1,'A','','',864000,'OK','NOSIM',70,0,0,'123',' '),(2,'B','','',863699,'OK','',10,0,0,'456',NULL);
        INSERT INTO sms_sent VALUES(835200,'failed'),(835199,'delivered');
        INSERT INTO sms_inbox VALUES(864000,0);INSERT INTO call_records VALUES(863998);").unwrap();
        init(&db).unwrap();
        sample(&db, 864000, 300).unwrap();
        let x = summary(&db, 864000, 300).unwrap();
        assert_eq!(x["online"], 1);
        assert_eq!(x["sim_count"], 2);
        assert_eq!(x["hours"].as_array().unwrap().len(), 24);
        assert_eq!(x["hours"][23]["incoming"], 1);
        assert_eq!(x["hours"][15]["outgoing"], 1);
        assert_eq!(x["hours"][14]["outgoing"], 1);
        db.execute_batch("INSERT INTO sms_inbox VALUES(781199,1),(781200,1),(864001,0)").unwrap();
        let hours = hourly(&db, 864000).unwrap();
        assert_eq!(hours[0]["incoming"], 1);
        assert_eq!(hours[23]["incoming"], 1);
        assert_eq!(x["warnings"].as_array().unwrap().len(), 2);
        let days = &x["days"];
        assert_eq!(days[6]["signal"], 70.0);
        assert_eq!(days[6]["online"], 50.0);
        assert_eq!(days[6]["failed"], 1);
        assert_eq!(days[6]["incoming"], 1);
        assert_eq!(days[6]["calls"], 1);
        assert_eq!(days[5]["delivered"], 1);
        assert!(days[5]["online"].is_null());

        db.execute_batch("INSERT INTO devices VALUES(3,'C','','',864000,'OK','OK',0,NULL,0,NULL,NULL)")
            .unwrap();
        let stats = fleet(&db, 864000, 300, true).unwrap();
        assert_eq!(
            (
                stats.online,
                stats.count,
                stats.signal,
                stats.warnings.len()
            ),
            (2, 1, 70, 2)
        );
        db.execute_batch("INSERT INTO sms_inbox VALUES(691200,1),(691200,0),(86400,1)")
            .unwrap();
        for expected in [2, 0] {
            let tx = db.unchecked_transaction().unwrap();
            assert_eq!(
                crate::db::Db::expire_read(&tx, 777600, 864000).unwrap(),
                expected
            );
            tx.commit().unwrap();
            let merged = summary(&db, 864000, 300).unwrap();
            assert_eq!(merged["days"][4]["incoming"], 2);
            assert_eq!(merged["hours"], serde_json::Value::Array(hours.clone()));
            assert_eq!(merged["sim_count"], 2);
        }
        let tx = db.unchecked_transaction().unwrap();
        crate::db::Db::expire_read(&tx, 1728000, 1814400).unwrap();
        assert_eq!(
            tx.query_row("SELECT COUNT(*) FROM ops_expired_incoming", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
