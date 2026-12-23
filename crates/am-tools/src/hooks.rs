//! clientのhook（Claude Code）から届く観測。会話の識別子・圧縮/clear・開いた/編集したファイル。
//!
//! hookが届いた会話はC2になる（§5.2）。hookはDBへ直接書かず、`apply` を通す。

use am_domain::Command;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ctx::Workspace;
use crate::useful;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEvent {
    pub client: String,
    /// SessionStart / UserPromptSubmit / PostToolUse
    pub event: String,
    pub session_id: String,
    pub cwd: Option<String>,
    /// SessionStart の startup / resume / clear / compact
    pub source: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input: Value,
    #[serde(default)]
    pub tool_response: Value,
    #[serde(default)]
    pub error: Option<String>,
}

pub const CONTEXT_KEY: &str = "_ant_context";

pub(crate) struct Ticket {
    at: std::time::Instant,
    client: String,
    session: String,
    tool: String,
    args: Value,
    gen: Option<i64>,
    cwd: Option<String>,
}

/// 同じプロセス・workspaceの別会話を推測で結ばず、1回の呼出しにだけ識別を運ぶ。
pub fn prepare_context(ws: &mut Workspace, ev: &HookEvent) -> Result<Option<String>, String> {
    if ev.event != "PreToolUse" {
        return Ok(None);
    }
    let Some(tool) = memory_tool(ev.tool_name.as_deref().unwrap_or("")) else {
        return Ok(None);
    };
    ws.hook_tickets.retain(|_, t| t.at.elapsed().as_secs() < 120);
    if ws.hook_tickets.len() >= 1024 {
        return Err(pick!("未完了のhook呼出しが多すぎる", "too many unfinished hook calls").into());
    }
    let mut args = ev.tool_input.clone();
    let obj = args.as_object_mut().ok_or(pick!("MCP hookの引数はobjectが必要", "MCP hook arguments must be an object"))?;
    obj.remove(CONTEXT_KEY);
    let token = format!("{}{}", crate::ctx::new_id("hook"), crate::ctx::new_id("call"));
    let gen = am_store::query::conversation_gen(ws.conn(), &format!("{}:{}", ev.client, ev.session_id)).map_err(|e| e.to_string())?;
    ws.hook_tickets.insert(
        token.clone(),
        Ticket {
            at: std::time::Instant::now(),
            client: ev.client.clone(),
            session: ev.session_id.clone(),
            tool,
            args,
            gen,
            cwd: ev.cwd.clone(),
        },
    );
    Ok(Some(token))
}

/// 圧縮の直後に会話へ足す文。圧縮1回につき1度だけ返す。
///
/// - claude-code：圧縮の直後に届く `SessionStart`（compact）の返事に付ける。
/// - codex：`PostCompact` の返事は会話に入らないので、その後に最初に届くhook（道具の前後・次の発言）の返事に付ける。
///   設定も信頼済みのhookも変えない。
pub fn resume_text(ws: &mut Workspace, ev: &HookEvent) -> Option<String> {
    let conv = format!("{}:{}", ev.client, ev.session_id);
    match (ev.client.as_str(), ev.event.as_str()) {
        ("claude-code", "SessionStart") if ev.source.as_deref() == Some("compact") => {}
        ("codex", "PostCompact") => {
            ws.resume_due.insert(conv);
            return None;
        }
        ("codex", _) if ws.resume_due.remove(&conv) => {}
        _ => return None,
    }
    crate::board::resume(ws, &conv).ok()
}

pub fn memory_tool(name: &str) -> Option<String> {
    let name = ["mcp__ant-memory__", "mcp__ant_memory__", "mcp_ant_memory_", "mcp_ant-memory_"]
        .iter()
        .find_map(|p| name.strip_prefix(p))?;
    // 一覧のtoolと、v4までの名前（同じ処理へ行く）。
    let known = crate::tools::list()["tools"].as_array()?.iter().any(|t| t["name"] == name) || crate::tools::FOLDED.iter().any(|(old, _)| *old == name);
    known.then(|| name.into())
}

/// daemon routing uses only an opaque ticket actually issued in this workspace.
pub fn has_context(ws: &Workspace, token: &str) -> bool {
    ws.hook_tickets.contains_key(token)
}

pub fn bind_context(ws: &mut Workspace, s: &mut crate::ctx::Session, tool: &str, args: &mut Value) -> Result<(), String> {
    let token = args.as_object_mut().and_then(|o| o.remove(CONTEXT_KEY));
    let conversation = if let Some(token) = token {
        let ticket = ws
            .hook_tickets
            .remove(token.as_str().ok_or(pick!("hook contextは文字列が必要", "hook context must be a string"))?)
            .ok_or(pick!("hook contextが失効・使用済み。呼出しを再実行してください", "hook context expired or already used; run the call again"))?;
        let gen = am_store::query::conversation_gen(ws.conn(), &format!("{}:{}", ticket.client, ticket.session)).map_err(|e| e.to_string())?;
        if ticket.at.elapsed().as_secs() >= 120 || ticket.client != s.client || ticket.tool != tool || ticket.args != *args || ticket.gen != gen {
            return Err(pick!("hook contextがこのclient・tool・引数と一致しない。呼出しは実行していない", "hook context does not match this client, tool and arguments; the call was not run").into());
        }
        if s.hook_transport.is_none() {
            s.hook_transport = Some(s.conversation.clone());
        }
        if s.hook_cwd.is_none() {
            s.hook_cwd = Some(s.cwd.clone());
        }
        s.cwd = ticket.cwd;
        Some((ticket.client, ticket.session))
    } else if let Some(original) = s.hook_transport.take() {
        if let Some(cwd) = s.hook_cwd.take() {
            s.cwd = cwd;
        }
        original
    } else {
        return Ok(());
    };
    if s.conversation != conversation {
        s.conversation = conversation;
        s.gen_seen = None;
        s.focus = None;
        s.focus_checked = false;
        s.held = None;
        s.memory_held.clear();
        s.footer_shown = None;
        s.preverified = None;
    }
    Ok(())
}

