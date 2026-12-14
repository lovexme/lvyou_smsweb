//! Read-only fleet dashboard. Sampling reads SQLite only and never contacts devices.
use crate::{db::now_ts, devices::derived_status_with_window, error::ApiError, AppState};
use axum::{extract::State, Json};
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
                    "OK" if (0..=99).contains(&signal) => {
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
        if details && !issues.is_empty() {
            out.warnings
                .push(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
                "last":last,"online":online,"issues":issues}));
        }
    }
    Ok(out)
}

fn sample(db: &Connection, now: i64, window: i64) -> Result<()> {
    let f = fleet(db, now, window, false)?;
    db.execute(
        "INSERT OR REPLACE INTO fleet_samples VALUES(?1,?2,?3,?4,?5)",
        [now / 300 * 300, f.total, f.online, f.signal, f.count],
    )?;
    db.execute("DELETE FROM fleet_samples WHERE ts<?1", [now - 31 * DAY])?;
    Ok(())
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

fn summary(db: &Connection, now: i64, window: i64) -> Result<Value> {
    let f = fleet(db, now, window, true)?;
    let start = (now + ZONE).div_euclid(DAY) * DAY - ZONE - 6 * DAY;
    let mut days = Vec::new();
    for i in 0..7 {
        let a = start + i * DAY;
        let range = [a, (a + DAY).min(now + 1)];
        let count = |sql: &str| db.query_row(sql, range, |r| r.get::<_, i64>(0));
        let incoming =
            count("SELECT COUNT(*) FROM sms_inbox WHERE received_ts>=?1 AND received_ts<?2")?;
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
        "warnings":f.warnings,"days":days}),
    )
}

pub async fn overview(
    State(st): State<Arc<AppState>>,
) -> std::result::Result<Json<Value>, ApiError> {
    let err = || ApiError::internal("运维数据读取失败");
    tokio::task::spawn_blocking(move || {
        let db = st.db.0.lock().map_err(|_| err())?;
        summary(&db, now_ts(), st.config.heartbeat_window_secs)
            .map(Json)
            .map_err(|_| err())
    })
    .await
    .map_err(|_| err())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregates_calendar_and_signals_without_filling_gaps() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE devices(id,alias,devId,ip,lastSeen,sim1_status,sim2_status,sim1signal,sim2signal,identity_unconfirmed);
        CREATE TABLE sms_sent(created_ts,status); CREATE TABLE sms_inbox(received_ts);
        CREATE TABLE call_records(started_ts);
        INSERT INTO devices VALUES(1,'A','','',864000,'OK','NOSIM',70,0,0),(2,'B','','',863699,'OK','',10,0,0);
        INSERT INTO sms_sent VALUES(835200,'failed'),(835199,'delivered');
        INSERT INTO sms_inbox VALUES(864000);INSERT INTO call_records VALUES(863998);").unwrap();
        init(&db).unwrap();
        sample(&db, 864000, 300).unwrap();
        let x = summary(&db, 864000, 300).unwrap();
        assert_eq!(x["online"], 1);
        assert_eq!(x["warnings"].as_array().unwrap().len(), 2);
        let days = &x["days"];
        assert_eq!(days[6]["signal"], 70.0);
        assert_eq!(days[6]["online"], 50.0);
        assert_eq!(days[6]["failed"], 1);
        assert_eq!(days[6]["incoming"], 1);
        assert_eq!(days[6]["calls"], 1);
        assert_eq!(days[5]["delivered"], 1);
        assert!(days[5]["online"].is_null());
    }
}
