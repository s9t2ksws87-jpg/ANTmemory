//! A shared transport must not join different chats, failed actions, or pre-compaction context.
use am_tools::{
    ctx::{Session, Workspace},
    hooks::{self, HookEvent, CONTEXT_KEY},
    mcp::Conn,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn fixture() -> (tempfile::TempDir, Conn) {
    let d = tempfile::tempdir().unwrap();
    let store = am_store::Store::create(&d.path().join("v4.db"), "test").unwrap();
    let ws = Workspace::new("test", Some(d.path().into()), store, None, None, "test").unwrap();
    (
        d,
        Conn {
            ws: Arc::new(Mutex::new(ws)),
            session: Session::new("shared", "codex", "test"),
        },
    )
}
fn event(client: &str, session: &str, name: &str, args: Value) -> HookEvent {
    HookEvent {
        client: client.into(),
        event: "PreToolUse".into(),
        session_id: session.into(),
        cwd: None,
        source: None,
        tool_name: Some(name.into()),
        tool_input: args,
        tool_response: Value::Null,
        error: None,
    }
}
fn prepared(c: &Conn, session: &str, tool: &str, mut args: Value) -> Value {
    let e = event(&c.session.client, session, &format!("mcp__ant_memory__{tool}"), args.clone());
    let mut w = c.ws.lock().unwrap();
    hooks::apply(&mut w, &e, "test").unwrap();
    let t = hooks::prepare_context(&mut w, &e).unwrap().unwrap();
    args[CONTEXT_KEY] = json!(t);
    args
}
fn run(c: &mut Conn, tool: &str, args: Value) -> Value {
    serde_json::from_str::<Value>(
        &c.handle_line(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}}).to_string())
            .unwrap(),
    )
    .unwrap()["result"]
        .clone()
}
fn text(v: &Value) -> &str {
    v["content"][0]["text"].as_str().unwrap()
}
fn write(c: &mut Conn, content: &str, anchors: Value) -> String {
    let v = run(c, "write_context", json!({"content":content,"anchors":anchors}));
    assert_eq!(v["isError"], false, "{v}");
    text(&v).split('`').nth(1).unwrap().into()
}
fn uses(c: &Conn) -> i64 {
    c.ws.lock()
        .unwrap()
        .conn()
        .query_row("SELECT count(*) FROM uses WHERE kind='followed'", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn shared_connection_is_bound_per_call_and_tokens_cannot_be_replayed_or_changed() {
    let (_d, mut c) = fixture();
    let id = write(&mut c, "memory", json!([]));
    let a = prepared(&c, "a", "read_context", json!({"id":id}));
    assert_eq!(run(&mut c, "read_context", a.clone())["isError"], false);
    assert_eq!(c.session.conversation_id().as_deref(), Some("codex:a"));
    assert_eq!(run(&mut c, "read_context", a)["isError"], true);
    let b = prepared(&c, "b", "read_context", json!({"id":id}));
    assert_eq!(run(&mut c, "read_context", b)["isError"], false);
    assert_eq!(c.session.conversation_id().as_deref(), Some("codex:b"));
    run(&mut c, "list_state", json!({}));
    assert_eq!(c.session.conversation, None);
    assert!(am_tools::useful::reads_in_scope(&c.ws.lock().unwrap(), &c.session).is_empty());
    let mut bad = prepared(&c, "a", "set_state", json!({"key":"must-not-write","value":1}));
    bad["value"] = json!(2);
    assert_eq!(run(&mut c, "set_state", bad)["isError"], true);
    let w = c.ws.lock().unwrap();
    assert_eq!(
        w.conn()
            .query_row("SELECT count(*) FROM state WHERE key='must-not-write'", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn followed_requires_successful_read_in_same_chat_and_generation() {
    let (d, mut c) = fixture();
    std::fs::write(d.path().join("a.md"), "Raw").unwrap();
    let id = write(&mut c, "decision", json!(["a.md"]));
    let args = prepared(&c, "a", "read_context", json!({"id":id}));
    run(&mut c, "read_context", args);
    let mut e = event("codex", "b", "Read", json!({"file_path":d.path().join("a.md")}));
    e.event = "PostToolUse".into();
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 0);
    e.session_id = "a".into();
    e.tool_response = json!({"isError":true});
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 0);
    e.tool_response = json!({"content":"Raw"});
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 1);
    let pending = prepared(&c, "a", "read_context", json!({"id":id}));
    let mut compact = e.clone();
    compact.event = "PostCompact".into();
    hooks::apply(&mut c.ws.lock().unwrap(), &compact, "test").unwrap();
    assert_eq!(run(&mut c, "read_context", pending)["isError"], true);
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 1);
    let args = prepared(&c, "a", "read_context", json!({"id":id}));
    run(&mut c, "read_context", args);
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 1, "同じ会話のfollowedを重複加点しない");
    assert_eq!(am_tools::useful::reads_in_scope(&c.ws.lock().unwrap(), &c.session).len(), 1);
}

