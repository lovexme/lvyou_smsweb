//! 后台探活与在线状态。
//!
//! 在线状态由最近一次确认通信的时间和在线窗口派生（默认 45 分钟）。
//! 未启用推送心跳时，后台按设置主动 ping（默认 40 分钟，0 为关闭）。
//! 常规轮次不重叠，每轮最多同时探测 16 台，成功后按设备实例和地址更新
//! lastSeen。失败只记入轮次统计，不延长在线时间，也不写逐台审计。
//!
//! 连接错误或超时先等待 2 秒重试一次。仍失败且最近在线的设备，在本轮
//! 结束后等待窗口余量的一半（5–60 秒）再复查一次。下轮开始或用户修改
//! 设置时取消复查。认证和业务错误不重试。

use crate::{
    ctrl::CtrlError,
    db::now_ts,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::Instant};

/// 单轮最多并发探测的设备数。
const PROBE_CONCURRENCY: usize = 16;
const PROBE_RETRY_DELAY: Duration = Duration::from_secs(2);

fn list_status(device_count: usize, result: Result<(), String>) -> ListStatus {
    match result {
        Ok(()) => ListStatus::Complete,
        Err(e) => {
            eprintln!("探活：读取设备列表失败: {e}");
            if device_count == 0 {
                ListStatus::Failed
            } else {
                ListStatus::Partial
            }
        }
    }
}

/// Only the read-only ping gets a second attempt, and only on transient transport errors.
async fn ping_with_retry<T, F, Fut>(mut ping: F, delay: Duration) -> Result<T, CtrlError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, CtrlError>>,
{
    match ping().await {
        Err(CtrlError::Timeout | CtrlError::Connect(_)) => {
            tokio::time::sleep(delay).await;
            ping().await
        }
        other => other,
    }
}

// Keep only an identity snapshot in the delayed queue. Never keep a password
// or send to an obsolete address after a scan or a device replacement.
struct Recheck {
    id: i64,
    instance: String,
    last_seen: i64,
}

enum ProbeResult {
    RetryLater(Recheck),
    Refreshed,
    NoResponse,
    RefreshFailed,
}

async fn probe_device(state: Arc<AppState>, dev: crate::devices::DeviceRecord) -> ProbeResult {
    if dev.ip.starts_with("__stale_") { return ProbeResult::NoResponse; }
    let target = dev.to_target();
    match ping_with_retry(|| state.ctrl.call(&target, "ping", &[]), PROBE_RETRY_DELAY).await {
        Ok(outcome) => {
            if crate::devices::verify_response_identity(&state, &dev, &outcome).is_err() {
                return ProbeResult::NoResponse;
            }
        }
        Err(CtrlError::Timeout | CtrlError::Connect(_))
            if dev.derived_status_window(now_ts(), state.config.heartbeat_window_secs)
                == "online" =>
        {
            return ProbeResult::RetryLater(Recheck {
                id: dev.id,
                instance: dev.instance_id,
                last_seen: dev.last_seen,
            });
        }
        Err(_) => return ProbeResult::NoResponse,
    }
    match state.db.touch_instance(&dev, now_ts(), "probe") {
        Ok(true) => ProbeResult::Refreshed,
        Ok(false) => ProbeResult::NoResponse,
        Err(_) => ProbeResult::RefreshFailed,
    }
}

const LAST_ROUND: &str = "probe_last_round";
const ROUND_HISTORY: &str = "probe_round_history";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ListStatus {
    #[default]
    Complete,
    Partial,
    Failed,
}

#[derive(Default, Serialize, Deserialize)]
struct RoundHistory {
    last_round: Option<Summary>,
    last_attempt: Option<Summary>,
}

impl RoundHistory {
    fn read(state: &AppState) -> Result<Self, String> {
        if let Some(value) = state.db.get_setting(ROUND_HISTORY)? {
            return serde_json::from_str(&value).map_err(|e| e.to_string());
        }
        let last_round = state
            .db
            .get_setting(LAST_ROUND)?
            .and_then(|value| serde_json::from_str::<Summary>(&value).ok());
        Ok(Self {
            last_round,
            last_attempt: None,
        })
    }

