//! V5のtool一覧：動作は「見る・置く・掲げる」。v4まで別のtoolだった操作は、同じ動作の引数に畳んだ。
//! 畳んだ形で同じことができ、v4までの名前で呼ばれても同じ処理をする（部屋の古い記録は古い名前で書かれている）。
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

fn room() -> (tempfile::TempDir, Workspace, Session) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("project", Some(root), store, None, None, "t").unwrap();
    (dir, w, Session::new("c1", "codex", "t"))
}

#[test]
fn folded_operations_work_through_the_remaining_tools() {
    let (_d, mut w, mut s) = room();
    let id = saved_id(&run(&mut w, &mut s, "write_context", json!({"content": "棚は木構造で持つ。"})));

    // 履歴：read_context(history=true)
    let fixed = run(&mut w, &mut s, "correct_context", json!({"id": id, "content": "棚は点と繋がりで持つ。", "reason": "作り直した"}));
    let new = fixed.split('`').filter(|x| x.len() == 10 && x.chars().all(|c| c.is_ascii_hexdigit())).find(|x| *x != id).unwrap().to_string();
    let history = run(&mut w, &mut s, "read_context", json!({"id": id, "history": true}));
    assert!(history.contains(&new) && history == run(&mut w, &mut s, "get_context_history", json!({"id": id})), "{history}");

    // 撤回と復帰：retract_context(restore=true)
    run(&mut w, &mut s, "retract_context", json!({"id": new, "reason": "誤り"}));
    assert!(!run(&mut w, &mut s, "search_context", json!({"query": "点と繋がり", "search_mode": "bm25"})).contains(&new));
    run(&mut w, &mut s, "retract_context", json!({"id": new, "reason": "誤りではなかった", "restore": true}));
    assert!(run(&mut w, &mut s, "search_context", json!({"query": "点と繋がり", "search_mode": "bm25"})).contains(&new));

    // 不明点：write_context(kind=unknown) と list_context(unknowns=true)
    let unknown = saved_id(&run(&mut w, &mut s, "write_context", json!({"content": "繋がりの重さの決め方が分からない。", "kind": "unknown"})));
    let open = run(&mut w, &mut s, "list_context", json!({"unknowns": true}));
    assert!(open.contains(&unknown) && !open.contains(&id), "{open}");
    assert_eq!(open, run(&mut w, &mut s, "list_unknowns", json!({})));
    assert!(run(&mut w, &mut s, "show_board", json!({})).contains("未解決の不明点 1件（list_context(unknowns=true)）"));

    // 共有の値：shared_state の3つの形（一覧・読む・書く）
    assert_eq!(run(&mut w, &mut s, "shared_state", json!({"key": "build"})), "null");
    run(&mut w, &mut s, "shared_state", json!({"key": "build", "value": {"running": true}}));
    let raw = run(&mut w, &mut s, "shared_state", json!({"key": "build"}));
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), json!({"running": true}));
    assert_eq!(raw, run(&mut w, &mut s, "get_state", json!({"key": "build"})));
    let conflict = call(&mut w, &mut s, "shared_state", &json!({"key": "build", "value": 2, "expected_value": {"running": false}}));
    assert!(conflict.is_error && conflict.text.starts_with("CAS_CONFLICT"), "{}", conflict.text);
    assert!(run(&mut w, &mut s, "shared_state", json!({})).contains("build"));
    // 読んだ値に注記を混ぜない（そのままCASへ渡せる）。
    assert!(call(&mut w, &mut s, "shared_state", &json!({"key": "build", "verbose": true})).is_error);
}

#[test]
fn quiet_arguments_do_not_add_noise_but_unknown_ones_are_named() {
    let (_d, mut w, mut s) = room();
    // 一覧に説明を載せていない引数（細かい調整・v4までの名前）は、黙って受け取る。
    let saved = run(&mut w, &mut s, "write_context", json!({"content": "音量を下げた。", "importance": "high", "source_ref": "docs/a.md"}));
    assert!(!saved.contains("未対応の引数"), "{saved}");
    let found = run(&mut w, &mut s, "search_context", json!({"query": "音量", "search_mode": "bm25", "min_score": 0.1}));
    assert!(!found.contains("未対応の引数"), "{found}");
    // 知らない引数は、名前を返す（黙って無視しない）。
    let typo = run(&mut w, &mut s, "search_context", json!({"query": "音量", "topk": 2}));
    assert!(typo.contains("未対応の引数: topk"), "{typo}");
}

