//! A failed event purge must roll back both the inbox and the daily count.
use lvyou_smsweb_rust::{config::Config, db::now_ts, inbox_routes::cleanup_read_inbox, AppState};
use std::collections::HashMap;

#[test]
fn retention_atomic_across_lazy_cleanup_and_reopen() {
    let now = now_ts();
    let dir = std::env::temp_dir().join(format!("lvyou-retention-{}-{now}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let settings = HashMap::from([
        (
            "BMDB".into(),
            dir.join("data.db").to_string_lossy().into_owned(),
        ),
        ("BMUIPASS".into(), "mock-only-retention-555".into()),
        ("BMPUSHRETENTIONDAYS".into(), "1".into()),
    ]);
    let open = || AppState::new(Config::from_map(&settings).unwrap()).unwrap();
    let state = open();
    let counts = |db: &rusqlite::Connection| -> (i64, i64, i64, i64) {
        db.query_row(
            "SELECT (SELECT COUNT(*) FROM sms_inbox),
        (SELECT COUNT(*) FROM push_events), (SELECT COUNT(*) FROM expired_sms_keys),
        (SELECT COALESCE(SUM(total),0) FROM ops_expired_incoming)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    {
        let db = state.db.0.lock().unwrap();
        // Simulate a pre-5.5.5 database without the aggregate table on next open.
        db.execute_batch("DROP TABLE ops_expired_incoming;")
            .unwrap();
    }
    drop(state);
    let state = open();
    {
        let db = state.db.0.lock().unwrap();
        db.execute(
            "INSERT INTO push_events(id,dedupe_key,msg_type,received_ts)
        VALUES(1,'read',501,?1),(2,'unread',501,?1)",
            [now - 172800],
        )
        .unwrap();
        db.execute_batch("INSERT INTO sms_inbox(event_id,received_ts,is_read)
        SELECT id,received_ts,id=1 FROM push_events;
        CREATE TRIGGER simulate_failure BEFORE DELETE ON push_events BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    }
    assert!(state.db.cleanup_push_events(1, now).is_err());
    {
        let db = state.db.0.lock().unwrap();
        assert_eq!(counts(&db), (2, 2, 0, 0));
        db.execute_batch("DROP TRIGGER simulate_failure").unwrap();
    }
    assert_eq!(cleanup_read_inbox(&state, 1).unwrap(), 1);
    assert_eq!(counts(&state.db.0.lock().unwrap()), (1, 2, 0, 1));
    assert_eq!(state.db.cleanup_push_events(1, now).unwrap(), 1);
    assert_eq!(counts(&state.db.0.lock().unwrap()), (1, 1, 1, 1));
    drop(state);
    let reopened = open();
    assert_eq!(counts(&reopened.db.0.lock().unwrap()), (1, 1, 1, 1));
    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}
