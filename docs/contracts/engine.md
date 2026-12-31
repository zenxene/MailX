# mailx-engine 契约（外部 Agent 本地引擎宿主）

状态：**已实现（Unix 域套接字）**。入口为 `mailx-engine` 二进制（`engine/` crate），独占自己的 MailX 数据目录，复用 `mailx-core` 与 `mailx-host-rpc` 共享领域命令，向本机客户端推送新邮件事件。

## 启动

```
mailx-engine [--data-dir <目录>] [--socket <路径>]
```

- `--data-dir` 默认取 `$MAILX_ENGINE_DATA_DIR`，否则 macOS `~/Library/Application Support/MailXEngine`、Linux `~/.local/share/mailx-engine`。
- `--socket` 默认 `<data_dir>/engine.sock`（`0600`）。
- 数据目录由本进程独占：`MailxCore` 打开 `<data_dir>/mailx.lock` 遇到占用以小退出码 `3` 和 `data directory is already in use by another MailX process: <dir>` 结束；已有引擎在同一 socket 上监听时以退出码 `3` 和 `another mailx-engine is already listening on <socket>` 结束。
- 退出码：`0` 正常退出、`2` 参数错误、`3` 数据目录被占用或已有引擎在监听、`1` 其他错误。
- 凭证保存在 `<data_dir>/secrets.key`（`0600`，随机 256 位密钥）与 `<data_dir>/secrets.enc`（XChaCha20Poly1305 加密，`0600`），不经 RPC 暴露。

## 发现文件

`<data_dir>/engine-discovery.json`，经临时文件 + 重命名原子写入，权限 `0600`：

```json
{"version":1,"endpoint":"/abs/path/engine.sock","token":"<64 位 hex>","pid":1234,"instanceId":"<uuid>"}
```

token 每次启动随机生成；退出时只删除 `instanceId` 相同的发现文件并移除 socket。

## 协议（换行分隔 JSON）

1. 客户端首行必须发 `{"type":"auth","token":"<discovery token>"}`；成功回 `{"type":"auth_ok","protocol":1}`，失败回 `{"type":"auth_error","message":"..."}` 并断开。token 使用常量时间比较。
2. 认证后发送请求：`{"id": 1, "command": "accounts_list", "params": {}}`。
   - 共享领域命令即 `mailx-host-rpc` 的命令名与参数形状（如 `accounts_list`、`emails_list`、`drafts_create_from`、`outbox_queue_send`、`outbox_get`）；以 `RpcScope::Main` 分发。
   - 引擎附加命令：`engine_ping`（返回引擎名与版本）、`engine_status`（返回 `engine`、`version`、`pid` 与当前已认证连接数 `subscribers`）、`engine_shutdown`（返回 `{"stopping":true}` 后优雅退出并清理 socket 与发现文件）。
   - 响应：成功 `{"id":..,"ok":true,"result":...}`；失败 `{"id":..,"ok":false,"error":{"code":"...","message":"...","field":null}}`（`code` 为 `ErrorCode` 的 camelCase 序列化）。
3. 认证后的连接会收到核心推送事件（可与其他响应在任意时刻交错）：
   - `{"event":"mailx://new-mail","data":{...}}`：`CoreEvent::NewMail`（经通知过滤）的载荷。
   - `{"event":"mailx://inbox-arrivals","data":{...}}`：`EventSink::on_inbox_arrivals` 的 `NewMail` 载荷（未读收件箱新邮件，不经通知静音过滤）。

## 限制

- 仅支持 Unix 域套接字宿主；Windows 命名管道尚未实现。
- 不提供内置助手（`HostRpcContext::assistant` 返回 `unsupported`）。
