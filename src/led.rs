//! 设备手册《askledoff》《setledoff》。只操作单台设备，写入前后均读取设备状态。
use crate::{
    ctrl::{CtrlClient, DeviceTarget},
    db::device_write_lock,
    device_routes::ClientIp,
    devices::ctrl_error_to_api,
    error::{ApiError, ApiResult},
    platform::record_audit,
    AppState,
};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

fn hhmm(text: &str) -> bool {
    text.len() == 4
        && text.bytes().all(|b| b.is_ascii_digit())
        && &text[..2] < "24"
        && &text[2..] < "60"
}

struct Change {
    instance_id: String,
    previous: String,
    wanted: String,
}

fn time_range(input: &Value) -> ApiResult<String> {
    let parse = |key: &str| -> ApiResult<String> {
        if let Some(t) = input[key]
            .as_str()
            .filter(|s| s.len() == 5 && s.as_bytes()[2] == b':')
        {
            let v = t.replace(':', "");
            if hhmm(&v) {
                return Ok(v);
            }
        }
        Err(ApiError::bad_request(
            "起止时间必须使用 00:00 至 23:59 的 HH:MM 格式",
        ))
    };
    Ok(format!("{}-{}", parse("start")?, parse("end")?))
}

fn requested(body: &Bytes) -> ApiResult<Change> {
    let input: Value =
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request("请求体须为 JSON"))?;
    if input["confirm"] != true {
        return Err(ApiError::bad_request("请确认修改 LED 熄灯时段"));
    }
    let previous = &input["expected"];
    let instance_id = previous["instance_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("缺少设备实例信息，请重新读取"))?;
    Ok(Change {
        instance_id: instance_id.into(),
        previous: time_range(previous)?,
        wanted: time_range(&input)?,
    })
}

fn unconfirmed() -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "未能确认 LED 熄灯时段，请重新读取并核对固件支持情况",
    )
}

async fn command(
    client: &CtrlClient,
    target: &DeviceTarget,
    device_id: &str,
    desired: Option<&str>,
) -> ApiResult<String> {
    let (cmd, sub_type, args) = match desired {
        Some(time) => ("setledoff", 69, vec![&time[..4], &time[5..]]),
        None => ("askledoff", 70, vec![]),
    };
    let reply = client
        .call(target, cmd, &args)
        .await
        .map_err(ctrl_error_to_api)?;
    if reply.device_type != Some(402) || reply.sub_type != Some(sub_type) || reply.code != 0 {
        return Err(unconfirmed());
    }
    if reply.raw["devId"].as_str() != Some(device_id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备标识未确认，请核对设备后重试",
        ));
    }
    let v = reply.value.as_str().ok_or_else(unconfirmed)?;
    let (start, end) = v.split_once('-').ok_or_else(unconfirmed)?;
    if !hhmm(start) || !hhmm(end) {
        return Err(unconfirmed());
    }
    Ok(v.into())
}

async fn synchronize(
    client: &CtrlClient,
    target: &DeviceTarget,
    device_id: &str,
    instance_id: &str,
    change: Option<&Change>,
) -> ApiResult<Json<Value>> {
    if let Some(edit) = change {
        if edit.instance_id != instance_id {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "设备实例已变更，请重新打开详情",
            ));
        }
    }
    let current = command(client, target, device_id, None).await?;
    if let Some(edit) = change {
        if current != edit.previous {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "熄灯时段已被其他操作修改，本次未写入",
            ));
        }
        let wanted = edit.wanted.as_str();
        if current != wanted {
            let echoed = command(client, target, device_id, Some(wanted)).await?;
            let actual = command(client, target, device_id, None)
                .await
                .map_err(|_| unconfirmed())?;
            if echoed != wanted || actual != wanted {
                return Err(unconfirmed());
            }
        }
    }
    let value = change.map(|c| &c.wanted).unwrap_or(&current);
    Ok(Json(
        json!({"ok":true, "instance_id":instance_id, "start":format!("{}:{}",&value[..2],&value[2..4]), "end":format!("{}:{}",&value[5..7],&value[7..])}),
    ))
}

async fn execute(state: &AppState, id: i64, change: Option<&Change>) -> ApiResult<Json<Value>> {
    let lock = device_write_lock(id);
    let _guard = lock
        .try_lock()
        .map_err(|_| ApiError::new(StatusCode::CONFLICT, "该设备正在操作中，请稍后再试"))?;
    let dev = state
        .db
        .get_device(id)
        .map_err(|_| ApiError::internal("查询设备失败"))?
        .ok_or_else(|| ApiError::not_found("设备不存在"))?;
    if dev.identity_unconfirmed
        || dev.instance_id.is_empty()
        || dev.dev_id.trim().is_empty()
        || dev.dev_id == dev.ip
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备身份未确认，不能操作 LED",
        ));
    }
    synchronize(
        &state.ctrl,
        &dev.to_target(),
        &dev.dev_id,
        &dev.instance_id,
        change,
    )
    .await
}

