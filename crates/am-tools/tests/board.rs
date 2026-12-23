//! 仕事部屋の今（V5）。入室したAgentに、資料やコードからは見えないもの
//! ——全体目標、皆が掲げている作業、貼り紙、誰かのメモ、出入り——が見える。
use std::sync::{Arc, Mutex};

use am_store::Store;
use am_tools::{
    ctx::{Session, Workspace},
    mcp::Conn,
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

fn workspace() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("project", Some(root), store, None, None, "t").unwrap();
    (dir, w)
}

#[test]
fn empty_room_says_what_is_missing_without_inventing_it() {
    let (_d, mut w) = workspace();
    let mut s = Session::new("c1", "codex", "t");
    let board = run(&mut w, &mut s, "show_board", json!({}));
    assert!(board.contains("仕事部屋「project」の今"), "{board}");
    // 無いものは無いと出す。使い方の説明は板にくり返さない（指示とtoolの説明にある）。
    assert!(board.contains("全体目標: 未設定\n"), "{board}");
    assert!(board.contains("作業中の札: なし\n"), "{board}");
    assert!(!board.contains("post_goal"), "{board}");
    assert!(board.contains("最近のメモ: まだ無い"), "{board}");
    assert!(!board.contains("貼り紙"), "{board}");
}

#[test]
fn another_agent_sees_cards_pins_and_notes_on_entering() {
    let (_d, mut w) = workspace();
    let mut claude = Session::new("c-claude", "claude-code", "t");
    run(&mut w, &mut claude, "post_goal", json!({"title": "検索を直す", "note": "古い記録が先に出る"}));
    let note = saved_id(&run(&mut w, &mut claude, "write_context", json!({"topic": "検索の順位を調べた", "content": "原因は取手の重み。"})));
    let pin = run(&mut w, &mut claude, "write_context", json!({"content": "いま target を消した。次のビルドは時間がかかる。", "pin": true}));
    assert!(pin.contains("ホワイトボードに貼った"), "{pin}");
    let pin = saved_id(&pin);

    // 別のAgentが接続する。使い方の案内と一緒に、部屋の今が届く。
    let w = Arc::new(Mutex::new(w));
    let mut reader = Conn { ws: w.clone(), session: Session::new("c-reader", "claude-code", "t") };
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}).to_string();
    let init: Value = serde_json::from_str(&reader.handle_line(&initialize).unwrap()).unwrap();
    let entry = init["result"]["instructions"].as_str().unwrap();
    assert!(entry.starts_with("ANTmemory:"), "{entry}");
    assert!(entry.contains("g1 検索を直す（claude-code・掲示"), "{entry}");
    assert!(entry.contains("報告 ") || entry.contains("報告なし"), "{entry}");
    assert!(entry.contains("貼り紙") && entry.contains("いま target を消した") && entry.contains(&pin), "{entry}");
    assert!(entry.contains("検索の順位を調べた") && entry.contains(&note), "{entry}");
    assert!(entry.contains("出入り") && entry.contains("claude-code"), "{entry}");
    // 進行中かは判定しない。掲げた側が最後に動いた時刻を添える。
    assert!(entry.contains("claude-codeの最後の動き"), "{entry}");
    let mut codex = Conn { ws: w.clone(), session: Session::new("c-codex", "codex", "t") };
    let codex_init: Value = serde_json::from_str(&codex.handle_line(&initialize).unwrap()).unwrap();
    assert!(!codex_init["result"]["instructions"].as_str().unwrap().contains("仕事部屋「project」の今"));
    let board = codex.handle_line(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"show_board","arguments":{}}}).to_string()).unwrap();
    assert!(board.contains(&pin) && board.contains(&note), "{board}");
    // 案内に板がなく、show_board も呼ばずに探し始めたclientにも、検索の末尾で部屋の見出しと入口が届く。
    let mut codex = Conn { ws: w.clone(), session: Session::new("c-codex2", "codex", "t") };
    let found = codex.handle_line(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_context","arguments":{"query":"検索の順位","search_mode":"bm25"}}}).to_string()).unwrap();
    assert!(found.contains("貼り紙1件・部屋の今は show_board"), "{found}");
    // 貼り紙は最近のメモに重ねない。
    let notes = entry.split("最近のメモ").nth(1).unwrap_or_else(|| panic!("{entry}"));
    assert!(!notes.contains(&pin), "{entry}");
    assert_eq!(init["result"]["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));

    // 貼り紙を書き直しても貼られたまま。外すと消える。
    let mut w = w.lock().unwrap();
    let fixed = run(&mut w, &mut claude, "correct_context", json!({"id": pin, "content": "target を消した。ビルドは終わった。", "reason": "状況が変わった"}));
    let fixed = fixed.split('`').filter(|x| x.len() == 10 && x.chars().all(|c| c.is_ascii_hexdigit())).find(|x| *x != pin).unwrap().to_string();
    // 自分の作業先の印は、会話の分かる接続で出る（分からない接続の show_board は入室として扱い、作業先を外す。V7）。
    claude.conversation = Some(("claude-code".into(), "c".into()));
    let board = run(&mut w, &mut claude, "show_board", json!({}));
    assert!(board.contains("ビルドは終わった") && !board.contains("次のビルドは時間がかかる"), "{board}");
    assert!(board.contains("◀自分の作業先"), "{board}");
    run(&mut w, &mut claude, "set_visibility", json!({"id": fixed, "visibility": "warm", "reason": "連絡は済んだ"}));
    let board = run(&mut w, &mut claude, "show_board", json!({}));
    assert!(!board.contains("貼り紙"), "{board}");
}

#[test]
fn entry_board_stays_within_its_size_and_keeps_goals_first() {
    let (_d, mut w) = workspace();
    let mut s = Session::new("c1", "antigravity", "t");
    for i in 0..12 {
        run(&mut w, &mut s, "post_goal", json!({"title": format!("作業その{i}"), "parent": "none"}));
        run(&mut w, &mut s, "write_context", json!({"topic": format!("長い題名の報告その{i}：{}", "あ".repeat(60)), "content": "本文", "pin": i % 2 == 0}));
    }
    let entry = am_tools::board::render(&w, None, am_tools::board::ENTRY_CHARS).unwrap();
    assert!(entry.chars().count() <= am_tools::board::ENTRY_CHARS + 20, "{}", entry.chars().count());
    assert!(entry.contains("作業中の札") && entry.contains("ほか6件（show_goals）"), "{entry}");
    assert!(entry.contains("（続きは show_board）"), "{entry}");
    let small = run(&mut w, &mut s, "show_board", json!({"token_budget": 150}));
    assert!(small.contains("全体目標"), "{small}");
}

#[test]
fn work_card_is_restored_for_the_same_conversation_after_reconnect() {
    let (_d, mut w) = workspace();
    let mut first = Session::new("c1", "claude-code", "t");
    first.conversation = Some(("claude-code".into(), "S1".into()));
    run(&mut w, &mut first, "post_goal", json!({"title": "板を作る"}));
    assert_eq!(first.focus.as_deref(), Some("g1"));

    // daemonの入替え・再接続：同じ会話の新しい接続。札を掲げたつもりの報告が、札に結ばれる。
    let mut again = Session::new("c2", "claude-code", "t");
    again.conversation = Some(("claude-code".into(), "S1".into()));
    let saved = saved_id(&run(&mut w, &mut again, "write_context", json!({"content": "板の下書きができた。"})));
    assert_eq!(again.focus.as_deref(), Some("g1"));
    let linked: i64 = w.conn().query_row("SELECT count(*) FROM goal_links WHERE goal_id='g1' AND memory_id=?1", [&saved], |r| r.get(0)).unwrap();
    assert_eq!(linked, 1);

    // 自分で外した後は戻さない。別の会話・会話の分からないclientにも付けない。
    run(&mut w, &mut again, "show_goals", json!({"id": "none"}));
    run(&mut w, &mut again, "write_context", json!({"content": "札と関係の無い記録。"}));
    assert!(again.focus.is_none());
    let mut other = Session::new("c3", "claude-code", "t");
    other.conversation = Some(("claude-code".into(), "S2".into()));
    run(&mut w, &mut other, "show_board", json!({}));
    assert!(other.focus.is_none());
    let mut anonymous = Session::new("c4", "codex", "t");
    run(&mut w, &mut anonymous, "show_board", json!({}));
    assert!(anonymous.focus.is_none());
}

#[test]
fn old_pins_leave_the_board_by_themselves_and_cards_point_to_the_last_report() {
    let (_d, mut w) = workspace();
    let mut s = Session::new("c1", "antigravity", "t");
    // 貼ったAgentは会話が終わると外しに戻れない。貼り紙は日数で板から下がる（記録は残る）。
    let old = saved_id(&run(&mut w, &mut s, "write_context", json!({"content": "先週の連絡。", "pin": true})));
    let new = saved_id(&run(&mut w, &mut s, "write_context", json!({"content": "今日の連絡。", "pin": true})));
    w.conn().execute("UPDATE memories SET created_at='2020-01-01T00:00:00.000Z' WHERE id=?1", [&old]).unwrap();
    let board = run(&mut w, &mut s, "show_board", json!({}));
    let pins = board.split("貼り紙").nth(1).and_then(|p| p.split("最近のメモ").next()).unwrap_or_else(|| panic!("{board}"));
    assert!(pins.contains(&new) && !pins.contains(&old), "{board}");
    let still = run(&mut w, &mut s, "read_context", json!({"id": old}));
    assert!(still.contains("先週の連絡。"), "{still}");

    // 札の行から、現在地と次の一歩が書いてある最後の報告へ1回で辿れる。
    run(&mut w, &mut s, "post_goal", json!({"title": "移行の下調べ"}));
    let report = saved_id(&run(&mut w, &mut s, "write_context", json!({"content": "半分調べた。次の一歩: 残りの表を数える。"})));
    let board = run(&mut w, &mut s, "show_board", json!({}));
    assert!(board.contains(&format!("最後の報告 `{report}`")), "{board}");
}

#[test]
fn trouble_in_the_mechanism_itself_is_shown_first() {
    let (_d, mut w) = workspace();
    let mut s = Session::new("c1", "codex", "t");
    let facility = Arc::new(Mutex::new(vec![]));
    w.facility = Some(facility.clone());
    assert!(!run(&mut w, &mut s, "show_board", json!({})).contains("設備の注意"));
    facility.lock().unwrap().push("antmemory のプロセスが260個動いている（daemonへの接続は4件）。".to_string());
    let board = run(&mut w, &mut s, "show_board", json!({"token_budget": 200}));
    let (before, _) = board.split_once("全体目標").unwrap_or_else(|| panic!("{board}"));
    assert!(before.contains("設備の注意") && before.contains("260個"), "{board}");
}
