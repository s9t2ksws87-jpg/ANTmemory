//! V7：会話の分からない接続（C0）での入室。別々の会話が同じ接続を使っても混ざらない。

use am_store::Store;
use am_tools::ctx::{Session, Workspace};
use am_tools::tools::call;
use serde_json::{json, Value};

fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}

fn room() -> (tempfile::TempDir, Workspace) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("t", Some(d.path().into()), store, None, None, "t").unwrap();
    (d, w)
}

#[test]
fn entering_again_on_a_shared_connection_does_not_inherit_the_previous_conversations_card() {
    let (_d, mut w) = room();
    // Hermes のように、一つの接続を会話をまたいで使うclient。
    let mut s = Session::new("shared", "hermes", "t");
    run(&mut w, &mut s, "show_board", json!({}));
    run(&mut w, &mut s, "post_goal", json!({ "title": "音を作る" }));
    let r = run(&mut w, &mut s, "write_context", json!({ "content": "音の一つ目を作った。" }));
    assert!(r.contains("札 g1 の報告"), "同じ会話の中では結ぶ: {r}");
    // 次の会話が入ってくる。
    let r = run(&mut w, &mut s, "show_board", json!({}));
    assert!(!r.contains("◀"), "{r}");
    let r = run(&mut w, &mut s, "write_context", json!({ "content": "翻訳会社の記録は無かった。" }));
    assert!(!r.contains("g1"), "別の会話のメモを前の札に結ばない: {r}");

    // 会話の分かる接続では、板を見直しても作業先はそのまま。
    let mut known = Session::new("c", "claude-code", "t");
    known.conversation = Some(("claude-code".into(), "k".into()));
    run(&mut w, &mut known, "post_goal", json!({ "title": "窓を直す" }));
    let r = run(&mut w, &mut known, "show_board", json!({}));
    assert!(r.contains("◀自分の作業先"), "{r}");
    assert_eq!(known.focus.as_deref(), Some("g2"));
}

#[test]
fn search_footer_is_not_repeated_on_any_connection() {
    let (_d, mut w) = room();
    let mut s = Session::new("c0", "codex", "t");
    run(&mut w, &mut s, "post_goal", json!({ "title": "音を作る" }));
    run(&mut w, &mut s, "write_context", json!({ "content": "音の一つ目を作った。" }));
    let find = |w: &mut Workspace, s: &mut Session| run(w, s, "search_context", json!({ "query": "音の一つ目" }));
    // 板を見ずに探し始めたclientには、部屋の見出しと入口を一度だけ付ける。
    let mut fresh = Session::new("new", "codex", "t");
    assert!(find(&mut w, &mut fresh).contains("部屋の今は show_board"));
    assert!(!find(&mut w, &mut fresh).contains("部屋の今は show_board"));
    // 板を見た後の検索には付けない。札が変われば、また一度付ける。
    let mut seen = Session::new("seen", "codex", "t");
    run(&mut w, &mut seen, "show_board", json!({}));
    assert!(!find(&mut w, &mut seen).contains("部屋の今は show_board"));
    run(&mut w, &mut seen, "post_goal", json!({ "title": "音を聞く" }));
    assert!(find(&mut w, &mut seen).contains("自分の作業先: g2"));
}
