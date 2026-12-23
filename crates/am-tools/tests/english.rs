//! 英語の設定（`ANT_MEMORY_LANG=en`）で、英語の記録だけの部屋なら、toolの応答に日本語の文字が一つも出ないことを確かめる（V6）。
//!
//! 作者（2026-12-14）「一応公開版の方は英語と日本語に設定で切り替え(検索に使っているモデルも英語用に変える。devのこっちで確認とかしておいて、公開版に反映する感じ。…)」
//! 記録の本文はユーザーの物なので訳さない。訳すのは部屋の側が足す文字（見出し・印・案内・エラー）だけ。
//! だから記録を英語だけにして、応答の全体に日本語の文字（かな・漢字・全角の記号）が無いことを見る。

use am_domain::lang::{set_thread, Lang};
use am_store::Store;
use am_tools::{
    ctx::{Session, Workspace},
    tools::call,
};
use serde_json::{json, Value};

/// 日本語の文字：全角の記号（〔〕「」・。、）・かな・漢字・全角の英数。
fn japanese(text: &str) -> Vec<char> {
    let mut found: Vec<char> = text
        .chars()
        .filter(|c| matches!(*c as u32, 0x3000..=0x30FF | 0x3400..=0x9FFF | 0xFF00..=0xFFEF))
        .collect();
    found.dedup();
    found
}

fn english(tool: &str, args: &Value, text: &str) {
    let found = japanese(text);
    assert!(found.is_empty(), "{tool} {args} に日本語の文字 {found:?}:\n{text}");
}

/// 呼んで、成功でも失敗でも応答を英語か確かめる。成功したかを返す。
fn run(w: &mut Workspace, s: &mut Session, tool: &str, args: Value) -> (bool, String) {
    let r = call(w, s, tool, &args);
    if std::env::var_os("ANT_MEMORY_EN_DUMP").is_some() {
        eprintln!("=== {tool} {args}\n{}\n", r.text); // 英語の出来を目で読むとき
    }
    english(tool, &args, &r.text);
    (!r.is_error, r.text)
}

fn ok(w: &mut Workspace, s: &mut Session, tool: &str, args: Value) -> String {
    let (ok, text) = run(w, s, tool, args.clone());
    assert!(ok, "{tool} {args}: {text}");
    text
}

fn saved_id(text: &str) -> String {
    text.split('`').nth(1).unwrap().to_string()
}