    fn apply(&mut self, summary: &Summary) {
        if summary.list_status == ListStatus::Complete
            && summary.storage_failed == 0
            && summary.task_failed == 0
        {
            self.last_round = Some(summary.clone());
        }
        self.last_attempt = Some(summary.clone());
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Summary {
    finished_ts: i64,
    duration_ms: u64,
    refreshed: usize,
    failed: usize,
    recovered: usize,
    #[serde(default)]
    list_status: ListStatus,
    #[serde(default)]
    storage_failed: usize,
    #[serde(default)]
    task_failed: usize,
}

impl Summary {
    fn store(&self, state: &AppState) {
        let result = RoundHistory::read(state).and_then(|mut history| {
            history.apply(self);
            state
                .db
                .set_setting(ROUND_HISTORY, &json!(history).to_string())
        });
        if let Err(e) = result {
            eprintln!("探活：保存统计失败 {e}");
        }
    }
}

/// Single pass for manual callers. The scheduler alone owns delayed rechecks.
pub async fn probe_round(state: Arc<AppState>) -> (usize, usize) {
    let (summary, _) = run_round(state).await;
    (summary.refreshed, summary.failed)
}

async fn run_round(state: Arc<AppState>) -> (Summary, Vec<Recheck>) {
    let started = Instant::now();
    let (devices, list_result) = state.db.probe_devices();
    let list_status = list_status(devices.len(), list_result);
    let mut devices = devices.into_iter();
    let mut pending = Vec::new();
    let mut tasks = JoinSet::new();
    for dev in devices.by_ref().take(PROBE_CONCURRENCY) {
        tasks.spawn(probe_device(state.clone(), dev));
    }

    let (mut ok, mut no_response, mut refresh_fail, mut task_fail) = (0, 0, 0, 0);
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(ProbeResult::Refreshed) => ok += 1,
            Ok(ProbeResult::RetryLater(item)) => pending.push(item),
            Ok(ProbeResult::NoResponse) => no_response += 1,
            Ok(ProbeResult::RefreshFailed) => refresh_fail += 1,
            Err(_) => task_fail += 1,
        }
        // Refill a free slot immediately instead of waiting for the slowest peer.
        if let Some(dev) = devices.next() {
            tasks.spawn(probe_device(state.clone(), dev));
        }
    }

    if refresh_fail > 0 || task_fail > 0 {
        eprintln!("探活：{refresh_fail} 台状态写入失败，{task_fail} 个探活任务失败");
    }
    let summary = Summary {
        finished_ts: now_ts(),
        duration_ms: started.elapsed().as_millis() as u64,
        refreshed: ok,
        failed: pending.len() + no_response + refresh_fail + task_fail,
        recovered: 0,
        list_status,
        storage_failed: refresh_fail,
        task_failed: task_fail,
    };
    summary.store(&state);
    (summary, pending)
}

async fn recheck(state: Arc<AppState>, item: Recheck) -> bool {
    let Ok(Some(dev)) = state.db.get_device(item.id) else {
        return false;
    };
    if dev.ip.starts_with("__stale_") || dev.instance_id != item.instance || dev.last_seen != item.last_seen {
        return false;
    }
    match state.ctrl.call(&dev.to_target(), "ping", &[]).await {
        Ok(outcome) if crate::devices::verify_response_identity(&state, &dev, &outcome).is_ok() =>
            matches!(state.db.touch_instance(&dev, now_ts(), "probe"), Ok(true)),
        _ => false,
    }
}

// Rechecks only use idle time before the next normal pass. The scheduler
// cancels queued and in-flight pings on policy changes or at the next deadline.
async fn recheck_batch(state: Arc<AppState>, pending: Vec<Recheck>, summary: &mut Summary) {
    let mut items = pending.into_iter();
    let mut tasks = JoinSet::new();
    for item in items.by_ref().take(PROBE_CONCURRENCY) {
        tasks.spawn(recheck(state.clone(), item));
    }
    while let Some(result) = tasks.join_next().await {
        if matches!(result, Ok(true)) {
            summary.failed -= 1;
            summary.refreshed += 1;
            summary.recovered += 1;
        }
        if let Some(item) = items.next() {
            tasks.spawn(recheck(state.clone(), item));
        }
    }
}

fn recheck_delay(interval: i64, window: i64) -> Duration {
    Duration::from_secs(((window - interval) / 2).clamp(5, 60) as u64)
}

async fn follow_up(
    state: &Arc<AppState>,
    pending: Vec<Recheck>,
    summary: &mut Summary,
    delay: Duration,
    deadline: Instant,
) {
    if pending.is_empty() || Instant::now() + delay >= deadline {
        return;
    }
    tokio::select! {
        biased;
        _ = state.probe_policy_changed.notified() => {}
        _ = tokio::time::sleep_until(deadline) => {}
        _ = async {
            tokio::time::sleep(delay).await;
            recheck_batch(state.clone(), pending, summary).await;
        } => {}
    }
    if summary.recovered > 0 {
        summary.store(state);
        println!(
            "探活复查: 已恢复 {}，仍未刷新 {}",
            summary.recovered, summary.failed
        );
    }
}

