//! V6：長く使った部屋で、板と札が「今」を指すようにする（2026-12-14、実利用の部屋の実利用から）。
//!
//! - 全体目標が幾つもある部屋で、最初に掲げた物ではなく、配下が最近動いた物から並べる。
//! - 照合できなかった候補を重ねて作らない。同じ発言で掲げたら片付く。要らなくなった候補は理由を残して片付けられる。
//! - 書いた記録を札に結んだら、そのことと下ろす入口を返す。
//! - みんなが触るファイルが共通なだけの記録を「後の記録」にしない。
use std::thread::sleep;
use std::time::Duration;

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

fn fails(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(r.is_error, "{name} は失敗するはず: {}", r.text);
    r.text
}

fn saved_id(text: &str) -> String {
    text.split('`').nth(1).unwrap().to_string()
}

fn workspace(dir: &std::path::Path) -> Workspace {
    let root = dir.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::create(&dir.join("v4.db"), "t").unwrap();
    Workspace::new("project", Some(root), store, None, None, "t").unwrap()
}

/// 会話ログの照合を使う部屋：根（root）を持たない。発言の cwd（"ws"）で照合する（boundaries.rs と同じ形）。
fn talk_room(dir: &std::path::Path) -> Workspace {
    let store = Store::create(&dir.join("v4.db"), "t").unwrap();
    Workspace::new("project", None, store, None, None, "t").unwrap()
}

/// 会話ログ（Claude Codeの形）を一時のホームに置く。このファイルの試験は全部同じホームを使う（環境変数はプロセスで1つ）。
fn home_with_log() -> std::path::PathBuf {
    static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let home = tempfile::tempdir().unwrap().keep();
        let proj = home.join(".claude/projects/ws");
        std::fs::create_dir_all(&proj).unwrap();
        let line = |t: &str| json!({ "type": "user", "sessionId": "S6", "cwd": "ws", "message": { "role": "user", "content": t } }).to_string();
        std::fs::write(
            proj.join("S6.jsonl"),
            [line("古い全体目標をまず作りたい"), line("二つめの全体目標も作りたい"), line("展示の準備を最優先で進めたい"), line("三つの全体目標の最後を作りたい")].join("\n"),
        )
        .unwrap();
        std::env::set_var("USERPROFILE", &home);
        std::env::set_var("HOME", &home);
        home
    })
    .clone()
}

fn author_session() -> Session {
    home_with_log();
    let mut s = Session::new("c-claude", "claude-code", "t");
    s.conversation = Some(("claude-code".into(), "S6".into()));
    s.cwd = Some("ws".into());
    s
}

#[test]
fn board_lists_overall_goals_by_recent_activity() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = talk_room(dir.path());
    let mut s = author_session();
    for (title, quote) in [("古い目標", "古い全体目標をまず作りたい"), ("二つめ", "二つめの全体目標も作りたい"), ("展示", "展示の準備を最優先で進めたい")] {
        let p = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": title, "quote": quote, "parent": "none" }));
        assert!(p.contains("札を掲げた"), "{p}");
        sleep(Duration::from_millis(5));
    }
    // 一番古い g1 の下で作業が動いた。
    run(&mut w, &mut s, "post_goal", json!({ "title": "古い目標の続き", "parent": "g1" }));
    sleep(Duration::from_millis(5));
    run(&mut w, &mut s, "write_context", json!({ "content": "古い目標の続きを進めた。" }));

    let board = run(&mut w, &mut s, "show_board", json!({}));
    let head = board.split("全体目標（配下が最近動いた順。掲示3件）:\n").nth(1).unwrap_or_else(|| panic!("{board}"));
    let lines: Vec<&str> = head.lines().take(3).collect();
    assert!(lines[0].starts_with("- g1 古い目標（最後の動き"), "{board}");
    assert!(lines[1].starts_with("- g3 展示（最後の動き"), "{board}");
    assert!(lines[2].starts_with("- g2 二つめ（最後の動き"), "{board}");

    // 入室時の短い板は2件と残りの数。
    let entry = am_tools::board::render(&w, None, am_tools::board::ENTRY_CHARS).unwrap();
    assert!(entry.contains("- g3 展示") && entry.contains("- ほか1件（show_goals）") && !entry.contains("- g2 二つめ"), "{entry}");

    // 検索の末尾の見出しも、最近動いた全体目標と残りの数。
    let found = run(&mut w, &mut s, "search_context", json!({ "query": "古い目標の続き", "search_mode": "bm25" }));
    assert!(found.contains("全体: g1 古い目標 ほか2件"), "{found}");

    // 札の一覧も、最近動いた最上位の札から。
    let goals = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(goals.starts_with("- g1 古い目標（全体）"), "{goals}");
}

