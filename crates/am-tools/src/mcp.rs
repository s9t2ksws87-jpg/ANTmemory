//! MCP（JSON-RPC 2.0、1行1メッセージ）。接続ごとに1つの `Conn` を持つ。

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::ctx::{PreverifiedQuote, Session, Workspace};
use crate::tools;

pub const SUPPORTED: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Conn {
    pub ws: Arc<Mutex<Workspace>>,
    pub session: Session,
}


fn reply(id: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn error(id: &Value, code: i64, msg: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }).to_string()
}

impl Conn {
    /// 入室時の案内：使い方と、その時点の仕事部屋の今。
    /// Codexは接続案内を各toolの説明に付けるため、板はshow_boardから取得する。
    /// 描けないとき（DBの異常など）は使い方だけを返す（接続を止めない）。
    fn entry_instructions(&mut self) -> String {
        if self.session.client == "codex" || std::env::var("ANT_MEMORY_ENTRY_BOARD").as_deref() == Ok("off") {
            return tools::instructions().to_string();
        }
        let ws = self.ws.lock().unwrap_or_else(|p| p.into_inner());
        match crate::board::render(&ws, None, crate::board::ENTRY_CHARS) {
            Ok(board) => {
                if crate::board::KEEPS_INSTRUCTIONS.contains(&self.session.client.as_str()) {
                    self.session.entry_board = Some(board.clone());
                }
                format!("{}

{board}", tools::instructions())
            }
            Err(_) => tools::instructions().to_string(),
        }
    }

    /// 札の引用を、workspaceのlockを持たずに会話ログと照合しておく。
    /// 照合は会話ログを最大で数十ファイル読むので、lockの中で行うと同じworkspaceの他の接続を待たせる。
    /// 結果は `Session::preverified` に置き、同じ引用の照合（tools::verify_quote）で使う。
    fn preverify(&mut self, name: &str, args: &Value) {
        self.session.preverified = None;
        // post_goal に id があるのは札の編集で、引用を照合しない。
        if !matches!(name, "post_goal" | "close_goal") || (name == "post_goal" && args.get("id").and_then(|id| id.as_str()).is_some()) {
            return;
        }
        let Some(quote) = args.get("quote").and_then(|q| q.as_str()).filter(|q| !q.trim().is_empty()) else {
            return;
        };
        let (root, closing) = {
            let ws = match self.ws.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            // 引用を使うのは、全体目標を下ろすときだけ（作業目標の close_goal は引用を照合しない）。
            let closing = if name == "close_goal" {
                let id = args.get("id").and_then(|i| i.as_str()).unwrap_or("");
                match tools::closing_check(&ws, id) {
                    Ok(check) => check,
                    Err(_) => return,
                }
            } else {
                None
            };
            (ws.root_path().map(std::path::Path::to_path_buf), closing)
        };
        let outcome = if name == "close_goal" && closing.is_none() {
            // 札がまだ無い場合もsnapshotとして持つ。待っている間に全体目標が作られたらlock外で照合し直す。
            crate::utter::Outcome::NotFound { searched: vec![], why: pick!("この札には全体目標の発言照合が不要", "this card needs no overall-goal quote check").into() }
        } else {
            crate::utter::verify_matching(&tools::quote_target(&self.session, root.as_deref()), quote, |u| {
                closing.as_ref().map_or(Ok(()), |check| check.check(u))
            })
        };
        self.session.preverified = Some(PreverifiedQuote { quote: quote.to_string(), workspace_root: root, closing, outcome });
    }

    fn preverification_current(&self, ws: &Workspace, name: &str, args: &Value) -> bool {
        let Some(verified) = &self.session.preverified else { return true };
        if verified.workspace_root.as_deref() != ws.root_path() {
            return false;
        }
        if name == "close_goal" {
            let id = args.get("id").and_then(|i| i.as_str()).unwrap_or("");
            tools::closing_check(ws, id).is_ok_and(|current| current == verified.closing)
        } else {
            verified.closing.is_none()
        }
    }

    /// 照合中に名前だけのworkspaceへrootが結び付いても、旧rootで見つけた発言を採用しない。
    /// 条件が変わった場合はlockを放して自動で再照合する。変わり続ける場合も無限には待たない。
    fn call_preverified(&mut self, name: &str, args: &Value) -> tools::ToolResult {
        for _ in 0..3 {
            let mut ws = match self.ws.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if !self.preverification_current(&ws, name, args) {
                drop(ws);
                self.preverify(name, args);
                continue;
            }
            // Store::apply 1回の中のpanicは戻るが、toolが複数回applyした場合は前の書込が確定している。
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tools::call(&mut ws, &mut self.session, name, args)))
                .unwrap_or_else(|p| {
                    let what = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
                    tools::ToolResult {
                        text: tr!(
                            "エラー: {name} の処理中に内部の異常（{}）。書込は途中まで反映している可能性がある。read_context / show_goals / get_state で再観測してから続ける", "Error: internal failure while handling {name} ({}). A write may be partly applied; re-check with read_context / show_goals / get_state before going on",
                            what.unwrap_or_default()
                        ),
                        is_error: true,
                    }
                });
            self.session.preverified = None;
            return result;
        }
        self.session.preverified = None;
        tools::ToolResult { text: pick!("エラー: 照合中に作業先か札の根拠が繰り返し変わったため、この呼出しは実行していない", "Error: the work target or card basis kept changing during the check, so this call was not run").into(), is_error: true }
    }

    /// 1行を処理し、返す行があれば返す（通知には返さない）。
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return Some(error(&Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Value::Array(batch) = &msg {
            let out: Vec<Value> = batch
                .iter()
                .filter_map(|m| self.handle(m))
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect();
            return (!out.is_empty()).then(|| Value::Array(out).to_string());
        }
        self.handle(&msg)
    }

    fn handle(&mut self, msg: &Value) -> Option<String> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            // 通知（initialized、cancelled など）には応答しない。
            return None;
        };
        if method.is_empty() {
            // 応答（server→clientの要求は出さないので、来ても無視する）。
            return None;
        }
        Some(match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
                let version = if SUPPORTED.contains(&asked) { asked } else { SUPPORTED[0] };
                reply(
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "ant-memory", "version": SERVER_VERSION },
                        "instructions": self.entry_instructions(),
                    }),
                )
            }
            "ping" => reply(&id, json!({})),
            "tools/list" => reply(&id, tools::list()),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let mut args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let binding = {
                    let mut ws = self.ws.lock().unwrap_or_else(|p| p.into_inner());
                    crate::hooks::bind_context(&mut ws, &mut self.session, name, &mut args)
                };
                if let Err(reason) = binding {
                    return Some(reply(&id, json!({"content":[{"type":"text","text":reason}],"isError":true})));
                }
                self.preverify(name, &args);
                let r = self.call_preverified(name, &args);
                reply(&id, json!({ "content": [{ "type": "text", "text": r.text }], "isError": r.is_error }))
            }
            "resources/list" => reply(&id, json!({ "resources": [] })),
            "prompts/list" => reply(&id, json!({ "prompts": [] })),
            other => error(&id, -32601, &format!("method not found: {other}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RestoreHome(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl Drop for RestoreHome {
        fn drop(&mut self) {
            for (key, value) in &self.0 {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    #[test]
    fn root_change_rechecks_preverified_quote_before_posting() {
        const CHILD_FLAG: &str = "ANT_MEMORY_TEST_ROOT_RECHECK_CHILD";
        if std::env::var_os(CHILD_FLAG).is_none() {
            // HOME/USERPROFILEは他のworkspace試験も読む。専用の子harnessだけで差し替える。
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "mcp::tests::root_change_rechecks_preverified_quote_before_posting", "--test-threads=1"])
                .env(CHILD_FLAG, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "isolated root recheck test failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        let old_root = d.path().join("old-project");
        let new_root = d.path().join("new-project");
        let logs = home.join(".claude/projects").join(crate::utter::claude_project_dir(&old_root.display().to_string()));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&new_root).unwrap();
        let quote = "この作業空間のゲーム制作を全体目標にしたい";
        let line = json!({"type":"user","sessionId":"root-race","cwd":old_root,"message":{"role":"user","content":quote}});
        std::fs::write(logs.join("root-race.jsonl"), line.to_string()).unwrap();
        let _restore = RestoreHome(["USERPROFILE", "HOME"].into_iter().map(|k| (k, std::env::var_os(k))).collect());
        std::env::set_var("USERPROFILE", &home);
        std::env::set_var("HOME", &home);
        let store = am_store::Store::create_with_model(&d.path().join("v4.db"), "test", Some("m")).unwrap();
        let ws = Workspace::new("named", None, store, None, Some("test".into()), "test").unwrap();
        let mut session = Session::new("c1", "claude-code", "test");
        session.cwd = Some(old_root.display().to_string());
        session.conversation = Some(("claude-code".into(), "root-race".into()));
        let mut conn = Conn { ws: Arc::new(Mutex::new(ws)), session };
        let args = json!({"kind":"overall","title":"ゲーム制作","quote":quote});
        conn.preverify("post_goal", &args);
        assert!(matches!(conn.session.preverified.as_ref().map(|v| &v.outcome), Some(crate::utter::Outcome::Found(_))));
        // daemonが名前だけの接続へ実フォルダを結び付ける、照合と実行の間の境界を再現する。
        conn.ws.lock().unwrap().root = Some(new_root);
        let result = conn.call_preverified("post_goal", &args);
        assert!(!result.is_error && result.text.contains("作業の札として掲げた"), "{}", result.text);
        assert!(conn.session.preverified.is_none());
        let ws = conn.ws.lock().unwrap();
        assert_eq!(ws.conn().query_row("SELECT count(*) FROM goals WHERE kind='overall'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(ws.conn().query_row("SELECT count(*) FROM utterances", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
}
