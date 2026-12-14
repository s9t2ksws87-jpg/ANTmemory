//! 「ファイルが変わったが、誰がなぜ変えたか分からない」から、変更の記録へ戻る。
//! 本文にパスを書いていなくても、取手・記録前に編集したファイル（touched）でそのパスから逆引きできる。
use am_store::Store;
use am_tools::{
    ctx::{Session, Workspace},
    hooks::{self, HookEvent},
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

/// 検索結果の見出しの順（`### ` の行）。
fn headings(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.strip_prefix("### ")).map(|l| l.to_string()).collect()
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    w: Workspace,
    codex: Session,
    claude: Session,
    by_agent: String,
    by_edit: String,
    other: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/engine_core.rs"), "fn step() {}\n").unwrap();
    std::fs::write(root.join("src/core.rs"), "fn core() {}\n").unwrap();
    let store = Store::create(&dir.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("project", Some(root.clone()), store, None, None, "t").unwrap();
    let mut codex = Session::new("c-codex", "codex", "t");
    let mut claude = Session::new("c-claude", "claude-code", "t");
    claude.conversation = Some(("claude-code".into(), "S1".into()));

    // Codexが明示の取手で残した記録。本文にパスは無い。
    let by_agent = saved_id(&run(
        &mut w,
        &mut codex,
        "write_context",
        json!({"content": "減衰係数を0.3に下げた。接地時の振動が収まらなかったため。", "anchors": ["src/engine_core.rs"]}),
    ));
    // 関係の無い記録（別のファイル）。
    let other = saved_id(&run(&mut w, &mut codex, "write_context", json!({"content": "初期化の順序を整理した。", "anchors": ["src/core.rs"]})));
    // Claude Codeがファイルを編集してから残した記録。取手は書いていない（hookの観測で自動で付く）。
    let ev = HookEvent {
        client: "claude-code".into(),
        event: "PostToolUse".into(),
        session_id: "S1".into(),
        cwd: None,
        source: None,
        tool_name: Some("Edit".into()),
        tool_input: json!({"file_path": root.join("src/engine_core.rs").display().to_string()}),
        tool_response: Value::Null,
        error: None,
    };
    hooks::apply(&mut w, &ev, "t").unwrap();
    let by_edit = saved_id(&run(&mut w, &mut claude, "write_context", json!({"content": "接地判定を速度ではなく高さで行うよう変えた。"})));
    Fixture { _dir: dir, root, w, codex, claude, by_agent, by_edit, other }
}

#[test]
fn changed_file_path_leads_to_who_and_why_newest_first() {
    let mut f = fixture();
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "src/engine_core.rs", "search_mode": "bm25"}));
    let order = headings(&found);
    assert_eq!(order.len(), 2, "このファイルの記録だけ: {found}");
    assert!(order[0].starts_with("接地判定を速度ではなく"), "新しい記録（直前の変更の目的）が先頭: {found}");
    assert!(order[1].starts_with("減衰係数を0.3に"), "{found}");
    assert!(!found.contains(&f.other), "別のファイルの記録は出さない: {found}");
    // 誰が・どの経緯で。普段の表示に書き手と一致の理由が出る。
    assert!(found.contains("claude-code") && found.contains("codex"), "{found}");
    assert!(found.contains("**一致:** 記録の前にこのファイルを編集"), "{found}");
    assert!(found.contains("**一致:** 取手"), "{found}");
    assert!(found.contains(&f.by_edit) && found.contains(&f.by_agent));
}

#[test]
fn absolute_paths_file_names_and_sentences_also_find_the_records() {
    let mut f = fixture();
    let absolute = f.root.join("src").join("engine_core.rs").display().to_string();
    for query in [absolute.clone(), absolute.replace('/', "\\"), "engine_core.rs の変更理由".to_string(), "`src/engine_core.rs`を誰が変えた？".to_string()] {
        let found = run(&mut f.w, &mut f.claude, "search_context", json!({"query": query, "search_mode": "bm25"}));
        assert!(found.contains(&f.by_edit) && found.contains(&f.by_agent), "{query}: {found}");
        assert!(!found.contains(&f.other), "{query}: {found}");
    }
    // ファイル名だけの一致は、どのパスの記録かを添える。
    let by_name = run(&mut f.w, &mut f.claude, "search_context", json!({"query": "engine_core.rs の変更理由", "search_mode": "bm25"}));
    assert!(by_name.contains("`src/engine_core.rs`"), "{by_name}");
}

