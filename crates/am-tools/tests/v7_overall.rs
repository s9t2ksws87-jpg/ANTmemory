//! V7：全体目標は、ユーザーが全体を俯瞰して言ったこと（「全体目標」という言葉）だけ。目の前の依頼は作業の札。

use am_store::Store;
use am_tools::ctx::{Session, Workspace};
use am_tools::tools::call;
use serde_json::{json, Value};

fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}

#[test]
fn requests_become_work_cards_and_only_words_about_the_overall_goal_become_overall_goals() {
    let d = tempfile::tempdir().unwrap();
    let proj = d.path().join(".claude/projects/ws");
    std::fs::create_dir_all(&proj).unwrap();
    let line = |t: &str| json!({ "type": "user", "sessionId": "S7", "cwd": "ws", "message": { "role": "user", "content": t } }).to_string();
    std::fs::write(proj.join("S7.jsonl"), [line("効果音は全部作り直すこと"), line("全体目標は春の展示に出すこと。3/1だよ")].join("\n")).unwrap();
    std::env::set_var("USERPROFILE", d.path());
    std::env::set_var("HOME", d.path());
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("project", None, store, None, None, "t").unwrap();
    let mut s = Session::new("c", "claude-code", "t");
    s.conversation = Some(("claude-code".into(), "S7".into()));
    s.cwd = Some("ws".into());
    let kind = |w: &Workspace, id: &str| -> String { w.conn().query_row("SELECT kind FROM goals WHERE id=?1", [id], |r| r.get(0)).unwrap() };

    // 本物の発言の引用でも、目の前の依頼なら作業の札。Agentに直させず、候補も作らない。
    let r = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "効果音をすべて作り直す", "quote": "効果音は全部作り直すこと", "parent": "none" }));
    assert!(r.contains("札を掲げた: g1") && r.contains("作業の札として掲げた"), "{r}");
    assert_eq!(kind(&w, "g1"), "work");
    // 引用なし・照合できない引用も同じ。
    let r = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "引用なし", "parent": "none" }));
    assert!(r.contains("作業の札として掲げた"), "{r}");
    let r = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "言っていない", "quote": "全体目標は世界征服にする", "parent": "none" }));
    assert!(r.contains("作業の札として掲げた"), "{r}");
    assert_eq!(kind(&w, "g3"), "work");
    let proposals: i64 = w.conn().query_row("SELECT count(*) FROM goal_proposals", [], |r| r.get(0)).unwrap();
    assert_eq!(proposals, 0);

    // 俯瞰の発言は全体目標になる。
    let r = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "春の展示", "quote": "全体目標は春の展示に出すこと" }));
    assert!(r.contains("札を掲げた: g4 春の展示（全体目標）"), "{r}");
    assert_eq!(kind(&w, "g4"), "overall");
    // 別の会話が同じ発言でまた掲げても、増えずに同じ札が作業先になる。
    let mut later = Session::new("c2", "claude-code", "t");
    later.conversation = Some(("claude-code".into(), "S8".into()));
    later.cwd = Some("ws".into());
    let r = run(&mut w, &mut later, "post_goal", json!({ "kind": "overall", "title": "展示", "quote": "全体目標は春の展示に出すこと。3/1だよ" }));
    assert!(r.contains("g4 春の展示 が既に掲がっている"), "{r}");
    assert_eq!(later.focus.as_deref(), Some("g4"));

    // 題はAgentが付けるので、板と一覧ではユーザーの言葉をそのまま並べる。
    for tool in ["show_board", "show_goals"] {
        let r = run(&mut w, &mut s, tool, json!({}));
        assert!(r.contains("春の展示") && r.contains("「全体目標は春の展示に出すこと」"), "{tool}: {r}");
    }
}
