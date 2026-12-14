//! 后台定时探活（v5.4.1）。
//!
//! 背景：Rust 版在线状态由 `lastSeen` 派生（`devices::derived_status_with_window`，
//! 窗口 = `BMHEARTBEATWINDOWSECS`，默认 300 秒），而 `lastSeen` 只在用户主动
//! 操作（ping/stat/readcard/扫描）成功时更新。设备是被动 HTTP 服务，不会自己
//! 上报；未启用推送接收（`BMPUSHSECRET`）时，超过窗口后所有设备都会显示离线。
//!
//! 原 Python 版没有离线判定（`status` 只在扫描成功时写 "online"，永不复位），
//! 所以从不出现误判，但也无法反映真实离线。
//!
//! 本模块补上后台探活：每 `BMPROBEINTERVALSECS`（默认 120，0=关闭）轮询一遍
//! 全部设备，对每台调 `ping`，成功即 `touch_with_source(.., "probe")`。
//! 失败不写库（保持原 `lastSeen` 不动），让派生判定自然过渡到 offline。
//!
//! 设计约束：
//! - 只读设备列表，不修改设备行除 `lastSeen` 外的任何字段；
//! - 单轮内设备并发探测（上限 16），避免设备多时串行拖长间隔；
//! - 探活失败不产生审计日志（与用户主动操作区分，避免刷屏）；
//! - 关闭时（interval=0）直接返回，不注册任务。

use crate::{db::now_ts, AppState};
use std::sync::Arc;

/// 单轮最多并发探测的设备数。
const PROBE_CONCURRENCY: usize = 16;

/// 取全部设备（分页拉完，避免单页上限截断）。
fn all_devices(state: &AppState) -> Vec<crate::devices::DeviceRecord> {
    let mut out = Vec::new();
    let page_size = 200;
    let mut page = 1;
    loop {
        match state
            .db
            .list_devices(page, page_size, "", "", now_ts())
        {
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

/// 探活一轮：并发 ping 全部设备，成功则 touch lastSeen。
/// 返回 (成功数, 失败数)。
pub async fn probe_round(state: Arc<AppState>) -> (usize, usize) {
    let devices = all_devices(&state);
    if devices.is_empty() {
        return (0, 0);
    }

    let mut ok = 0usize;
    let mut fail = 0usize;
    for chunk in devices.chunks(PROBE_CONCURRENCY) {
        let mut handles = Vec::with_capacity(chunk.len());
        for dev in chunk {
            let st = state.clone();
            let target = dev.to_target();
            let id = dev.id;
            handles.push(tokio::spawn(async move {
                let r = st.ctrl.call(&target, "ping", &[]).await;
                if r.is_ok() {
                    let _ = st.db.touch_with_source(id, now_ts(), "probe");
                    true
                } else {
                    false
                }
            }));
        }
        for h in handles {
            match h.await {
                Ok(true) => ok += 1,
                Ok(false) => fail += 1,
                Err(_) => fail += 1,
            }
        }
    }
    (ok, fail)
}

/// 启动后台探活循环。`interval_secs <= 0` 时不启动。
pub fn start(state: Arc<AppState>, interval_secs: i64) {
    if interval_secs <= 0 {
        println!("后台探活已关闭（BMPROBEINTERVALSECS=0）");
        return;
    }
    let secs = interval_secs as u64;
    println!("后台探活已启动，间隔 {secs}s，在线窗口 {}s", state.config.heartbeat_window_secs);
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(secs));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // 首次立即执行，不必等一个周期。
        loop {
            timer.tick().await;
            let (ok, fail) = probe_round(state.clone()).await;
            if fail > 0 {
                println!("探活完成: 在线 {ok}，无响应 {fail}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_concurrency_is_sane() {
        assert!(PROBE_CONCURRENCY > 0 && PROBE_CONCURRENCY <= 64);
    }
}
