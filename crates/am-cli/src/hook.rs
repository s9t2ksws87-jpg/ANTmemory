//! Native client hooks: Claude Code / Codex / Antigravity.
//!
//! 終了コード0。必要な引数更新だけをstdoutへ返し、失敗はpayloadを含めずログへ残す。

use std::io::Read;

use serde_json::{json, Value};

use crate::ipc;

/// 複数の作業フォルダも、参照を辿って同じ部屋なら観測できる。別部屋なら選ばない。
fn coalesce_workspace_paths(layout: &am_tools::workspace::Layout, raw: &mut Value) -> anyhow::Result<()> {
    let paths = raw["workspacePaths"].as_array().ok_or_else(|| anyhow::anyhow!("hook: workspacePaths missing"))?;
    if paths.len() <= 1 { return Ok(()); }
    let mut root: Option<std::path::PathBuf> = None;
    for path in paths {
        let path = path.as_str().filter(|p| !p.is_empty()).ok_or_else(|| anyhow::anyhow!("hook: invalid workspacePaths"))?;
        let resolved = am_tools::workspace::resolve(layout, std::path::Path::new(path), &|k| std::env::var(k).ok()).map_err(anyhow::Error::msg)?;
        let candidate = resolved.root.ok_or_else(|| anyhow::anyhow!("hook: ambiguous workspacePaths (unresolved root)"))?;
        if let Some(previous) = &root {
            anyhow::ensure!(am_tools::workspace::same_root(previous, &candidate), "hook: ambiguous workspacePaths (different rooms)");
        }
        root = Some(candidate);
    }
    raw["workspacePaths"] = json!([paths[0]]);
    Ok(())
}

fn normalize(v: &Value, client: &str, event: Option<&str>) -> anyhow::Result<am_tools::hooks::HookEvent> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    let ag = client == "antigravity";
    let session_id = s(if ag { "conversationId" } else { "session_id" })
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("hook: conversation id missing"))?;
    let cwd = if ag {
        let paths = v["workspacePaths"].as_array().ok_or_else(|| anyhow::anyhow!("hook: workspacePaths missing"))?;
        anyhow::ensure!(paths.len() == 1, "hook: ambiguous workspacePaths");
        paths[0].as_str().map(String::from)
    } else {
        s("cwd")
    }
    .filter(|s| !s.is_empty())
    .ok_or_else(|| anyhow::anyhow!("hook: cwd missing"))?;
    let event = event
        .map(String::from)
        .or_else(|| s("hook_event_name"))
        .ok_or_else(|| anyhow::anyhow!("hook: event missing"))?;
    anyhow::ensure!(
        ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "PostCompact"].contains(&event.as_str()),
        "hook: unsupported event"
    );
    let mut ev = am_tools::hooks::HookEvent {
        client: client.into(),
        event,
        session_id,
        cwd: Some(cwd),
        source: s("source"),
        tool_name: if ag { v["toolCall"]["name"].as_str().map(String::from) } else { s("tool_name") },
        tool_input: if ag { v["toolCall"]["args"].clone() } else { v["tool_input"].clone() },
        tool_response: v["tool_response"].clone(),
        error: v.get("error").filter(|e| !e.is_null() && **e != false && **e != "").map(|e| e.to_string()),
    };
    if ag && ev.tool_name.as_deref() == Some("call_mcp_tool") && ev.tool_input["ServerName"] == "ant-memory" {
        let tool = ev.tool_input["ToolName"].as_str().ok_or_else(|| anyhow::anyhow!("hook: ToolName missing"))?;
        ev.tool_name = Some(format!("mcp__ant-memory__{tool}"));
        ev.tool_input = ev.tool_input["Arguments"].clone();
    }
    Ok(ev)
}

fn antigravity_noop(event: Option<&str>) -> Value {
    // PreToolUse requires a decision. Allow delegates to the next hook or permission policy.
    if event == Some("PreToolUse") {
        json!({"decision":"allow"})
    } else {
        json!({})
    }
}

fn output(ev: &am_tools::hooks::HookEvent, reply: &Value, raw: &Value) -> anyhow::Result<Option<Value>> {
    anyhow::ensure!(reply["ok"] == true, "hook: daemon rejected observation");
    // 1つの返事に、道具の引数の書き換え（会話の識別）と、会話へ足す文（圧縮の後の続き）の両方が載ることがある。
    let mut out = serde_json::Map::new();
    if let Some(token) = reply["context"].as_str() {
        let mut args = ev.tool_input.clone();
        args.as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("hook: invalid tool args"))?
            .insert(am_tools::hooks::CONTEXT_KEY.into(), json!(token));
        if ev.client == "antigravity" {
            if raw["toolCall"]["name"] == "call_mcp_tool" {
                let mut envelope = raw["toolCall"]["args"].clone();
                envelope["Arguments"] = args;
                args = envelope;
            }
            return Ok(Some(json!({"decision":"allow", "overwrite":args})));
        }
        out.insert("permissionDecision".into(), json!("allow"));
        out.insert("updatedInput".into(), args);
    }
    if let Some(text) = reply["resume"].as_str() {
        out.insert("additionalContext".into(), json!(text));
    }
    if !out.is_empty() {
        out.insert("hookEventName".into(), json!(ev.event));
        return Ok(Some(json!({"hookSpecificOutput":out})));
    }
    Ok((ev.client == "antigravity").then(|| antigravity_noop(Some(&ev.event))))
}

