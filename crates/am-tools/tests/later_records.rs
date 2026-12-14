//! 古い判断を今のものとして読まない。
//! 同じ現物（ファイル）を取手に持つ後の記録を、検索結果とread_contextに事実として添える。
//! 内容が続きか置き換えかは推定しない。明示的に結んだ記録・撤回した記録は数えない。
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

struct Fixture {
    _dir: tempfile::TempDir,
    w: Workspace,
    codex: Session,
    claude: Session,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/設計.md"), "# 設計\n").unwrap();
    std::fs::write(root.join("docs/別件.md"), "# 別件\n").unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("project", Some(root), store, None, None, "t").unwrap();
    let codex = Session::new("c-codex", "codex", "t");
    let mut claude = Session::new("c-claude", "claude-code", "t");
    claude.conversation = Some(("claude-code".into(), "S1".into()));
    Fixture { _dir: dir, w, codex, claude }
}

#[test]
fn later_record_on_the_same_file_is_shown_to_other_agents() {
    let mut f = fixture();
    let old = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content": "棚は木構造で持つと決めた。", "anchors": ["docs/設計.md"]})));
    let unrelated = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content": "棚の色を決めた。", "anchors": ["docs/別件.md"]})));
    // 別のAgentが、同じ文書について後から判断を変えた。古い記録とは結んでいない。
    let new = saved_id(&run(
        &mut f.w,
        &mut f.claude,
        "write_context",
        json!({"content": "ちゃぶ台返し：木構造をやめ、点と繋がりだけにした。", "anchors": ["docs/設計.md"]}),
    ));

    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "棚は木構造", "search_mode": "bm25"}));
    let block = found.split("\n---\n").find(|b| b.contains(&format!("`{old}@"))).unwrap_or_else(|| panic!("{found}"));
    // 検索では見出しの短い印だけ。誰のどんな記録かは read_context が出す。
    let heading = block.lines().find(|line| line.starts_with("### ")).unwrap_or_else(|| panic!("{block}"));
    assert!(heading.contains(&format!("〔同じ現物に後の記録:`{new}`〕")), "{block}");
    // 新しい記録自身や、別のファイルだけの記録には付かない。
    for id in [&new, &unrelated] {
        if let Some(b) = found.split("\n---\n").find(|b| b.contains(&format!("`{id}@"))) {
            assert!(!b.contains("後の記録"), "{b}");
        }
    }

    let read = run(&mut f.w, &mut f.codex, "read_context", json!({"id": old}));
    assert!(read.contains("**後の記録（同じ現物を取手に持つ・新しい順。続きか置換かは未判定）:**"), "{read}");
    assert!(read.contains(&format!("`{new}`")) && read.contains("（共通: docs/設計.md）"), "{read}");
    // 本文（Raw）は変えない。
    assert!(read.contains("棚は木構造で持つと決めた。"), "{read}");
}

#[test]
fn explicitly_linked_and_retracted_records_are_not_counted_as_later() {
    let mut f = fixture();
    let old = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content": "棚は木構造で持つ。", "anchors": ["docs/設計.md"]})));
    // parent_idで明示した再観測は、既に「再観測」として出るので後の記録には重ねない。
    let follow = saved_id(&run(
        &mut f.w,
        &mut f.claude,
        "write_context",
        json!({"content": "木構造の一部を直した。", "anchors": ["docs/設計.md"], "parent_id": old}),
    ));
    let wrong = saved_id(&run(&mut f.w, &mut f.claude, "write_context", json!({"content": "誤った記録。", "anchors": ["docs/設計.md"]})));
    run(&mut f.w, &mut f.claude, "retract_context", json!({"id": wrong, "reason": "誤記録"}));

    let read = run(&mut f.w, &mut f.codex, "read_context", json!({"id": old}));
    assert!(read.contains(&format!("`{follow}`")), "再観測としては出る: {read}");
    assert!(!read.contains("後の記録"), "{read}");

    // 結ばれていない後の記録が出来たら、それだけを数える。
    let later = saved_id(&run(&mut f.w, &mut f.claude, "write_context", json!({"content": "点と繋がりに変えた。", "anchors": ["docs/設計.md"]})));
    let read = run(&mut f.w, &mut f.codex, "read_context", json!({"id": old}));
    let section = read.split("**後の記録").nth(1).unwrap_or_else(|| panic!("{read}"));
    assert!(section.contains(&format!("`{later}`")) && !section.contains(&wrong) && !section.contains("ほか"), "{read}");
}