#[test]
fn proposals_are_not_duplicated_and_can_be_settled() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = talk_room(dir.path());
    let mut s = author_session();

    // 引用の無い全体目標を同じ名前で2回 → 候補は1つ。
    let a = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "引用の無い目標" }));
    assert!(a.contains("候補（未確認）p1"), "{a}");
    let b = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "引用の無い目標" }));
    assert!(b.contains("p1 が既にある") && !b.contains("p2"), "{b}");

    // 会話ログに無い引用を2回 → 候補は1つ。
    let a = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "見つからない", "quote": "この発言は会話ログに無い" }));
    assert!(a.contains("候補（未確認）p2"), "{a}");
    let b = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "見つからない2", "quote": "この発言は会話ログに無い" }));
    assert!(b.contains("p2 が既にある"), "{b}");

    // 長く引いて照合できず、短く引き直して掲げた → 長い方の候補が片付く（p7 と g260 の型）。
    let long = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "展示", "quote": "展示の準備を最優先で進めたい。全部そろえるよ" }));
    assert!(long.contains("候補（未確認）p3"), "{long}");
    let posted = run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "展示の準備", "quote": "展示の準備を最優先で進めたい", "parent": "none" }));
    assert!(posted.contains("札を掲げた: g1") && posted.contains("同じ発言の候補 p3 を片付けた"), "{posted}");

    // 終わりを言った発言の無い「下ろす候補」も、重ねて作らない。何の候補かは札の名前と理由で読める。
    let c1 = run(&mut w, &mut s, "close_goal", json!({ "id": "g1" }));
    assert!(c1.contains("「下ろす候補」p4"), "{c1}");
    let c2 = run(&mut w, &mut s, "close_goal", json!({ "id": "g1" }));
    assert!(c2.contains("p4 が既にある"), "{c2}");
    let list = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(list.contains("- 下ろす候補（未確認）: p4 g1 展示の準備（claude-code） ← 引用なし（終わりを言ったユーザー発言の引用（quote）が無い"), "{list}");
    assert!(!list.contains("p3") && !list.contains("引用「」"), "{list}");
    assert!(list.contains("close_goal(id=\"p…\", reason=…)"), "{list}");

    // 要らなくなった候補を理由つきで片付ける。行は残り、一覧から消える。
    let done = run(&mut w, &mut s, "close_goal", json!({ "id": "p1", "reason": "引用の無い試しだった" }));
    assert!(done.contains("候補 p1 を片付けた（引用の無い試しだった）"), "{done}");
    let list = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(!list.contains("p1 "), "{list}");
    let again = fails(&mut w, &mut s, "close_goal", json!({ "id": "p1" }));
    assert!(again.contains("片付ける候補が無い"), "{again}");
    let kept: i64 = w.conn().query_row("SELECT count(*) FROM goal_proposals WHERE id='p1' AND resolved_seq IS NOT NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 1);
    let why: String = w
        .conn()
        .query_row("SELECT json_extract(payload_json,'$.reason') FROM events WHERE kind='goal_proposal_resolved' AND subject='p1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(why, "引用の無い試しだった");
}

#[test]
fn write_reply_names_the_card_it_was_linked_to() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let mut s = Session::new("c-codex", "codex", "t");
    let plain = run(&mut w, &mut s, "write_context", json!({ "content": "札の外のメモ。" }));
    assert!(!plain.contains("報告として結んだ"), "{plain}");
    run(&mut w, &mut s, "post_goal", json!({ "title": "トレーラーを撮る" }));
    let linked = run(&mut w, &mut s, "write_context", json!({ "content": "5秒を二つの方法で撮って比べた。" }));
    assert!(linked.contains("札 g1 の報告として結んだ") && linked.contains("close_goal(id=\"g1\")"), "{linked}");
    run(&mut w, &mut s, "close_goal", json!({ "id": "g1" }));
    let after = run(&mut w, &mut s, "write_context", json!({ "content": "下ろした後のメモ。" }));
    assert!(!after.contains("報告として結んだ"), "{after}");
}

