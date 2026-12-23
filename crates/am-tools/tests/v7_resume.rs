//! V7：圧縮の直後に、この会話の続きを今の写しで渡す。Agentは何も呼ばない。

use am_store::Store;
use am_tools::ctx::{Session, Workspace};
use am_tools::hooks::{apply, resume_text, HookEvent};
use am_tools::tools::call;
use serde_json::{json, Value};

fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}

fn in_conversation(client: &str, id: &str) -> Session {
    let mut s = Session::new(&format!("conn-{id}"), client, "t");
    s.conversation = Some((client.into(), id.into()));
    s
}

fn event(client: &str, id: &str, name: &str, source: Option<&str>) -> HookEvent {
    HookEvent {
        client: client.into(),
        event: name.into(),
        session_id: id.into(),
        cwd: None,
        source: source.map(String::from),
        tool_name: None,
        tool_input: json!({}),
        tool_response: json!({}),
        error: None,
    }
}

#[test]
fn compaction_hands_back_this_conversations_cards_and_notes_as_of_now() {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("部屋", Some(d.path().into()), store, None, None, "t").unwrap();
    let (mut me, mut other) = (in_conversation("claude-code", "me"), in_conversation("codex", "other"));
    let id = |r: &str| r.split('`').nth(1).unwrap().to_string();

    run(&mut w, &mut me, "post_goal", json!({ "title": "窓を直す" }));
    let mine = id(&run(&mut w, &mut me, "write_context", json!({ "content": "枠は木に決めた。次は金具。" })));
    let theirs = id(&run(&mut w, &mut other, "write_context", json!({ "content": "床の色を変えた。" })));
    run(&mut w, &mut other, "post_goal", json!({ "title": "床を直す" }));

    let ev = event("claude-code", "me", "SessionStart", Some("compact"));
    apply(&mut w, &ev, "t").unwrap();
    let t = resume_text(&mut w, &ev).unwrap();
    assert!(t.contains("窓を直す") && !t.contains("床を直す"), "自分の会話の札だけ: {t}");
    assert!(t.contains(&format!("最後の報告 `{mine}`")), "札の最後の報告へ戻れる: {t}");
    let (own, rest) = t.split_once("ほかの会話の最近の記録").unwrap();
    assert!(own.contains(&mine) && rest.contains(&theirs) && !rest.contains(&mine), "{t}");
    assert!(am_tools::render::estimate_tokens(&t) < 400, "{t}");

    // 圧縮の後だけ。入室・再開と、返事を会話へ入れると確かめていないclientには返さない。
    assert!(resume_text(&mut w, &event("claude-code", "me", "SessionStart", Some("startup"))).is_none());
    assert!(resume_text(&mut w, &event("claude-code", "me", "UserPromptSubmit", None)).is_none());
    // Codex：PostCompact の返事は会話に入らないので、次に届いたhookで一度だけ渡す。
    assert!(resume_text(&mut w, &event("codex", "other", "PostToolUse", None)).is_none(), "圧縮していない");
    assert!(resume_text(&mut w, &event("codex", "other", "PostCompact", None)).is_none());
    assert!(resume_text(&mut w, &event("codex", "third", "PostToolUse", None)).is_none(), "別の会話には渡さない");
    let t = resume_text(&mut w, &event("codex", "other", "PostToolUse", None)).unwrap();
    assert!(t.contains("床を直す") && t.contains(&theirs), "{t}");
    assert!(resume_text(&mut w, &event("codex", "other", "PostToolUse", None)).is_none(), "1度だけ");

    // まだ何も書いていない会話でも、ほかの会話の今は渡す。
    let t = resume_text(&mut w, &event("claude-code", "new", "SessionStart", Some("compact"))).unwrap();
    assert!(t.contains(&theirs) && !t.contains("この会話が"), "{t}");
}

#[test]
fn notes_after_compaction_still_belong_to_the_card_but_not_after_clear() {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("部屋", Some(d.path().into()), store, None, None, "t").unwrap();
    for (client, name, source) in [("claude-code", "SessionStart", Some("compact")), ("codex", "PostCompact", None)] {
        let mut s = in_conversation(client, "long");
        apply(&mut w, &event(client, "long", "UserPromptSubmit", None), "t").unwrap();
        run(&mut w, &mut s, "post_goal", json!({ "title": format!("{client}の長い作業"), "parent": "none" }));
        let card = s.focus.clone().unwrap();
        for round in 0..3 {
            apply(&mut w, &event(client, "long", name, source), "t").unwrap();
            let r = run(&mut w, &mut s, "write_context", json!({ "content": format!("{client}の続きを進めた {round}") }));
            assert!(r.contains(&format!("札 {card} の報告")), "圧縮の後の記録も同じ札の報告: {r}");
        }
        // /clear は話が変わるので持ち越さない。
        apply(&mut w, &event(client, "long", "SessionStart", Some("clear")), "t").unwrap();
        let r = run(&mut w, &mut s, "write_context", json!({ "content": format!("{client}の別の話") }));
        assert!(!r.contains(&card), "{r}");
    }
}
