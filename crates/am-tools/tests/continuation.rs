//! 「前回の続き」「最新の状況」で来たAgentに、新しく書かれた記録を返す（2026-11-10 実利用で、
//! 「続き」が「文の続き」に字面で当たり、当日の作業が出なかった）。
//! 「続き」等の語は記憶の学習語にしない。読取りの取手は同じ場所を1行だけ出す。
use am_store::Store;
use am_tools::{
    ctx::{Session, Workspace},
    tools::call,
};
use serde_json::{json, Value};

fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}

fn saved_id(text: &str) -> String {
    text.split('`').nth(1).unwrap().to_string()
}

fn headings(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.strip_prefix("### ")).map(|l| l.to_string()).collect()
}

fn fixture() -> (tempfile::TempDir, Workspace, Session) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/設計.md"), "# 設計\n").unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("project", Some(root), store, None, None, "t").unwrap();
    let mut s = Session::new("c1", "claude-code", "t");
    s.conversation = Some(("claude-code".into(), "S1".into()));
    (dir, w, s)
}

#[test]
fn continuation_question_returns_newest_records_and_does_not_learn_the_word() {
    let (_d, mut w, mut s) = fixture();
    // 古い記録が「続き」という語を本文に持っていても、それで選ばない。
    run(&mut w, &mut s, "write_context", json!({"topic": "文の続きの予測", "content": "文の続きのロジットを測った。"}));
    run(&mut w, &mut s, "write_context", json!({"topic": "棚の設計 第1版", "content": "棚は木構造で持つ。"}));
    run(&mut w, &mut s, "write_context", json!({"topic": "棚の設計 第2版", "content": "棚は点と繋がりにした。"}));
    let newest = saved_id(&run(&mut w, &mut s, "write_context", json!({"topic": "音の調整", "content": "効果音の音量を下げた。"})));

    let found = run(&mut w, &mut s, "search_context", json!({"query": "前回の続き"}));
    let order = headings(&found);
    assert_eq!(order.first().map(String::as_str), Some("音の調整"), "{found}");
    assert!(found.contains("新しく書かれた順"), "{found}");

    // 話題の語があれば、その語を含む記録の中で新しい順。
    let topic = run(&mut w, &mut s, "search_context", json!({"query": "設計の続き"}));
    assert_eq!(headings(&topic), vec!["棚の設計 第2版".to_string(), "棚の設計 第1版".to_string()], "{topic}");
    assert!(topic.contains("「設計」に当たる候補を新しく書かれた順"), "{topic}");

    // 「続き」の検索から読んでも、「続き」を思い出す語にしない。
    let sid = found.split(&format!("`{newest}@")).nth(1).and_then(|r| r.split('`').next()).unwrap().to_string();
    run(&mut w, &mut s, "read_context", json!({"id": format!("{newest}@{sid}")}));
    let learned: i64 = w.conn().query_row("SELECT count(*) FROM learned_evidence WHERE term IN ('続き','前回')", [], |r| r.get(0)).unwrap();
    assert_eq!(learned, 0);
}

#[test]
fn same_place_is_listed_once_in_read_context() {
    let (_d, mut w, mut s) = fixture();
    let id = saved_id(&run(
        &mut w,
        &mut s,
        "write_context",
        json!({"content": "設計を見直した。", "anchors": ["docs/設計.md"], "source_ref": "docs/設計.md"}),
    ));
    let read = run(&mut w, &mut s, "read_context", json!({"id": id}));
    assert_eq!(read.matches(" docs/設計.md").count(), 1, "{read}");
}