#[test]
fn later_records_ignore_files_that_almost_every_record_touches() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let root = dir.path().join("project");
    std::fs::write(root.join("hub.json"), "{}").unwrap();
    std::fs::write(root.join("spec.md"), "# spec\n").unwrap();
    for i in 0..=110 {
        std::fs::write(root.join(format!("f{i}.md")), "x").unwrap();
    }
    let mut s = Session::new("c-codex", "codex", "t");
    let old = saved_id(&run(&mut w, &mut s, "write_context", json!({ "content": "撮り方を決める実験の計画。", "anchors": ["spec.md", "hub.json"] })));
    // 部屋のほとんどの作業が触るファイル（hub.json）と、ふつうのファイル。
    for i in 0..110 {
        let mut anchors = vec![format!("f{i}.md"), format!("f{}.md", i + 1)];
        if i < 20 {
            anchors.push("hub.json".into());
        }
        run(&mut w, &mut s, "write_context", json!({ "content": format!("別の作業 {i}。"), "anchors": anchors }));
    }
    let hub_only = saved_id(&run(&mut w, &mut s, "write_context", json!({ "content": "関係の無い新しいゲームの記録。", "anchors": ["hub.json"] })));
    let related = saved_id(&run(&mut w, &mut s, "write_context", json!({ "content": "撮り方を決めた。", "anchors": ["spec.md"] })));

    assert_eq!(am_store::query::hub_cut(w.conn()).unwrap(), Some(2));
    let read = run(&mut w, &mut s, "read_context", json!({ "id": old }));
    assert!(read.contains(&related) && !read.contains(&hub_only), "{read}");
    // 切れ目を使わなければ、前と同じく全部出る（切れ目の効き目の確かめ）。
    let (all, _) = am_store::query::later_on_same_files(w.conn(), &old, 50, None).unwrap();
    assert!(all.iter().any(|r| r.id == hub_only));
}

#[test]
fn small_rooms_keep_every_file_as_a_clue() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let mut s = Session::new("c-codex", "codex", "t");
    run(&mut w, &mut s, "write_context", json!({ "content": "一件だけ。", "anchors": ["a.md"] }));
    assert_eq!(am_store::query::hub_cut(w.conn()).unwrap(), None);
}

#[test]
fn a_card_posted_without_a_parent_can_be_moved_under_an_overall_goal() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = talk_room(dir.path());
    let mut s = author_session();
    run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "展示", "quote": "展示の準備を最優先で進めたい", "parent": "none" }));
    run(&mut w, &mut s, "show_goals", json!({ "id": "none", "enter": true }));
    // 作業先なしで掲げた作業の札は親なし。そう返し、後から親を付ける入口と最近動いた全体目標を出す。
    let posted = run(&mut w, &mut s, "post_goal", json!({ "title": "ポスター", "note": "A2を二枚" }));
    assert!(posted.contains("親なし") && posted.contains("post_goal(id=\"g2\", parent=…)") && posted.contains("g1 展示"), "{posted}");
    let child = run(&mut w, &mut s, "post_goal", json!({ "title": "ポスターの文字", "parent": "g2" }));
    assert!(child.contains("親: g2") && !child.contains("親なし"), "{child}");

    let moved = run(&mut w, &mut s, "post_goal", json!({ "id": "g2", "parent": "g1" }));
    assert!(moved.contains("親: g1"), "{moved}");
    let tree = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(tree.contains("- g1 展示（全体）") && tree.contains("  - g2 ポスター") && tree.contains("    - g3 ポスターの文字"), "{tree}");
    // 自分の下へは移せない。全体目標は親を持てない。
    let cycle = fails(&mut w, &mut s, "post_goal", json!({ "id": "g2", "parent": "g3" }));
    assert!(cycle.contains("自分の下の札"), "{cycle}");
    let top = fails(&mut w, &mut s, "post_goal", json!({ "id": "g1", "parent": "g2" }));
    assert!(top.contains("全体目標は親を持てない"), "{top}");
    // 移した後の報告は、全体目標の動きとして板に出る。
    run(&mut w, &mut s, "show_goals", json!({ "id": "g2", "enter": true }));
    let wrote = run(&mut w, &mut s, "write_context", json!({ "content": "ポスターの一枚目を組んだ。" }));
    assert!(wrote.contains("札 g2 の報告として結んだ"), "{wrote}");
    let moves = am_tools::goals::last_moves(&w).unwrap();
    let t = am_tools::goals::Tree::load(&w).unwrap();
    assert_eq!(t.subtree_last("g1", &moves), moves["g2"]);
}