#[test]
fn antigravity_current_file_tools_record_followed_and_touched() {
    let (d, mut c) = fixture();
    c.session.client = "antigravity".into();
    std::fs::write(d.path().join("a.md"), "Raw").unwrap();
    let id = write(&mut c, "decision", json!(["a.md"]));
    let args = prepared(&c, "agy-chat", "read_context", json!({"id":id}));
    run(&mut c, "read_context", args);
    let mut e = event("antigravity", "agy-chat", "read_file", json!({"Path":d.path().join("a.md")}));
    e.event = "PostToolUse".into();
    e.tool_response = json!({"isError":true});
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 0);
    e.tool_response = json!({"content":"Raw"});
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(uses(&c), 1);
    for tool in ["write_file", "edit_file"] {
        e.tool_name = Some(tool.into());
        hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
        assert_eq!(c.ws.lock().unwrap().touched["antigravity:agy-chat"], vec!["a.md"]);
        let args = prepared(&c, "agy-chat", "write_context", json!({"content":format!("changed by {tool}")}));
        let v = run(&mut c, "write_context", args);
        assert_ne!(v["isError"], true, "{v}");
        let saved = text(&v).split('`').nth(1).unwrap();
        let w = c.ws.lock().unwrap();
        assert!(am_store::query::anchors_of(w.conn(), saved).unwrap().iter().any(|a| a.origin == "touched" && a.raw == "a.md"));
    }
}

#[test]
fn edits_are_scoped_and_compaction_clears_pending_touched_files() {
    let (d, mut c) = fixture();
    std::fs::write(d.path().join("a.md"), "Raw").unwrap();
    let mut e = event("codex", "a", "apply_patch", json!({"command":"*** Begin Patch\n*** Update File: a.md\n*** End Patch"}));
    e.cwd = Some(d.path().display().to_string());
    e.event = "PostToolUse".into();
    e.tool_response = json!("failed to apply");
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert!(c.ws.lock().unwrap().touched.is_empty());
    e.tool_response = json!("Success. Updated the following files:\nM a.md");
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(c.ws.lock().unwrap().touched["codex:a"], vec!["a.md"]);
    let args = prepared(&c, "b", "write_context", json!({"content":"b decision"}));
    let v = run(&mut c, "write_context", args);
    let id = text(&v).split('`').nth(1).unwrap();
    assert!(am_store::query::anchors_of(c.ws.lock().unwrap().conn(), id).unwrap().is_empty());
    e.event = "PostCompact".into();
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert!(c.ws.lock().unwrap().touched.is_empty());
    e.event = "SessionStart".into();
    e.source = Some("compact".into());
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    assert_eq!(am_store::query::conversation_gen(c.ws.lock().unwrap().conn(), "codex:a").unwrap(), Some(1));
    e.client = "antigravity".into();
    e.source = None;
    hooks::apply(&mut c.ws.lock().unwrap(), &e, "test").unwrap();
    let w = c.ws.lock().unwrap();
    let source: String = w
        .conn()
        .query_row("SELECT source FROM conversations WHERE conversation_id='antigravity:a'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(source, "hook:tools");
    assert!(hooks::relative(d.path(), "../outside.md").is_none());
}