/// workspace rootからの相対パス（'/' 区切り）。rootの外なら None。
pub fn relative(root: &std::path::Path, path: &str) -> Option<String> {
    let r = root.display().to_string().replace('\\', "/").trim_end_matches('/').to_lowercase();
    let p = path.replace('\\', "/");
    if p.split('/').any(|part| part == "..") {
        return None;
    }
    let lp = p.to_lowercase();
    if lp.starts_with(&format!("{r}/")) {
        Some(p[r.len() + 1..].to_string())
    } else if !std::path::Path::new(path).is_absolute() && !p.starts_with('/') && !(p.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && p.as_bytes().get(1) == Some(&b':'))
    {
        Some(p.trim_start_matches("./").to_string())
    } else {
        None
    }
}

pub fn apply(ws: &mut Workspace, ev: &HookEvent, build: &str) -> Result<String, String> {
    if ev.session_id.trim().is_empty() {
        return Err(pick!("hookに会話IDが無い", "the hook has no conversation id").into());
    }
    let conv = format!("{}:{}", ev.client, ev.session_id);
    let cx = am_domain::ApplyCtx {
        actor: ev.client.clone(),
        build: build.into(),
        conn_id: None,
        conversation_id: Some(conv.clone()),
        model: None,
        provider: None,
    };
    let bump =
        (ev.event == "SessionStart" && (ev.source.as_deref() == Some("clear") || (ev.client != "codex" && ev.source.as_deref() == Some("compact")))) || ev.event == "PostCompact";
    let r = ws
        .apply(
            &cx,
            Command::BumpConversation {
                conversation_id: conv.clone(),
                client: ev.client.clone(),
                session: ev.session_id.clone(),
                // Antigravityのtool hookには圧縮/clear通知が無い。操作観測があってもC2にしない。
                source: if ev.client == "antigravity" { "hook:tools" } else { "hook" }.into(),
                bump,
            },
        )
        .map_err(|e| e.to_string())?;
    let mut note = format!("{} gen={}", ev.event, r.detail["gen"]);
    if bump {
        ws.touched.remove(&conv);
        if ev.source.as_deref() == Some("clear") {
            if let Some(gen) = r.detail["gen"].as_i64() {
                ws.cleared.insert(conv.clone(), gen);
            }
        }
    }
    if ev.event != "PostToolUse" {
        return Ok(note);
    }
    let Some(root) = ws.root.clone() else { return Ok(note) };
    for (edited, path) in crate::hook_paths::completed(ev) {
        let Some(rel) = relative(&root, &path) else { continue };
        match edited {
            // 編集したファイル：次の書込に touched として添える。読んだだけのファイルは添えない。
            true => {
                let v = ws.touched.entry(conv.clone()).or_default();
                if !v.contains(&rel) {
                    v.push(rel.clone());
                }
                note.push_str(&format!(" touched={rel}"));
            }
            // 記憶を読んだ後に、その取手の先を開いた（followed）。
            false => {
                // 今の世代の読取りだけに結ぶ（圧縮・clearの前の読取りを、新しい文脈の行動へ結ばない。R6）。
                let s = crate::ctx::Session {
                    conversation: Some((ev.client.clone(), ev.session_id.clone())),
                    gen_seen: am_store::query::conversation_gen(ws.conn(), &conv).ok().flatten(),
                    ..crate::ctx::Session::new("hook", &ev.client, build)
                };
                let read = useful::reads_in_scope(ws, &s);
                let with_anchor = am_store::query::memories_with_anchor_path(ws.conn(), &rel).map_err(|e| e.to_string())?;
                let mut uses = vec![];
                for mid in with_anchor.iter().filter(|m| read.contains_key(*m)) {
                    let already: i64 = ws
                        .conn()
                        .query_row(
                            "SELECT count(*) FROM uses WHERE memory_id=?1 AND scope_key=?2 AND kind='followed'",
                            rusqlite::params![mid, s.scope_key()],
                            |r| r.get(0),
                        )
                        .unwrap_or(1);
                    if already == 0 {
                        uses.push(useful::make_use(ws, &s, mid, "followed", useful::W_FOLLOWED, read[mid].clone()));
                    }
                }
                if !uses.is_empty() {
                    note.push_str(&format!(" followed={}", uses.len()));
                    let _u = ws.apply(&cx, Command::RecordUses(uses)).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths() {
        let root = std::path::Path::new(r"f:\ANTIGRABTY\デュエマしようぜ！");
        assert_eq!(relative(root, r"F:\ANTIGRABTY\デュエマしようぜ！\CLAUDE.md").as_deref(), Some("CLAUDE.md"));
        assert_eq!(relative(root, "doc/a.md").as_deref(), Some("doc/a.md"));
        assert_eq!(relative(root, r"C:\other\x.md"), None);
        assert_eq!(relative(root, r"\\server\other\x.md"), None);
        assert_eq!(relative(root, "/other/x.md"), None);
        let unix_root = std::path::Path::new("/projects/記憶");
        assert_eq!(relative(unix_root, "/projects/記憶/doc/a.md").as_deref(), Some("doc/a.md"));
    }
}