/// V5の間に残った候補（同じ引用の二重・もう掲げた全体目標の長い引用）は、一覧で手がかりを添える。片付けは close_goal(id=pN)。
#[test]
fn leftover_proposals_from_v5_are_marked_for_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = talk_room(dir.path());
    let mut s = author_session();
    run(&mut w, &mut s, "post_goal", json!({ "kind": "overall", "title": "展示の準備", "quote": "展示の準備を最優先で進めたい", "parent": "none" }));
    // V5が残した形を、命令で直接作る（V6の post_goal はもう重ねて作らない）。
    let cx = s.apply_ctx();
    for (id, quote) in [("p1", "展示の準備を最優先で進めたい。全部そろえるよ"), ("p2", "この発言は会話ログに無い"), ("p3", "この発言は会話ログに無い")] {
        let p = am_domain::Proposal {
            id: id.into(),
            action: "post".into(),
            goal_id: None,
            parent: None,
            title: Some(format!("候補{id}")),
            quote: quote.into(),
            reason: Some("この引用を含むユーザー発言が会話ログに見つからない".into()),
        };
        let _r = w.apply(&cx, am_domain::Command::ProposeGoal(p)).unwrap();
        sleep(Duration::from_millis(5));
    }
    let list = run(&mut w, &mut s, "show_goals", json!({}));
    assert!(list.contains("p1 候補p1（claude-code）") && list.contains("〔引用の重なる全体目標 g1 が掲示中〕"), "{list}");
    assert!(list.contains("p3 候補p3（claude-code） ← 引用「この発言は会話ログに無い」 〔p2と同じ引用〕"), "{list}");
    assert!(!list.contains("p2 候補p2（claude-code） ← 引用「この発言は会話ログに無い」 〔"), "前の方には付けない: {list}");
}

/// 後の記録の「共通」は名前でなくパスで、共通の取手が2つあれば2つとも出す（「README.md」だけではどれか分からなかった）。
#[test]
fn later_records_name_the_shared_files_by_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("docs/動画")).unwrap();
    std::fs::write(root.join("docs/README.md"), "# docs\n").unwrap();
    std::fs::write(root.join("docs/動画/README.md"), "# 動画\n").unwrap();
    let mut s = Session::new("c-codex", "codex", "t");
    let old = saved_id(&run(&mut w, &mut s, "write_context", json!({ "content": "紹介動画を始めた。", "anchors": ["docs/README.md", "docs/動画/README.md"] })));
    let both = saved_id(&run(&mut w, &mut s, "write_context", json!({ "content": "ポスターに紹介動画の場面を使う。", "anchors": ["docs/README.md", "docs/動画/README.md"] })));
    let read = run(&mut w, &mut s, "read_context", json!({ "id": old }));
    assert!(read.contains(&format!("`{both}`")) && read.contains("（共通: docs/動画/README.md・docs/README.md）"), "{read}");
}