const SETTING_INTERVAL: &str = "probe_interval_override_secs";
const MIN_INTERVAL_SECS: i64 = 300;

fn valid_override(seconds: i64, window: i64) -> bool {
    seconds == 0 || (seconds >= MIN_INTERVAL_SECS && seconds % 60 == 0 && seconds < window)
}

fn saved_override(state: &AppState) -> Result<Option<i64>, String> {
    Ok(state
        .db
        .get_setting(SETTING_INTERVAL)?
        .and_then(|text| text.parse().ok()))
}

fn effective_interval(override_secs: Option<i64>, configured: i64, window: i64) -> i64 {
    override_secs
        .filter(|&seconds| valid_override(seconds, window))
        .unwrap_or(configured)
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PolicyChange {
    Deployment,
    Custom { interval_seconds: i64 },
}

fn policy_json(state: &AppState, saved: Option<i64>, devices: i64) -> Json<Value> {
    let configured = state.config.probe_interval_secs;
    let window = state.config.heartbeat_window_secs;
    let history = RoundHistory::read(state).unwrap_or_default();
    Json(json!({
        "ok": true,
        "saved_interval_seconds": saved,
        "configured_interval_seconds": configured,
        "effective_interval_seconds": effective_interval(saved, configured, window),
        "override_applied": saved.is_some_and(|n| valid_override(n, window)),
        "minimum_interval_seconds": MIN_INTERVAL_SECS,
        "offline_window_seconds": window,
        "device_count": devices,
        "last_round": history.last_round,
        "last_attempt": history.last_attempt,
        "max_parallel": PROBE_CONCURRENCY
    }))
}

fn device_count(state: &AppState) -> ApiResult<i64> {
    state
        .db
        .lock_conn()
        .query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
        .map_err(|_| ApiError::internal("读取设备数量失败"))
}

pub(crate) async fn index(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let saved = saved_override(&state).map_err(|_| ApiError::internal("读取探活设置失败"))?;
    Ok(policy_json(&state, saved, device_count(&state)?))
}

pub(crate) async fn save(
    State(state): State<Arc<AppState>>,
    Json(change): Json<PolicyChange>,
) -> ApiResult<Json<Value>> {
    let window = state.config.heartbeat_window_secs;
    let saved = match change {
        PolicyChange::Deployment => None,
        PolicyChange::Custom { interval_seconds } if valid_override(interval_seconds, window) => {
            Some(interval_seconds)
        }
        PolicyChange::Custom { .. } => {
            return Err(ApiError::bad_request(
                "探活间隔应为至少 5 分钟的整数，且短于在线判定窗口；也可以关闭探活",
            ));
        }
    };
    let devices = device_count(&state)?;
    state
        .db
        .set_setting(
            SETTING_INTERVAL,
            &saved.map(|n| n.to_string()).unwrap_or_default(),
        )
        .map_err(|_| ApiError::internal("保存探活设置失败"))?;
    state.probe_policy_changed.notify_one();
    Ok(policy_json(&state, saved, devices))
}

fn next_round(last: Option<(Instant, Instant)>, period: Duration, now: Instant) -> Instant {
    let Some((started, finished)) = last else {
        return now;
    };
    // Start-to-start cadence in normal operation. When a large round runs
    // past its interval, wait another interval rather than hammering the fleet.
    let base = if finished.duration_since(started) >= period {
        finished
    } else {
        started
    };
    base.checked_add(period)
        .unwrap_or_else(|| now + Duration::from_secs(86_400))
}

/// Only one round may run at a time. A settings change wakes the timer
/// without interrupting a round that has already started.
pub fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let configured = state.config.probe_interval_secs;
        let window = state.config.heartbeat_window_secs;
        let mut active = configured;
        let mut logged = None;
        let mut last = None;
        loop {
            match saved_override(&state) {
                Ok(saved) => active = effective_interval(saved, configured, window),
                Err(_) => eprintln!("后台探活：无法读取设置，保留上一次间隔"),
            }
            if logged != Some(active) {
                logged = Some(active);
                if active == 0 {
                    println!("后台探活已关闭");
                } else {
                    println!("后台探活已启用，间隔 {active}s，在线窗口 {window}s");
                    if active >= window {
                        eprintln!("后台探活间隔 {active}s >= 在线窗口 {window}s，可能反复显示离线");
                    }
                }
            }
            if active <= 0 {
                state.probe_policy_changed.notified().await;
                continue;
            }
            let deadline = next_round(last, Duration::from_secs(active as u64), Instant::now());
            tokio::select! {
                biased;
                _ = state.probe_policy_changed.notified() => continue,
                _ = tokio::time::sleep_until(deadline) => {}
            }
            let started = Instant::now();
            let (mut summary, pending) = run_round(state.clone()).await;
            last = Some((started, Instant::now()));
            if summary.list_status != ListStatus::Complete {
                eprintln!("探活未完整执行：设备列表状态 {:?}", summary.list_status);
            } else if summary.failed > 0 {
                println!(
                    "探活完成: 已刷新 {}，未刷新 {}",
                    summary.refreshed, summary.failed
                );
            }
            let deadline = next_round(last, Duration::from_secs(active as u64), Instant::now());
            follow_up(
                &state,
                pending,
                &mut summary,
                recheck_delay(active, window),
                deadline,
            )
            .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_distinguishes_empty_failed_and_partial() {
        assert_eq!(list_status(0, Ok(())), ListStatus::Complete);
        assert_eq!(list_status(0, Err("fixture".into())), ListStatus::Failed);
        assert_eq!(list_status(200, Err("fixture".into())), ListStatus::Partial);
    }

    #[test]
    fn incomplete_attempt_preserves_previous_complete_round() {
        let mut history = RoundHistory::default();
        let mut summary: Summary = serde_json::from_value(json!({
            "finished_ts":1,"duration_ms":12,"refreshed":0,"failed":0,"recovered":0
        }))
        .unwrap();
        history.apply(&summary);
        summary.finished_ts += 1;
        summary.list_status = ListStatus::Failed;
        history.apply(&summary);
        assert_eq!(history.last_round.as_ref().unwrap().finished_ts, 1);
        assert_eq!(
            history.last_attempt.as_ref().unwrap().list_status,
            ListStatus::Failed
        );
        summary.list_status = ListStatus::Complete;
        summary.storage_failed = 1;
        history.apply(&summary);
        assert_eq!(history.last_round.unwrap().finished_ts, 1);
    }

    #[tokio::test]
    async fn empty_database_and_list_failure_have_different_persisted_results() {
        let dir = std::env::temp_dir().join(crate::db::new_instance_id());
        let state = AppState::new(
            crate::config::Config::from_map(&std::collections::HashMap::from([
                (
                    "BMDB".into(),
                    dir.join("test.db").to_string_lossy().into_owned(),
                ),
                ("BMUIPASS".into(), "Probe!fixture-12345".into()),
            ]))
            .unwrap(),
        )
        .unwrap();
        let (summary, pending) = run_round(state.clone()).await;
        assert_eq!(summary.list_status, ListStatus::Complete);
        assert!(pending.is_empty());
        assert_eq!(summary.refreshed + summary.failed, 0);
        state
            .db
            .lock_conn()
            .execute_batch("ALTER TABLE devices RENAME TO fixture_devices")
            .unwrap();
        let (summary, pending) = run_round(state.clone()).await;
        assert_eq!(summary.list_status, ListStatus::Failed);
        assert!(pending.is_empty());
        state
            .db
            .lock_conn()
            .execute_batch("ALTER TABLE fixture_devices RENAME TO devices")
            .unwrap();
        let response = policy_json(&state, None, 0).0;
        assert_eq!(response["last_round"]["list_status"], "complete");
        assert_eq!(response["last_attempt"]["list_status"], "failed");
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn override_respects_deployment_window_and_disable() {
        assert_eq!(effective_interval(None, 2400, 2700), 2400);
        assert_eq!(effective_interval(Some(0), 2400, 2700), 0);
        assert_eq!(effective_interval(Some(600), 2400, 2700), 600);
        assert_eq!(effective_interval(Some(1200), 0, 900), 0);
        assert!(!valid_override(2700, 2700));
        assert!(!valid_override(299, 2700));
        assert!(!valid_override(601, 2700));
        assert!(valid_override(300, 2700));
    }

    #[test]
    fn long_round_waits_rather_than_running_back_to_back() {
        let start = Instant::now();
        let period = Duration::from_secs(600);
        let quick = start + Duration::from_secs(5);
        let slow = start + Duration::from_secs(800);
        assert_eq!(next_round(None, period, start), start);
        assert_eq!(
            next_round(Some((start, quick)), period, quick),
            start + period
        );
        assert_eq!(next_round(Some((start, slow)), period, slow), slow + period);
    }

    #[test]
    fn probe_concurrency_is_sane() {
        assert!(PROBE_CONCURRENCY > 0 && PROBE_CONCURRENCY <= 64);
    }

    #[tokio::test]
    async fn isolated_transport_failure_retries_and_recovers() {
        let mut replies = [Err(CtrlError::Timeout), Ok(7)].into_iter();
        assert_eq!(
            ping_with_retry(
                || std::future::ready(replies.next().expect("at most two attempts")),
                Duration::ZERO
            )
            .await
            .unwrap(),
            7
        );
        assert!(replies.next().is_none());
    }

    #[tokio::test]
    async fn probe_retry_is_bounded_and_does_not_retry_auth_failures() {
        let mut attempts = 0;
        let response = ping_with_retry(
            || {
                attempts += 1;
                std::future::ready(Err::<(), _>(CtrlError::Connect("mock".into())))
            },
            Duration::ZERO,
        )
        .await;
        assert!(matches!(response, Err(CtrlError::Connect(_))));
        assert_eq!(attempts, 2);

        let mut attempts = 0;
        let response = ping_with_retry(
            || {
                attempts += 1;
                std::future::ready(Err::<(), _>(CtrlError::AuthFailed("mock".into())))
            },
            Duration::ZERO,
        )
        .await;
        assert!(matches!(response, Err(CtrlError::AuthFailed(_))));
        assert_eq!(attempts, 1);
    }

    #[tokio::test]
    async fn delayed_recheck_recovers_only_unchanged_recently_online_devices() {
        use crate::{config::Config, devices::NewDevice, mock_device::spawn_mock};
        use std::collections::HashMap;

        assert_eq!(recheck_delay(2400, 2700), Duration::from_secs(60));
        assert!(recheck_delay(2640, 2700) < Duration::from_secs(60));
        let dir = std::env::temp_dir().join(crate::db::new_instance_id());
        let state = AppState::new(
            Config::from_map(&HashMap::from([
                (
                    "BMDB".into(),
                    dir.join("test.db").to_string_lossy().into_owned(),
                ),
                ("BMUIPASS".into(), "Strong!pass-556".into()),
                ("BMDEVALLOWLOOPBACK".into(), "1".into()),
                ("BMCTRLTIMEOUTMS".into(), "500".into()),
            ]))
            .unwrap(),
        )
        .unwrap();
        let (addr, mock) = spawn_mock(Default::default()).await;
        let id = state
            .db
            .insert_device(&NewDevice {
                ip: addr.ip().to_string(),
                port: addr.port() as i64,
                user: "admin".into(),
                passwd: "mock-pass".into(),
                ..Default::default()
            })
            .unwrap();
        let last_seen = now_ts() - 2400;
        state.db.touch_last_seen(id, last_seen).unwrap();
        let queued = || Recheck {
            id,
            instance: state.db.get_device(id).unwrap().unwrap().instance_id,
            last_seen,
        };

        mock.set_delay_ms(1000);
        let (mut summary, pending) = run_round(state.clone()).await;
        assert_eq!(
            (summary.refreshed, summary.failed, pending.len()),
            (0, 1, 1)
        );
        assert_eq!(
            state.db.get_device(id).unwrap().unwrap().last_seen,
            last_seen
        );
        mock.set_delay_ms(0);
        let before = mock.requests_snapshot().len();
        let deadline = Instant::now() + Duration::from_secs(10);
        // A policy update or a superseding normal round drops the extra work.
        state.probe_policy_changed.notify_one();
        follow_up(
            &state,
            vec![queued()],
            &mut summary,
            Duration::ZERO,
            deadline,
        )
        .await;
        follow_up(
            &state,
            vec![queued()],
            &mut summary,
            Duration::ZERO,
            Instant::now(),
        )
        .await;
        let mut old = queued();
        old.instance = "replaced".into();
        assert!(!recheck(state.clone(), old).await);
        assert_eq!(mock.requests_snapshot().len(), before);
        follow_up(&state, pending, &mut summary, Duration::ZERO, deadline).await;
        assert_eq!(
            (summary.refreshed, summary.failed, summary.recovered),
            (1, 0, 1)
        );
        assert_eq!(policy_json(&state, None, 1).0["last_round"]["recovered"], 1);
        let after = mock.requests_snapshot().len();
        assert!(after > before);
        // A fresh heartbeat/scan or previous success obsoletes the old retry.
        assert!(!recheck(state.clone(), queued()).await);
        assert_eq!(mock.requests_snapshot().len(), after);
        drop(state);
        let _ = std::fs::remove_dir_all(dir);
    }
}