#[test]
fn every_tool_answers_in_english_with_english_records() {
    set_thread(Some(Lang::En));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/login.rs"), "fn login() {}\nfn logout() {}\n").unwrap();
    std::fs::write(root.join("README.md"), "# Project\n\n## Setup\nRun it.\n").unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("project", Some(root.clone()), store, None, None, "t").unwrap();
    let mut s = Session::new("c-en", "claude-code", "t");
    let mut other = Session::new("c-en-2", "codex", "t");

    // 接続時の案内と tool の一覧（説明・引数の説明）。
    english("instructions", &json!({}), am_tools::tools::instructions());
    english("tools/list", &json!({}), &am_tools::tools::list().to_string());

    // 空の部屋。
    ok(&mut w, &mut s, "show_board", json!({}));
    ok(&mut w, &mut s, "show_goals", json!({}));
    ok(&mut w, &mut s, "search_context", json!({ "query": "login" }));

    // 書く：普通の記録・取手つき・貼り紙・不明点・仮説・解決。
    let first = saved_id(&ok(&mut w, &mut s, "write_context", json!({
        "content": "Login now uses a session cookie. Decided because the token header broke the proxy. Not verified on mobile yet. Next step: test logout.",
        "topic": "Login uses a session cookie",
        "anchors": ["src/login.rs:L1-L2", "README.md#Setup", "src/missing.rs"],
    })));
    let pinned = saved_id(&ok(&mut w, &mut s, "write_context", json!({ "content": "Freeze merges on Friday.", "pin": true })));
    let unknown = saved_id(&ok(&mut w, &mut s, "write_context", json!({ "content": "Does logout clear the cookie on Safari?", "kind": "unknown" })));
    ok(&mut w, &mut s, "write_context", json!({ "content": "Maybe Safari keeps it until the tab closes.", "kind": "hypothesis", "parent_id": unknown }));
    ok(&mut w, &mut s, "write_context", json!({ "content": "Checked: Safari clears it on logout.", "kind": "observation", "parent_id": unknown, "resolves_unknown": true }));
    ok(&mut w, &mut s, "write_context", json!({ "content": "Follow-up: logout test passed on desktop; mobile still unverified.", "parent_id": first }));

    // 札：作業目標・全体目標（引用なしは候補になる）・編集・下ろす。
    let posted = ok(&mut w, &mut s, "post_goal", json!({ "title": "Fix login on mobile", "note": "users report being logged out" }));
    let gid = posted.split_whitespace().find(|w| w.starts_with('g') && w[1..].chars().all(|c| c.is_ascii_digit())).unwrap().to_string();
    ok(&mut w, &mut s, "post_goal", json!({ "title": "Ship version 2", "kind": "overall" }));
    // A proposal left over from V6 (V7 makes no new ones).
    let left = am_domain::Proposal { id: "p1".into(), action: "post".into(), goal_id: None, parent: None, title: Some("Ship".into()), quote: String::new(), reason: Some("no quote".into()) };
    let _p = w.apply(&s.apply_ctx(), am_domain::Command::ProposeGoal(left)).unwrap();
    ok(&mut w, &mut s, "post_goal", json!({ "id": gid, "note": "users on iOS report being logged out" }));
    ok(&mut w, &mut s, "write_context", json!({ "content": "Report: cookie SameSite was the cause on iOS." }));
    ok(&mut w, &mut s, "show_goals", json!({ "id": gid, "trace": true }));
    ok(&mut w, &mut s, "show_goals", json!({ "verbose": true }));

    // 見る：板（別のAgent）・検索のいろいろ・読む・一覧。
    ok(&mut w, &mut other, "show_board", json!({}));
    ok(&mut w, &mut other, "show_board", json!({ "full": true }));
    let found = ok(&mut w, &mut other, "search_context", json!({ "query": "login cookie" }));
    let read_ref = found.split("**read:** `").nth(1).unwrap().split('`').next().unwrap().to_string();
    ok(&mut w, &mut other, "search_context", json!({ "query": "latest" }));
    ok(&mut w, &mut other, "search_context", json!({ "query": "latest on login" }));
    ok(&mut w, &mut other, "search_context", json!({ "query": "src/login.rs" }));
    ok(&mut w, &mut other, "search_context", json!({ "query": "login cookie", "verbose": true, "token_budget": 120 }));
    ok(&mut w, &mut other, "search_context", json!({ "query": "nothing matches zebra" }));
    ok(&mut w, &mut other, "read_context", json!({ "id": read_ref, "verdict": "useful" }));
    ok(&mut w, &mut other, "read_context", json!({ "id": first, "verbose": true }));
    ok(&mut w, &mut other, "read_context", json!({ "id": first, "token_budget": 120 }));
    ok(&mut w, &mut other, "read_context", json!({ "id": first, "history": true }));
    ok(&mut w, &mut other, "read_context", json!({ "id": first, "anchor_offset": 0 }));
    ok(&mut w, &mut other, "list_context", json!({}));
    ok(&mut w, &mut other, "list_context", json!({ "unknowns": true }));
    ok(&mut w, &mut other, "list_context", json!({ "candidates": true }));

    // 直す・撤回・戻す・見え方。
    let corrected = ok(&mut w, &mut s, "correct_context", json!({ "id": first, "reason": "typo", "content": "Login uses a session cookie (SameSite=Lax)." }));
    let new_first = corrected.split("id=`").nth(1).unwrap().split('`').next().unwrap().to_string();
    ok(&mut w, &mut s, "read_context", json!({ "id": first }));
    ok(&mut w, &mut s, "retract_context", json!({ "id": pinned, "reason": "wrong day" }));
    ok(&mut w, &mut s, "retract_context", json!({ "id": pinned, "reason": "it was right", "restore": true }));
    ok(&mut w, &mut s, "set_visibility", json!({ "id": new_first, "visibility": "cold", "reason": "old" }));

    // 共有の値。
    ok(&mut w, &mut s, "shared_state", json!({ "key": "build", "value": { "ok": true } }));
    ok(&mut w, &mut s, "shared_state", json!({ "key": "build" }));
    ok(&mut w, &mut s, "shared_state", json!({}));

    // 下ろす：作業目標と、全体目標の候補（p1）。
    ok(&mut w, &mut s, "close_goal", json!({ "id": "p1", "reason": "the user did not say it" }));
    ok(&mut w, &mut s, "close_goal", json!({ "id": gid, "state": "done" }));
    ok(&mut w, &mut s, "show_board", json!({}));

    // 無いidの読取りは、v3と同じく失敗ではなく「無い」と返す。
    ok(&mut w, &mut s, "read_context", json!({ "id": "zzzzzzzzzz" }));

    // 失敗の応答も英語。
    for (tool, args) in [
        ("write_context", json!({})),
        ("read_context", json!({ "id": first, "start": 1, "around": 2 })),
        ("search_context", json!({ "query": 3 })),
        ("post_goal", json!({ "title": "x", "parent": "g999" })),
        ("close_goal", json!({ "id": "g999" })),
        ("close_goal", json!({ "id": gid, "state": "merged" })),
        ("correct_context", json!({ "id": "zzzzzzzzzz", "reason": "r", "content": "c" })),
        ("set_visibility", json!({ "id": first, "visibility": "loud", "reason": "r" })),
        ("write_context", json!({ "content": "x", "kind": "hypothesis" })),
        ("write_context", json!({ "content": "x", "ttl_days": -1 })),
        ("shared_state", json!({ "value": 1 })),
        ("no_such_tool", json!({})),
    ] {
        let (ok, _) = run(&mut w, &mut s, tool, args.clone());
        assert!(!ok, "{tool} {args} は失敗するはず");
    }
    set_thread(None);
}

#[test]
fn japanese_is_still_the_default() {
    set_thread(None);
    if std::env::var("ANT_MEMORY_LANG").is_ok() {
        return; // 試験を英語の設定で回したとき
    }
    assert!(am_tools::tools::instructions().contains("仕事部屋"));
}
