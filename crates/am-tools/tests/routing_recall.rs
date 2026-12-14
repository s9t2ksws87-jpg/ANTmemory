//! 実チャットで見つけた、接続先の見落としと検索由来タグの否定を再現する。
use am_store::{query, Store};
use am_tools::{
    ctx::{Session, Workspace},
    render::estimate_tokens,
    tools::call,
    workspace::FALLBACK_NOTICE,
};
use serde_json::{json, Value};

fn fixture() -> (tempfile::TempDir, Workspace, Session) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let ws = Workspace::new("t", Some(d.path().into()), store, None, None, "t").unwrap();
    (d, ws, Session::new("original", "codex", "t"))
}
fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}
fn reference(text: &str) -> String {
    text.split("**read:** `").nth(1).unwrap().split('`').next().unwrap().into()
}

#[test]
fn reading_then_rejecting_across_connections_stops_recall_without_touching_raw_or_other_terms() {
    let (_d, mut w, mut original) = fixture();
    let raw = "実験記録。本文をそのまま保つ。";
    let saved = run(&mut w, &mut original, "write_context", json!({"content":raw}));
    let mid = saved.split('`').nth(1).unwrap().to_string();
    let found = run(&mut w, &mut original, "search_context", json!({"query":"実験記録 xyzzyaudit","search_mode":"bm25"}));
    let via = reference(&found);
    let mut reader = Session::new("reader", "codex", "t");
    run(&mut w, &mut reader, "read_context", json!({"id":via}));
    assert!(run(&mut w, &mut original, "search_context", json!({"query":"xyzzyaudit","search_mode":"bm25"})).contains(&mid));
    let other = run(&mut w, &mut original, "search_context", json!({"query":"実験記録 keepword","search_mode":"bm25"}));
    run(&mut w, &mut reader, "read_context", json!({"id":reference(&other)}));
    let mut reject = Session::new("reject", "antigravity", "t");
    run(&mut w, &mut reject, "read_context", json!({"id":via,"verdict":"not_relevant"}));
    let strength = |w: &Workspace| -> f64 {
        w.conn().query_row("SELECT raw FROM learned_tags WHERE memory_id=?1 AND term='xyzzyaudit' AND class='recall'", [&mid], |r| r.get(0)).unwrap()
    };
    let negative = strength(&w);
    assert!(negative <= 0.0);
    let mut repeated = Session::new("repeat", "codex", "t");
    run(&mut w, &mut repeated, "read_context", json!({"id":via,"verdict":"not_relevant"}));
    assert_eq!(strength(&w), negative); // 同じ検索元scopeの明示否定は重複計上しない。
    assert!(!run(&mut w, &mut original, "search_context", json!({"query":"xyzzyaudit","search_mode":"bm25"})).contains(&mid));
    assert!(run(&mut w, &mut original, "search_context", json!({"query":"keepword","search_mode":"bm25"})).contains(&mid));
    assert_eq!(query::view(w.conn(), &mid).unwrap().unwrap().content, raw);
    let retained: i64 = w.conn().query_row("SELECT count(*) FROM uses WHERE memory_id=?1", [&mid], |r| r.get(0)).unwrap();
    assert!(retained >= 4); // 観測と否定の履歴は消さない。
}

#[test]
fn search_rejection_also_cancels_the_learned_only_candidate() {
    let (_d, mut w, mut s) = fixture();
    let saved = run(&mut w, &mut s, "write_context", json!({"content":"実験記録"}));
    let mid = saved.split('`').nth(1).unwrap().to_string();
    let first = run(&mut w, &mut s, "search_context", json!({"query":"実験記録 xyzzyaudit","search_mode":"bm25"}));
    run(&mut w, &mut s, "read_context", json!({"id":reference(&first)}));
    run(&mut w, &mut s, "search_context", json!({"query":"xyzzyaudit","search_mode":"bm25","not_relevant":[mid]}));
    // フィードバックを受けた次の検索から反映する（この呼出し自身の順位は学習前に計算される）。
    assert!(!run(&mut w, &mut s, "search_context", json!({"query":"xyzzyaudit","search_mode":"bm25"})).contains(&mid));
}

