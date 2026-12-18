//! 后台定时探活（v5.4.1）。
//!
//! 背景：Rust 版在线状态由 `lastSeen` 派生（`devices::derived_status_with_window`，
//! 窗口 = `BMHEARTBEATWINDOWSECS`，默认 2700 秒 = 45 分钟），而 `lastSeen` 只在
//! 用户主动操作（ping/stat/readcard/扫描）成功时更新。设备是被动 HTTP 服务，
//! 不会自己上报；未启用推送接收（`BMPUSHSECRET`）时，超过窗口后所有设备都会
//! 显示离线。
//!
//! 原 Python 版没有离线判定（`status` 只在扫描成功时写 "online"，永不复位），
//! 所以从不出现误判，但也无法反映真实离线。
//!
//! 本模块补上后台探活：每 `BMPROBEINTERVALSECS`（默认 2400 = 40 分钟，0=关闭）
//! 轮询一遍全部设备，对每台调 `ping`，成功即 `touch_with_source(.., "probe")`。
//! 失败不写库（保持原 `lastSeen` 不动），让派生判定自然过渡到 offline。
//!
//! **关键约束**：探活间隔必须 < 在线窗口，否则设备会在两次探活之间掉线。
//! 默认 2400 < 2700：一次暂时的连接错误或超时会在本轮重试一次；
//! 若整轮仍失败，设备在距离上次成功超过 45 分钟后显示离线。
//!
//! 设计约束：
//! - 只刷新在线状态和 lastSeen 来源，不更新设备配置或 SIM 信息；
//! - 单轮内设备并发探测（上限 16），避免设备多时串行拖长间隔；
//! - 探活失败不产生审计日志（与用户主动操作区分，避免刷屏）；
//! - 关闭时不发送探活请求，等待设置页唤醒。

use crate::{
    ctrl::CtrlError,
    db::now_ts,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::Instant};

/// 单轮最多并发探测的设备数。
const PROBE_CONCURRENCY: usize = 16;
const PROBE_RETRY_DELAY: Duration = Duration::from_secs(2);

/// 取全部设备（分页拉完，避免单页上限截断）。
fn all_devices(state: &AppState) -> Vec<crate::devices::DeviceRecord> {
    let mut out = Vec::new();
    let page_size = 200;
    let mut page = 1;
    loop {
        match state.db.list_devices(page, page_size, "", "", now_ts()) {
            Ok((items, _total, _online, _offline)) => {
                let n = items.len();
                out.extend(items);
                if n < page_size as usize {
                    break;
                }
                page += 1;
                if page > 1000 {
                    // 防御性上限，正常不会到
                    break;
                }
            }
            Err(e) => {
                eprintln!("探活：读取设备列表失败: {e}");
                break;
            }
        }
    }
    out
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

enum ProbeResult {
    Refreshed,
    NoResponse,
    RefreshFailed,
}

async fn probe_device(state: Arc<AppState>, dev: crate::devices::DeviceRecord) -> ProbeResult {
    let target = dev.to_target();
    if ping_with_retry(|| state.ctrl.call(&target, "ping", &[]), PROBE_RETRY_DELAY)
        .await
        .is_err()
    {
        return ProbeResult::NoResponse;
    }

    match state.db.touch_with_source(dev.id, now_ts(), "probe") {
        Ok(()) => ProbeResult::Refreshed,
        Err(_) => ProbeResult::RefreshFailed,
    }
}

/// 探活一轮：并发 ping 全部设备，成功则 touch lastSeen。
/// 返回 (成功刷新数, 未刷新数)。
pub async fn probe_round(state: Arc<AppState>) -> (usize, usize) {
    let mut devices = all_devices(&state).into_iter();
    let mut tasks = JoinSet::new();
    for dev in devices.by_ref().take(PROBE_CONCURRENCY) {
        tasks.spawn(probe_device(state.clone(), dev));
    }

    let (mut ok, mut no_response, mut refresh_fail, mut task_fail) = (0, 0, 0, 0);
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(ProbeResult::Refreshed) => ok += 1,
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
    (ok, no_response + refresh_fail + task_fail)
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
    Json(json!({
        "ok": true,
        "saved_interval_seconds": saved,
        "configured_interval_seconds": configured,
        "effective_interval_seconds": effective_interval(saved, configured, window),
        "override_applied": saved.is_some_and(|n| valid_override(n, window)),
        "minimum_interval_seconds": MIN_INTERVAL_SECS,
        "offline_window_seconds": window,
        "device_count": devices,
        "max_parallel": PROBE_CONCURRENCY
    }))
}

fn device_count(state: &AppState) -> ApiResult<i64> {
    state
        .db
        .0
        .lock()
        .map_err(|_| ApiError::internal("读取设备数量失败"))?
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
            let (ok, fail) = probe_round(state.clone()).await;
            last = Some((started, Instant::now()));
            if fail > 0 {
                println!("探活完成: 已刷新 {ok}，未刷新 {fail}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