/// 接続時の案内に板を出した Claude Code の接続では、入ってすぐの show_board が同じ行を畳む。
/// 案内を会話に入れるか確かめていない client と、full=true では畳まない。
#[test]
fn show_board_folds_what_the_entry_instructions_already_showed() {
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let mut poster = Session::new("c-poster", "codex", "t");
    run(&mut w, &mut poster, "post_goal", json!({ "title": "ポスターを作る", "parent": "none" }));
    run(&mut w, &mut poster, "post_goal", json!({ "title": "動画を撮る", "parent": "none" }));
    let pin = saved_id(&run(&mut w, &mut poster, "write_context", json!({ "content": "展示の日程を直した。", "pin": true })));
    let w = Arc::new(Mutex::new(w));
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}).to_string();
    let board_call = |args: Value| json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"show_board","arguments":args}}).to_string();
    let text = |raw: String| -> String {
        let v: Value = serde_json::from_str(&raw).unwrap();
        v["result"]["content"][0]["text"].as_str().unwrap().to_string()
    };

    let mut claude = am_tools::mcp::Conn { ws: w.clone(), session: Session::new("c-claude", "claude-code", "t") };
    let entry: Value = serde_json::from_str(&claude.handle_line(&init).unwrap()).unwrap();
    let entry = entry["result"]["instructions"].as_str().unwrap().to_string();
    assert!(entry.contains("ポスターを作る（codex・掲示"), "{entry}");
    let folded = text(claude.handle_line(&board_call(json!({}))).unwrap());
    // 札と貼り紙は id だけ残して畳む。
    assert!(folded.contains("作業中の札（今も実行中とは限らない）: 接続時の案内と同じ2件（g2・g1）"), "{folded}");
    assert!(folded.contains(&format!("貼り紙: 接続時の案内と同じ1件（{pin}）")), "{folded}");
    assert!(!folded.contains("ポスターを作る（codex・掲示"), "{folded}");
    assert!(folded.contains("show_board(full=true)"), "{folded}");
    let full = text(claude.handle_line(&board_call(json!({ "full": true }))).unwrap());
    assert!(full.contains("ポスターを作る（codex・掲示") && !full.contains("接続時の案内と同じ"), "{full}");
    assert!(!full.contains("未対応の引数"), "{full}");

    // 案内を会話に入れるか確かめていない client では畳まない。
    let mut other = am_tools::mcp::Conn { ws: w.clone(), session: Session::new("c-agy", "antigravity", "t") };
    let _init = other.handle_line(&init).unwrap();
    let plain = text(other.handle_line(&board_call(json!({}))).unwrap());
    assert!(plain.contains("ポスターを作る（codex・掲示") && !plain.contains("接続時の案内と同じ"), "{plain}");

    // 案内の後に札が増えたら、増えた札は畳まずに出る。
    run(&mut w.lock().unwrap(), &mut poster, "post_goal", json!({ "title": "曲を作る", "parent": "none" }));
    let later = text(claude.handle_line(&board_call(json!({}))).unwrap());
    assert!(later.contains("曲を作る（codex・掲示") && later.contains("接続時の案内と同じ2件（g2・g1）。ほかに:"), "{later}");
}

/// C2（会話と文脈世代が分かる）では、同じ世代の検索に同じ末尾を繰り返さない。世代が変わるか、行が変われば出す。
#[test]
fn search_footer_is_not_repeated_in_one_conversation_generation() {
    use am_domain::{ApplyCtx, Command};
    let dir = tempfile::tempdir().unwrap();
    let mut w = workspace(dir.path());
    let mut s = Session::new("c-claude", "claude-code", "t");
    run(&mut w, &mut s, "post_goal", json!({ "title": "展示の準備", "parent": "none" }));
    run(&mut w, &mut s, "write_context", json!({ "content": "紹介動画を撮り始めた。" }));
    s.conversation = Some(("claude-code".into(), "S".into()));
    let bump = |w: &mut Workspace, bump: bool| {
        let _a = w
            .apply(
                &ApplyCtx::default(),
                Command::BumpConversation { conversation_id: "claude-code:S".into(), client: "claude-code".into(), session: "S".into(), source: "hook".into(), bump },
            )
            .unwrap();
    };
    bump(&mut w, false);
    let q = json!({ "query": "紹介動画", "search_mode": "bm25" });
    let first = run(&mut w, &mut s, "search_context", q.clone());
    assert!(first.contains("全体: "), "{first}");
    let second = run(&mut w, &mut s, "search_context", json!({ "query": "撮り始めた", "search_mode": "bm25" }));
    assert!(!second.contains("全体: "), "{second}");
    // 作業先が変われば行が変わるので出す。
    run(&mut w, &mut s, "post_goal", json!({ "title": "動画を撮る", "parent": "none" }));
    let third = run(&mut w, &mut s, "search_context", q.clone());
    assert!(third.contains("自分の作業先: g2 動画を撮る"), "{third}");
    // 圧縮・clear で世代が変わればまた出す。
    bump(&mut w, true);
    let after = run(&mut w, &mut s, "search_context", q.clone());
    assert!(after.contains("全体: "), "{after}");
    // 会話の分からない接続（C0）は毎回出す。
    let mut c0 = Session::new("c-c0", "claude-code", "t");
    for _ in 0..2 {
        assert!(run(&mut w, &mut c0, "search_context", q.clone()).contains("全体: "));
    }
}
