//! 実利用監査で見つけた「保存できたのに辿れない」経路の回帰。
use am_store::{query, Store};
use am_tools::{ctx::{Session, Workspace}, render::estimate_tokens, tools::call};
use serde_json::{json, Value};

fn fixture() -> (tempfile::TempDir, Workspace, Session) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "test").unwrap();
    let ws = Workspace::new("test", Some(d.path().into()), store, None, None, "test").unwrap();
    (d, ws, Session::new("repairs", "codex", "test"))
}
fn run(w: &mut Workspace, s: &mut Session, tool: &str, args: Value) -> String {
    let r = call(w, s, tool, &args);
    assert!(!r.is_error, "{tool}: {}", r.text);
    r.text
}
fn id(text: &str) -> String { text.split('`').nth(1).unwrap().into() }
fn count(w: &Workspace, table: &str) -> i64 {
    w.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn japanese_annotation_is_a_handle_and_real_parenthesized_names_survive() {
    let (d, mut w, mut s) = fixture();
    std::fs::write(d.path().join("net.py"), "original").unwrap();
    std::fs::write(d.path().join("plan（改訂）.md"), "original").unwrap();
    std::fs::write(d.path().join("net.py（語）"), "a real separate file").unwrap();
    let raw = "net.py（実装） と plan（改訂）.md と net.py（語）";
    let mid = id(&run(&mut w, &mut s, "write_context", json!({"content":raw})));
    let anchors = query::anchors_of(w.conn(), &mid).unwrap();
    assert_eq!(anchors.len(), 3);
    assert!(anchors.iter().any(|a| a.segment == "net.py" && a.raw == "net.py（実装）"));
    assert!(anchors.iter().any(|a| a.segment == "plan（改訂）.md"));
    assert!(anchors.iter().any(|a| a.segment == "net.py（語）"));
    assert_eq!(query::view(w.conn(), &mid).unwrap().unwrap().content, raw);
    let found = run(&mut w, &mut s, "search_context", json!({"query":"net.py","search_mode":"bm25"}));
    assert!(found.contains(&mid));
}

#[test]
fn all_52_handles_are_reachable_without_repeating_raw_or_inventing_a_read() {
    let (d, mut w, mut s) = fixture();
    let paths: Vec<String> = (0..52).map(|i| format!("evidence-{i:02}.md")).collect();
    for p in &paths { std::fs::write(d.path().join(p), "evidence").unwrap(); }
    let mid = id(&run(&mut w, &mut s, "write_context", json!({"content":"original Raw","anchors":paths})));
    let full = run(&mut w, &mut s, "read_context", json!({"id":mid,"verbose":true}));
    assert!(full.contains("anchor_offset=12"));
    let reads = count(&w, "reads");
    let mut offset = 0;
    let mut shown = vec![];
    loop {
        let page = run(&mut w, &mut s, "read_context", json!({"id":mid,"anchor_offset":offset,"anchor_limit":12,"token_budget":300}));
        assert!(estimate_tokens(&page) <= 300, "{page}");
        assert!(!page.contains("original Raw"));
        shown.extend(page.lines().filter(|l| l.starts_with("- [")).map(str::to_string));
        if page.contains("取手の末尾") { break; }
        let next: usize = page.rsplit("anchor_offset=").next().unwrap().split(',').next().unwrap().parse().unwrap();
        assert!(next > offset, "{page}");
        offset = next;
    }
    assert_eq!(shown.len(), 52);
    for p in paths { assert_eq!(shown.iter().filter(|l| l.contains(&p)).count(), 1, "{p}"); }
    assert_eq!(count(&w, "reads"), reads, "取手のページを本文読取実績へ昇格させない");
}

#[test]
fn observations_survive_reconnect_deduplicate_and_record_changes() {
    let (d, mut w, mut s) = fixture();
    let file = d.path().join("evidence.md");
    std::fs::write(&file, "v1").unwrap();
    let mid = id(&run(&mut w, &mut s, "write_context", json!({"content":"original","anchors":["evidence.md"]})));
    run(&mut w, &mut s, "read_context", json!({"id":mid}));
    assert_eq!(count(&w, "anchor_observations"), 1);
    let mut next = Session::new("another-connection", "codex", "test");
    run(&mut w, &mut next, "read_context", json!({"id":mid}));
    run(&mut w, &mut next, "search_context", json!({"query":"evidence.md"}));
    assert_eq!(count(&w, "anchor_observations"), 1, "同じ日に同じ結果を増やさない");
    std::fs::write(&file, "v2").unwrap();
    let changed = run(&mut w, &mut next, "read_context", json!({"id":mid}));
    assert!(changed.contains("変更あり"));
    assert_eq!(count(&w, "anchor_observations"), 2);
    std::fs::remove_file(&file).unwrap();
    run(&mut w, &mut next, "read_context", json!({"id":mid}));
    assert_eq!(count(&w, "anchor_observations"), 3);
    assert_eq!(query::view(w.conn(), &mid).unwrap().unwrap().content, "original");
    let anchors = query::anchors_of(w.conn(), &mid).unwrap();
    am_tools::anchorview::observe(&mut w, &anchors[0]);
    assert_eq!(count(&w, "anchor_observations"), 3, "viewer等の直接読取りは書き込まない");
}

#[test]
fn followups_of_ordinary_reports_show_without_resolving_other_issues() {
    let (_d, mut w, mut s) = fixture();
    let raw = "札の閲覧と検索の予算に問題。両方とも未修正。";
    let parent = id(&run(&mut w, &mut s, "write_context", json!({"content":raw})));
    let child = id(&run(&mut w, &mut s, "write_context", json!({"parent_id":parent,"content":"札の閲覧だけ修正した。検索は未確認。"})));
    let read = run(&mut w, &mut s, "read_context", json!({"id":parent}));
    assert!(read.contains(&child) && read.contains("札の閲覧だけ修正"));
    assert!(read.ends_with(raw));
    assert_eq!(query::status_of(w.conn(), &parent).unwrap().as_deref(), Some("active"));
    let found = run(&mut w, &mut s, "search_context", json!({"query":"札の閲覧"}));
    assert!(found.contains(&format!("再観測:{child}")));
    assert!(!query::history(w.conn(), &parent).unwrap().1.iter().any(|r| r.kind == "resolves"));
    run(&mut w, &mut s, "retract_context", json!({"id":child,"reason":"再確認で撤回"}));
    let read = run(&mut w, &mut s, "read_context", json!({"id":parent}));
    assert!(!read.contains(&child), "撤回された再観測を現在の結論にしない");
}

#[test]
fn unknown_candidates_remain_candidates_and_do_not_mutate_raw() {
    let (_d, mut w, mut s) = fixture();
    let note = id(&run(&mut w, &mut s, "write_context", json!({"content":"出力を確認。保存は未確認。"})));
    let negated = id(&run(&mut w, &mut s, "write_context", json!({"content":"未確認だったが保存を確認した。"})));
    let formal = id(&run(&mut w, &mut s, "write_context", json!({"kind":"unknown","content":"別の正式なUnknown"})));
    let list = run(&mut w, &mut s, "list_unknowns", json!({"token_budget":300}));
    assert!(estimate_tokens(&list) <= 300 && list.contains(&formal) && !list.contains(&note));
    let candidates = run(&mut w, &mut s, "list_unknowns", json!({"candidates":true,"token_budget":600}));
    assert!(candidates.contains(&note) && candidates.contains(&negated) && !candidates.contains(&formal));
    assert!(candidates.contains("未解決とは未判定"));
    assert_eq!(query::view(w.conn(), &note).unwrap().unwrap().kind, "note");
    for budget in [100, 150, 300] {
        for candidates in [false, true] {
            let page = run(&mut w, &mut s, "list_unknowns", json!({"candidates":candidates,"token_budget":budget}));
            assert!(estimate_tokens(&page) <= budget, "{budget}: {page}");
        }
    }
}

#[test]
fn identifier_search_excludes_substrings_and_explains_its_mode() {
    let (_d, mut w, mut s) = fixture();
    let exact = id(&run(&mut w, &mut s, "write_context", json!({"content":"GRASP_WRONGED と OFFER_BAD を観測した。"})));
    let other = id(&run(&mut w, &mut s, "write_context", json!({"content":"GRASP_WRONGEDLY と OFFER_BADLY は別の識別子。"})));
    let found = run(&mut w, &mut s, "search_context", json!({"query":"GRASP_WRONGED OFFER_BAD","verbose":true}));
    assert!(found.contains(&exact) && !found.contains(&other));
    assert!(found.contains("識別子は文字一致") && !found.contains("unavailable"));
    let missing = run(&mut w, &mut s, "search_context", json!({"query":"UNREGISTERED_IDENTIFIER"}));
    assert!(!missing.contains(&exact) && !missing.contains(&other));
}
