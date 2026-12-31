//! Newline-delimited JSON protocol for the engine socket.
//!
//! Handshake (first line from the client):
//! `{"type":"auth","token":"<discovery token>"}`
//! → `{"type":"auth_ok","protocol":1}` or `{"type":"auth_error","message":"..."}` (then close).
//!
//! Request: `{"id": 1, "command": "accounts_list", "params": {}}`
//! Response: `{"id":1,"ok":true,"result":...}` or
//! `{"id":1,"ok":false,"error":{"code":"...","message":"...","field":null}}`.
//!
//! Server-pushed events: `{"event":"mailx://new-mail","data":{...}}` and
//! `{"event":"mailx://inbox-arrivals","data":{...}}`.

use serde::Deserialize;
use serde_json::{Value, json};

use mailx_core::{AppError, ErrorCode};

use crate::context::EngineContext;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
pub struct AuthLine {
    #[serde(rename = "type")]
    pub kind: String,
    pub token: String,
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub id: Value,
    pub command: String,
    #[serde(default)]
    pub params: Value,
}

pub fn auth_ok_line() -> String {
    json!({ "type": "auth_ok", "protocol": PROTOCOL_VERSION }).to_string() + "\n"
}

pub fn auth_error_line(message: &str) -> String {
    json!({ "type": "auth_error", "message": message }).to_string() + "\n"
}

pub fn ok_line(id: Value, result: Value) -> String {
    json!({ "id": id, "ok": true, "result": result }).to_string() + "\n"
}

pub fn error_line(id: Value, error: &AppError) -> String {
    json!({ "id": id, "ok": false, "error": error }).to_string() + "\n"
}

/// Parses and runs one request line, returning the response line.
pub async fn process_line(ctx: &EngineContext, line: &str) -> String {
    let request: Request = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(_) => return error_line(Value::Null, &AppError::validation("request")),
    };
    let id = request.id;
    if request.command == "engine_ping" {
        return ok_line(
            id,
            json!({ "engine": "mailx-engine", "version": env!("CARGO_PKG_VERSION") }),
        );
    }
    if !mailx_host_rpc::is_shared_command(&request.command) {
        return error_line(id, &AppError::new(ErrorCode::Unsupported));
    }
    let params = if request.params.is_null() {
        json!({})
    } else {
        request.params
    };
    match mailx_host_rpc::dispatch(
        ctx,
        mailx_host_rpc::RpcScope::Main,
        &request.command,
        params,
    )
    .await
    {
        Ok(result) => ok_line(id, result),
        Err(error) => error_line(id, &error),
    }
}