#[test]
fn fallback_notice_is_once_and_shares_the_budget_without_truncating_full_raw() {
    let (_d, mut w, mut s) = fixture();
    let saved = run(&mut w, &mut s, "write_context", json!({"content":"実験記録。".repeat(300)}));
    let mid = saved.split('`').nth(1).unwrap().to_string();
    s.workspace_notice = Some(FALLBACK_NOTICE().into());
    let invalid = call(&mut w, &mut s, "search_context", &json!({"query":"実験記録","token_budget":1000001}));
    assert!(invalid.is_error && s.workspace_notice.is_some());
    let found = run(&mut w, &mut s, "search_context", json!({"query":"実験記録","search_mode":"bm25","token_budget":500}));
    assert!(found.starts_with(FALLBACK_NOTICE()) && estimate_tokens(&found) <= 500);
    assert!(s.workspace_notice.is_none());
    assert!(!run(&mut w, &mut s, "show_goals", json!({})).contains("_shared"));
    s.workspace_notice = Some(FALLBACK_NOTICE().into());
    let read = run(&mut w, &mut s, "read_context", json!({"id":mid}));
    assert!(read.starts_with(FALLBACK_NOTICE()) && read.ends_with(&"実験記録。".repeat(300)));
}

#[test]
fn binding_notice_names_the_linked_workspace_once() {
    let (_d, mut w, mut s) = fixture();
    let bound = am_tools::workspace::Resolved {
        slug: "other-project".into(),
        root: Some("/work/other-project".into()),
        source: "binding:/work/scratch/.antmemory-workspace".into(),
    };
    let notice = am_tools::workspace::connection_notice(&bound).unwrap();
    s.workspace_notice = Some(notice.clone());
    let first = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(first.contains("接続先: other-project") && first.contains(".antmemory-workspace"), "{first}");
    assert!(!run(&mut w, &mut s, "show_goals", json!({})).contains("接続先:"), "2回目以降は出さない");
}

fn long_binding_notice() -> String {
    am_tools::workspace::connection_notice(&am_tools::workspace::Resolved {
        slug: format!("{}-01234567", "長い作業名".repeat(30)),
        root: Some(format!("F:/projects/{}/target", "参照先".repeat(30)).into()),
        source: format!("binding:F:/projects/{}/scratch/.antmemory-workspace", "参照元".repeat(30)),
    }).unwrap()
}

#[test]
fn linked_notice_waits_for_formatted_response_and_keeps_state_json_for_cas() {
    let (_d, mut w, mut seed) = fixture();
    let value = json!({"phase":"ready","nested":{"n":2}});
    run(&mut w, &mut seed, "set_state", json!({"key":"work.current","value":value}));
    let original_state = run(&mut w, &mut seed, "get_state", json!({"key":"work.current"}));
    let saved = run(&mut w, &mut seed, "write_context", json!({"topic":"route","content":"routecheck body"}));
    let mid = saved.split('`').nth(1).unwrap();
    let mut linked = Session::new("linked", "codex", "t");
    linked.workspace_notice = Some(long_binding_notice());
    let state = run(&mut w, &mut linked, "get_state", json!({"key":"work.current"}));
    assert_eq!(state, original_state, "初回でもget_stateの従来のJSON表示をそのまま返す");
    let expected: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(expected, value);
    assert!(linked.workspace_notice.is_some(), "通知は失わず次の整形応答まで待つ");
    let found = run(&mut w, &mut linked, "search_context", json!({"query":"routecheck","search_mode":"bm25","token_budget":100}));
    assert!(found.contains(".antmemory-workspace") && found.contains(mid), "{found}");
    assert!(estimate_tokens(&found) <= 100, "{found}");
    assert!(linked.workspace_notice.is_none());
    run(&mut w, &mut linked, "set_state", json!({"key":"work.current","expected_value":expected,"value":{"phase":"done"}}));
    assert_eq!(serde_json::from_str::<Value>(&run(&mut w, &mut linked, "get_state", json!({"key":"work.current"}))).unwrap(), json!({"phase":"done"}));
    assert!(!run(&mut w, &mut linked, "show_goals", json!({})).contains(".antmemory-workspace"));
}