#[test]
fn folded_arguments_are_checked_before_selecting_an_operation() {
    let (_d, mut w, mut s) = room();
    for args in [
        json!({"expected_value":1}), json!({"value":1}),
        json!({"key":"k", "expected_value":null}),
        json!({"key":"k", "query":"ignored"}),
        json!({"key":"k", "offset":0}), json!({"key":"k", "value":1, "limit":2}),
    ] {
        let r = call(&mut w, &mut s, "shared_state", &args);
        assert!(r.is_error, "{args}: {}", r.text);
    }
    assert_eq!(run(&mut w, &mut s, "shared_state", json!({"key":"k"})), "null");
    for (tool, args) in [
        ("list_context", json!({"unknowns":true,"candidates":true})),
        ("list_context", json!({"unknowns":"true"})),
        ("read_context", json!({"id":"missing","history":"true"})),
        ("write_context", json!({"content":"must not save","resolves_unknown":"false"})),
    ] {
        let r = call(&mut w, &mut s, tool, &args);
        assert!(r.is_error, "{tool} {args}: {}", r.text);
    }
    let saved = run(&mut w, &mut s, "write_context", json!({"content":"ordinary note","resolves_unknown":false}));
    let id = saved_id(&saved);
    let r = call(&mut w, &mut s, "retract_context", &json!({"id":id,"reason":"invalid flag","restore":"true"}));
    assert!(r.is_error, "{}", r.text);
    assert_eq!(am_store::query::view(w.conn(), &id).unwrap().unwrap().status, "active");
    // null is a valid shared value, including CAS of an absent key.
    run(&mut w, &mut s, "shared_state", json!({"key":"k","value":null,"expected_value":null}));
    assert_eq!(run(&mut w, &mut s, "shared_state", json!({"key":"k"})), "null");
}

#[test]
fn correction_can_change_only_pin_and_legacy_replacement_keeps_it() {
    let (_d, mut w, mut s) = room();
    let id = saved_id(&run(&mut w, &mut s, "write_context", json!({"content":"notice"})));
    let corrected = run(&mut w, &mut s, "correct_context", json!({"id":id,"pin":true,"reason":"post"}));
    assert!(!corrected.contains("未対応の引数") && !corrected.contains("superseded"), "{corrected}");
    let ids: Vec<String> = w.conn().prepare("SELECT id FROM memory_state WHERE status='active'").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
    let pinned = &ids[0];
    assert_eq!(am_store::query::view(w.conn(), pinned).unwrap().unwrap().visibility, "hot");
    let replaced = run(&mut w, &mut s, "supersede_context", json!({"old_id":pinned,"content":"new notice","reason":"refresh"}));
    assert!(!replaced.contains("未対応の引数"), "{replaced}");
    let newest = replaced.split("新記録 id=`").nth(1).unwrap().split('`').next().unwrap().to_string();
    assert_eq!(am_store::query::view(w.conn(), &newest).unwrap().unwrap().visibility, "hot");
    run(&mut w, &mut s, "correct_context", json!({"id":newest,"pin":false,"reason":"unpost"}));
    assert!(!run(&mut w, &mut s, "show_board", json!({})).contains("貼り紙:"));
}

#[test]
fn folded_reads_keep_search_references_and_list_filters() {
    let (_d, mut w, mut s) = room();
    for kind in [Some("unknown"), None] {
        for (author, tag) in [("codex", "chosen"), ("codex", "other"), ("antigravity", "chosen")] {
            s.client = author.into();
            let mut args = json!({"content":format!("未確認の接続 {author} {tag}"), "tags":[tag]});
            if let Some(kind) = kind { args["kind"] = json!(kind); }
            run(&mut w, &mut s, "write_context", args);
        }
    }
    for mode in ["unknowns", "candidates"] {
        let mut args = json!({"agent":"codex","tags":["chosen"]});
        args[mode] = json!(true);
        let listed = run(&mut w, &mut s, "list_context", args);
        assert!(listed.contains("1件中") && listed.contains("codex chosen"), "{listed}");
        assert!(!listed.contains("antigravity") && !listed.contains("codex other"), "{listed}");
    }
    let found = run(&mut w, &mut s, "search_context", json!({"query":"接続","search_mode":"bm25"}));
    let reference = found.split("**read:** `").nth(1).unwrap().split('`').next().unwrap();
    let history = run(&mut w, &mut s, "read_context", json!({"id":reference,"history":true}));
    assert!(history.contains("イベント:") && history.contains("[created]"), "{history}");
    let page = run(&mut w, &mut s, "read_context", json!({"id":reference,"history":true,"token_budget":100}));
    assert!(am_tools::render::estimate_tokens(&page) <= 100, "{page}");
}

#[test]
fn search_card_budget_and_continuation_use_the_v5_surface() {
    let (_d, mut w, mut s) = room();
    for i in 0..12 {
        run(&mut w, &mut s, "post_goal", json!({"title":format!("確認事項{i}：同じ部屋の現物と記録を突き合わせる"),"parent":"none"}));
    }
    run(&mut w, &mut s, "show_goals", json!({"id":"none"}));
    let found = run(&mut w, &mut s, "search_context", json!({"query":"none","search_mode":"bm25","token_budget":2000,"fresh":true}));
    for i in 1..=12 { assert!(found.contains(&format!("- g{i} ")), "{found}"); }
    assert!(am_tools::render::estimate_tokens(&found) <= 2000, "{found}");
    let tree = am_tools::goals::Tree::load(&w).unwrap();
    let omitted = am_tools::goals::render_full(&tree, None, None, &Default::default(), 0).text;
    assert!(omitted.contains("残り12札") && omitted.contains("show_goals(id=\"g1\")"), "{omitted}");
    assert!(!omitted.contains("配下") && !omitted.contains("TREE_INCOMPLETE"), "{omitted}");
}