pub async fn read(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    ClientIp(ip): ClientIp,
) -> ApiResult<Json<Value>> {
    let result = execute(&state, id, None).await;
    record_audit(
        &state,
        "led_read",
        Some(id),
        &ip,
        if result.is_ok() { "ok" } else { "failed" },
    );
    result
}

pub async fn write(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    ClientIp(ip): ClientIp,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let result = match requested(&body) {
        Ok(wanted) => execute(&state, id, Some(&wanted)).await,
        Err(e) => Err(e),
    };
    record_audit(
        &state,
        "led_write",
        Some(id),
        &ip,
        if result.is_ok() {
            "verified"
        } else {
            "not verified"
        },
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, routing::get, Router};
    use std::{collections::HashMap, time::Duration};

    #[test]
    fn valid_times_and_confirmation() {
        let parse = |start: &str, confirm: bool| {
            requested(&Bytes::from(
                json!({"start":start,"end":"07:00","confirm":confirm,"expected":{"instance_id":"unit","start":"00:00","end":"00:00"}}).to_string(),
            ))
        };
        assert_eq!(parse("22:30", true).unwrap().wanted, "2230-0700");
        assert!(parse("22:30", false).is_err());
        assert!(requested(&Bytes::from_static(
            br#"{"start":"08:00","end":"10:00","confirm":true}"#
        ))
        .is_err());
        for value in ["24:00", "00:60", "0:00", "abcd", "１:2", "01::2"] {
            assert!(parse(value, true).is_err())
        }
    }

    #[tokio::test]
    async fn mock_requires_identity_completion_and_matching_readback() {
        let current = Arc::new(std::sync::Mutex::new("2230-0700".to_string()));
        let api = Router::new()
            .route(
                "/ctrl",
                get(
                    |State(current): State<Arc<std::sync::Mutex<String>>>,
                     Query(q): Query<HashMap<String, String>>| async move {
                        let write = q["cmd"] == "setledoff";
                        let val = if write {
                            format!("{}-{}", q["p1"], q["p2"])
                        } else {
                            current.lock().unwrap().clone()
                        };
                        if write && val == "0900-1030" {
                            *current.lock().unwrap() = val.clone();
                        }
                        Json(
                            json!({"devId":"demo","type":if val=="1500-1600"{401}else{402},
                "subType":if write{69}else{70},"code":0,"val":val}),
                        )
                    },
                ),
            )
            .with_state(current);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = DeviceTarget {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            token: Some("local-demo".into()),
            user: String::new(),
            password: String::new(),
        };
        let task = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let c = CtrlClient::new(Duration::from_secs(3), true);
        assert_eq!(
            synchronize(&c, &target, "demo", "unit", None)
                .await
                .unwrap()
                .0,
            json!({"ok":true,"instance_id":"unit","start":"22:30","end":"07:00"})
        );
        assert!(synchronize(&c, &target, "wrong", "unit", None)
            .await
            .is_err());
        assert!(command(&c, &target, "demo", Some("1500-1600"))
            .await
            .is_err());
        let mut edit = Change {
            instance_id: "unit".into(),
            previous: "2230-0700".into(),
            wanted: "0900-1030".into(),
        };
        let changed = synchronize(&c, &target, "demo", "replacement", Some(&edit))
            .await
            .unwrap_err();
        assert_eq!(changed.status, StatusCode::CONFLICT);
        edit.previous = "1100-1330".into();
        let stale = synchronize(&c, &target, "demo", "unit", Some(&edit))
            .await
            .unwrap_err();
        assert_eq!(stale.status, StatusCode::CONFLICT);
        // The fake device accepts 0900-1030. Both conflicting writes must leave it unchanged.
        assert_eq!(
            command(&c, &target, "demo", None).await.unwrap(),
            "2230-0700"
        );
        edit.previous = "2230-0700".into();
        edit.wanted = "0100-0200".into();
        assert!(synchronize(&c, &target, "demo", "unit", Some(&edit))
            .await
            .is_err());
        edit.wanted = "0900-1030".into();
        assert_eq!(
            synchronize(&c, &target, "demo", "unit", Some(&edit))
                .await
                .unwrap()
                .0,
            json!({"ok":true,"instance_id":"unit","start":"09:00","end":"10:30"})
        );
        task.abort();
    }
}