#[test]
fn long_link_notice_respects_small_budgets_and_keeps_the_result() {
    let (_d, mut w, mut seed) = fixture();
    let saved = run(&mut w, &mut seed, "write_context", json!({"topic":"route","content":"routecheck body"}));
    let mid = saved.split('`').nth(1).unwrap();
    // 予算は実際の token の単位（V6 で見積式を実 token に合わせた。旧式の 50・100・200 は実 token で約 70・140・270。通知の中の id まで残すには 90 から）。
    for budget in [90, 140, 270] {
        let mut linked = Session::new(&format!("linked-{budget}"), "codex", "t");
        linked.workspace_notice = Some(long_binding_notice());
        let found = run(&mut w, &mut linked, "search_context", json!({"query":"routecheck","search_mode":"bm25","token_budget":budget}));
        assert!(estimate_tokens(&found) <= budget, "budget={budget} {} {found}", estimate_tokens(&found));
        assert!(found.contains(".antmemory-workspace") && found.contains("01234567") && found.contains(mid), "{found}");
        if budget >= 140 { assert!(found.contains("body"), "本文の枠を通知で奪わない: {found}"); }
        assert!(linked.workspace_notice.is_none());
    }
}

#[test]
fn linked_notice_does_not_change_full_raw_and_survives_failed_calls() {
    let (_d, mut w, mut seed) = fixture();
    let raw = "\r\nRawの先頭🧠と末尾。\n".repeat(300);
    let saved = run(&mut w, &mut seed, "write_context", json!({"content":raw}));
    let mid = saved.split('`').nth(1).unwrap();
    let mut linked = Session::new("linked", "codex", "t");
    linked.workspace_notice = Some(long_binding_notice());
    let invalid = call(&mut w, &mut linked, "search_context", &json!({"query":"Raw","token_budget":1000001}));
    assert!(invalid.is_error && linked.workspace_notice.is_some());
    let read = run(&mut w, &mut linked, "read_context", json!({"id":mid}));
    assert!(read.contains(".antmemory-workspace") && read.ends_with(&raw));
    assert!(linked.workspace_notice.is_none());
    assert_eq!(query::view(w.conn(), mid).unwrap().unwrap().content, raw);
    assert!(!run(&mut w, &mut linked, "read_context", json!({"id":mid})).contains(".antmemory-workspace"));
}

#[test]
fn linked_partial_read_reserves_raw_and_continuation_before_optional_metadata() {
    let (_d, mut w, mut seed) = fixture();
    let raw = "境界Raw🧠\r\n".repeat(400);
    let saved = run(&mut w, &mut seed, "write_context", json!({"topic":"観".repeat(40),"content":raw}));
    let mid = saved.split('`').nth(1).unwrap();
    run(&mut w, &mut seed, "set_visibility", json!({"id":mid,"visibility":"archive","reason":"fixture"}));
    run(&mut w, &mut seed, "supersede_context", json!({"old_id":mid,"content":"新しい本文","reason":"fixture"}));
    let mut linked = Session::new("partial-linked", "codex", "t");
    linked.workspace_notice = Some(long_binding_notice());
    let read = run(&mut w, &mut linked, "read_context", json!({"id":mid,"token_budget":100,"verbose":true}));
    assert!(estimate_tokens(&read) <= 100, "{}: {read}", estimate_tokens(&read));
    assert!(read.contains(mid) && read.contains(".antmemory-workspace") && read.contains("部分Raw start=0") && read.contains("履歴"), "{read}");
    let (page, next) = read.rsplit_once("\n続き: ").expect("範囲Rawには続きの位置を返す");
    let shown = page.rsplit_once("\n\n").unwrap().1;
    assert!(!shown.is_empty() && raw.starts_with(shown), "原文の正確な先頭を返す: {read}");
    let offset = next.split("start=").nth(1).unwrap().trim_end_matches(')').parse::<usize>().unwrap();
    assert_eq!(offset, shown.encode_utf16().count());
    assert!(offset > 0 && !shown.contains('\u{fffd}'));
    let rest = run(&mut w, &mut linked, "read_context", json!({"id":mid,"start":offset,"length":1000000}));
    let full = am_tools::render::Utf16Text::new(&raw);
    assert!(rest.ends_with(&full.slice(offset, full.len())));
    assert_eq!(query::view(w.conn(), mid).unwrap().unwrap().content, raw);
}