#[test]
fn partial_names_do_not_match_other_files() {
    let mut f = fixture();
    // core.rs は engine_core.rs の一部だが、別のファイル。
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "core.rs", "search_mode": "bm25"}));
    assert!(found.contains(&f.other), "{found}");
    assert!(!found.contains(&f.by_edit) && !found.contains(&f.by_agent), "{found}");
    // ディレクトリだけ・別のディレクトリの同名でないパスでは拾わない。
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "src/engine", "search_mode": "bm25"}));
    assert!(!found.contains(&f.by_edit) && !found.contains(&f.by_agent), "{found}");
}

#[test]
fn retracted_records_follow_the_normal_history_filter() {
    let mut f = fixture();
    run(&mut f.w, &mut f.claude, "retract_context", json!({"id": f.by_edit, "reason": "誤った判断だった"}));
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "src/engine_core.rs", "search_mode": "bm25"}));
    assert!(!found.contains(&f.by_edit) && found.contains(&f.by_agent), "撤回した記録は普段は出さない: {found}");
    let history = run(&mut f.w, &mut f.codex, "search_context", json!({"query": "src/engine_core.rs", "search_mode": "bm25", "include_history": true}));
    assert!(history.contains(&f.by_edit), "{history}");
}

#[test]
fn qualified_path_excludes_another_directory_and_external_same_basename() {
    let mut f = fixture();
    std::fs::create_dir_all(f.root.join("doc")).unwrap();
    std::fs::create_dir_all(f.root.join("other")).unwrap();
    std::fs::write(f.root.join("doc/README.md"), "wanted").unwrap();
    std::fs::write(f.root.join("other/README.md"), "other").unwrap();
    let wanted = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content":"対象の説明を直した", "anchors":["doc/README.md"]})));
    let foreign = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content":"README.md の別プロジェクト手順", "anchors":["other/README.md", "F:/different/README.md"]})));
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query":"doc/README.md", "search_mode":"bm25"}));
    assert!(found.contains(&wanted) && !found.contains(&foreign), "{found}");
    let missing = run(&mut f.w, &mut f.codex, "search_context", json!({"query":"absent/README.md", "search_mode":"bm25"}));
    assert!(!missing.contains(&wanted) && !missing.contains(&foreign), "{missing}");
}

#[test]
fn c0_content_paths_and_reported_commits_are_retrievable_without_claiming_dirty_files() {
    let mut f = fixture();
    let git = |args: &[&str]| {
        let output = am_anchor::proc::silent("git").arg("-C").arg(&f.root).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "fixture"]);
    git(&["config", "user.email", "fixture@example.invalid"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "initial"]);
    std::fs::write(f.root.join("src/engine_core.rs"), "fn step() { /* changed */ }\n").unwrap();
    git(&["add", "src/engine_core.rs"]);
    git(&["commit", "-qm", "fix engine"]);
    let sha = git(&["rev-parse", "HEAD"]);
    // これは別Agentの作業かもしれない。dirtyというだけで現在の報告へ結び付けない。
    std::fs::write(f.root.join("src/core.rs"), "dirty unrelated file").unwrap();
    let report = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content":format!("新しい修正をcommit {sha} に記録した。")})));
    let found = run(&mut f.w, &mut f.codex, "search_context", json!({"query":"src/engine_core.rs", "search_mode":"bm25"}));
    assert!(found.contains(&report) && headings(&found)[0].starts_with("新しい修正"), "{found}");
    assert!(found.contains("本文のcommitが変更（編集者は未照合）"), "{found}");
    let unrelated = run(&mut f.w, &mut f.codex, "search_context", json!({"query":"src/core.rs", "search_mode":"bm25"}));
    assert!(!unrelated.contains(&report), "{unrelated}");
    let plain = saved_id(&run(&mut f.w, &mut f.codex, "write_context", json!({"content":"`src/engine_core.rs` を再観測した。"})));
    let anchors = am_store::query::anchors_of(f.w.conn(), &plain).unwrap();
    assert!(anchors.iter().any(|a| a.origin == "mentioned"));
}

#[test]
fn automatic_body_reference_does_not_count_as_a_useful_edit() {
    let mut f = fixture();
    run(&mut f.w, &mut f.codex, "read_context", json!({"id":f.by_agent}));
    run(&mut f.w, &mut f.codex, "write_context", json!({"content":"`src/engine_core.rs` は確認対象。まだ編集・採用したとは判断していない。"}));
    let n: i64 = f.w.conn().query_row("SELECT count(*) FROM uses WHERE kind='anchored_outcome'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "単なる本文参照を、編集した／役に立った観測と混同しない");
}