pub fn run(client: Option<String>, event: Option<String>) -> i32 {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).ok();
    let client = client.or_else(|| std::env::var("ANT_MEMORY_CLIENT").ok()).unwrap_or_else(|| "claude-code".into());
    let r = (|| -> anyhow::Result<Option<Value>> {
        let layout = ipc::layout()?;
        let mut v: Value = serde_json::from_str(&input)?;
        if client == "antigravity" { coalesce_workspace_paths(&layout, &mut v)?; }
        let ev = normalize(&v, &client, event.as_deref())?;
        let cwd = ev.cwd.as_deref().unwrap();
        let resolved = am_tools::workspace::resolve(&layout, std::path::Path::new(&cwd), &|k| std::env::var(k).ok()).map_err(anyhow::Error::msg)?;
        let reply = ipc::request(&json!({ "am": "hook", "workspace": resolved, "event": ev }), &layout, true)?;
        output(&ev, &reply, &v)
    })();
    if let Ok(Some(v)) = &r {
        println!("{v}");
    }
    if let Err(e) = r {
        if client == "antigravity" {
            println!("{}", antigravity_noop(event.as_deref()));
        }
        if let Ok(layout) = ipc::layout() {
            let p = ipc::runtime_dir(&layout).join("hook.log");
            crate::maintain::rotate(&p);
            let ts = chrono::Utc::now().to_rfc3339();
            std::fs::create_dir_all(ipc::runtime_dir(&layout)).ok();
            // hookのログにも書けなければ、clientを止めないよう諦める。
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{ts} {e}\n").as_bytes()))
                .ok();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compaction_reply_goes_into_the_conversation() {
        let ev = normalize(&json!({"session_id":"s","cwd":"a","hook_event_name":"SessionStart","source":"compact"}), "claude-code", None).unwrap();
        let v = output(&ev, &json!({"ok":true,"resume":"続き"}), &json!({})).unwrap().unwrap();
        assert_eq!(v["hookSpecificOutput"]["additionalContext"], "続き");
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert!(output(&ev, &json!({"ok":true,"resume":null}), &json!({})).unwrap().is_none(), "渡す物が無ければ何も出さない");
    }

    #[test]
    fn multiple_workspace_paths_must_resolve_to_the_same_room() {
        let d = tempfile::tempdir().unwrap();
        let layout = am_tools::workspace::Layout { antmemory_root: d.path().join("deploy") };
        let project = d.path().join("project");
        let scratch = d.path().join("scratch");
        let other = d.path().join("other");
        for p in [&project, &scratch, &other] { std::fs::create_dir_all(p).unwrap(); }
        for p in [&project, &other] { std::fs::write(p.join("Cargo.toml"), "").unwrap(); }
        std::fs::write(scratch.join(".antmemory-workspace"), project.display().to_string()).unwrap();
        let mut raw = json!({"workspacePaths":[project, scratch]});
        coalesce_workspace_paths(&layout, &mut raw).unwrap();
        assert_eq!(raw["workspacePaths"], json!([project]));
        let mut raw = json!({"workspacePaths":[project, other]});
        assert!(coalesce_workspace_paths(&layout, &mut raw).is_err());
    }
    #[test]
    fn antigravity_pre_tool_without_a_ticket_defers_to_permissions() {
        let raw = json!({"conversationId":"a", "workspacePaths":["F:/work"], "toolCall":{"name":"call_mcp_tool", "args":{"ServerName":"template-wiki", "ToolName":"list_collections", "Arguments":{}}}});
        let ev = normalize(&raw, "antigravity", Some("PreToolUse")).unwrap();
        assert_eq!(output(&ev, &json!({"ok":true}), &raw).unwrap(), Some(json!({"decision":"allow"})));
        assert_eq!(antigravity_noop(Some("PostToolUse")), json!({}));
    }
    #[test]
    fn native_payloads_preserve_arguments_and_reject_ambiguous_workspace() {
        let raw = json!({"session_id":"c", "cwd":"F:/work", "hook_event_name":"PreToolUse", "tool_name":"mcp__ant_memory__read_context", "tool_input":{"id":"123"}});
        let c = normalize(&raw, "codex", None).unwrap();
        let v = output(&c, &json!({"ok":true,"context":"ticket"}), &raw).unwrap().unwrap();
        assert_eq!(v["hookSpecificOutput"]["updatedInput"]["id"], "123");
        assert_eq!(v["hookSpecificOutput"]["updatedInput"][am_tools::hooks::CONTEXT_KEY], "ticket");
        let raw = json!({"conversationId":"a", "workspacePaths":["F:/work"], "toolCall":{"name":"call_mcp_tool", "args":{"ServerName":"ant-memory", "ToolName":"read_context", "Arguments":{"id":"123"}}}});
        let a = normalize(&raw, "antigravity", Some("PreToolUse")).unwrap();
        assert_eq!(a.tool_name.as_deref(), Some("mcp__ant-memory__read_context"));
        assert_eq!(a.tool_input, json!({"id":"123"}));
        let v = output(&a, &json!({"ok":true,"context":"ticket"}), &raw).unwrap().unwrap();
        assert_eq!(v["overwrite"]["Arguments"]["id"], "123");
        assert_eq!(v["overwrite"]["Arguments"][am_tools::hooks::CONTEXT_KEY], "ticket");
        assert_eq!(v["overwrite"]["ServerName"], "ant-memory");
        assert!(normalize(&json!({"conversationId":"a","workspacePaths":["a","b"]}), "antigravity", Some("SessionStart")).is_err());
        assert!(normalize(&json!({"cwd":"a","session_id":""}), "codex", Some("SessionStart")).is_err());
        assert!(output(&c, &json!({"ok":false}), &raw).is_err());
    }
}
