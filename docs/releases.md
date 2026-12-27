# 5.9.2 至 5.9.6 发布记录

## 升级到 5.9.6

1. 记录当前镜像版本和配置，暂停写入并停服，备份完整数据目录。保留原有挂载、数据库路径 `BMDB`、端口和登录配置，确保同一数据库只由一个实例使用。
2. 将镜像改为 `lovexme/lvyou-smsweb:5.9.6` 或 `ghcr.io/lovexme/lvyou_smsweb:5.9.6`，拉取后重建容器。使用 `LVYOU_IMAGE` 时更新该变量。跨版本升级请同时核对下方各版注意事项。
3. 检查 `/api/health` 返回的版本和数据库状态，用原账号登录并核对设备及短信记录。如果意外出现首次设置向导，先停服检查挂载和数据库路径，避免初始化空库。

如需回退，停服后先保存升级后的数据，再用旧镜像和升级前备份的独立副本恢复。备份之后新增的记录不会自动合并。另见[升级指南](upgrade-5.5.md)和[部署说明](../deploy/README.md)。

## 各版变更

### 5.9.6

- 改密收到 401 时复核会话。当前密码错误可重试，会话过期则返回登录页。
- 事件和通话查询覆盖所选结束分钟的最后一秒。收件箱、发送记录、审计和备份列表拒绝异常分页响应，避免显示错页或重复备份版本。
- **升级注意** 自建客户端请检查分页参数。非法页码不再回退到首页，传入的 `page`、`page_size` 和设备筛选值 `device_id` 应为正整数，页大小遵守各接口上限。备份游标 `before` 应为正数并逐页递减。收件箱、发送记录、事件和通话的 `q` 最多 500 个字符，审计的 `action` 最多 64 个字符。时间接口仍使用 Unix 秒。

### 5.9.5

- 改善深浅主题对比度、窄屏换行和长文本溢出，统一密码校验与接口错误提示，修复表情符号导致的长度误判。
- **升级注意** 新设密码不能使用示例模板密码，升级不会重置原密码。设备别名和分组分别按 24 和 64 个 Unicode 码点校验。

### 5.9.4

- 修复收件箱翻页失败后重试目标错误、回车重复查询和弹窗焦点丢失。改善登录失败、密码校验、任务刷新和清理反馈。
- **升级注意** 批量已读按实际成功数反馈。标记失败后的“刷新列表”只重新读取状态，如仍需标记，请核对未读记录后重新操作。

### 5.9.3

- 统一刷新、重试与分页按钮的加载反馈，防止加载中重复翻页。区分空列表和请求失败，审计查询失败时保留上次结果，补齐首次设置失败时的重试按钮样式。
- **升级注意** 若配置了 `BMSTATIC`，请同步替换为目标版本的前端资源并刷新浏览器缓存。审计页出现错误时，保留的记录来自上次成功查询。

### 5.9.2

- 修复 NAS 面板推送和监控变量未传入容器的问题，推送接入页可识别粘贴地址中的端口。设备、号码和事件翻页失败时保留原页。
- 搜索后标记全部已读只作用于匹配范围。重发被拒时保留原请求号，批量操作缺少回执时不再计为成功。
- **升级注意** 使用 NAS 面板或自维护 Compose 文件时，按需核对 `BMPUSHSECRET`、`BMPUSHRETENTIONDAYS` 和 `BMMETRICS_TOKEN` 是否传入容器，再重建并验证推送和监控。

## 测试与构建结果

测试数取自各版本 Docker Hub 工作流的测试日志，同一套测试只统计一次。两个镜像仓库均完成构建、推送和发布后清单校验，每版均包含 `linux/amd64` 和 `linux/arm64`。点击版本查看源码，点击“通过”查看对应工作流。

| 版本 | 提交 | Rust 通过 | 前端通过 | 合计 | Docker Hub | GHCR |
| --- | --- | ---: | ---: | ---: | --- | --- |
| [5.9.6](https://github.com/lovexme/lvyou_smsweb/tree/v5.9.6) | `342f629` | 396 | 167 | 563 | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52029409745) | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52029409857) |
| [5.9.5](https://github.com/lovexme/lvyou_smsweb/tree/v5.9.5) | `d6a4307` | 394 | 164 | 558 | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52017695755) | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52017695770) |
| [5.9.4](https://github.com/lovexme/lvyou_smsweb/tree/v5.9.4) | `e2c8e73` | 394 | 160 | 554 | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52002770374) | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/52002770389) |
| [5.9.3](https://github.com/lovexme/lvyou_smsweb/tree/v5.9.3) | `438ca8e` | 394 | 157 | 551 | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/51959623818) | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/51959623864) |
| [5.9.2](https://github.com/lovexme/lvyou_smsweb/tree/v5.9.2) | `52623a4` | 394 | 153 | 547 | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/51951123880) | [通过](https://github.com/lovexme/lvyou_smsweb/actions/runs/51951123792) |

5.9.5 另做了 14 个页面及子页面、24 个宽度（320–1920 px）、两种主题的 672 组布局检查。5.9.6 另通过前端生产构建和原生安装冒烟测试，并使用本地 Rust 服务、SQLite 和模拟设备回归登录、改密、设备与号码、短信已读、事件查询及审计等流程。短信发送和备份恢复失败回滚由自动化测试覆盖，未在实体设备上验证短信收发。
