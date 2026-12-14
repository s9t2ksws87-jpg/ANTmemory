//! 実作業で見つかった、部分読取の出典とUNKNOWNの再観測への導線。
use am_store::{query, Store};
use am_tools::{
    ctx::{Session, Workspace},
    render::{estimate_tokens, Utf16Text},
    tools::call,
};
use serde_json::{json, Value};

fn fixture() -> (tempfile::TempDir, Workspace, Session) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let w = Workspace::new("t", Some(d.path().into()), store, None, None, "t").unwrap();
    (d, w, Session::new("usability", "codex", "t"))
}
fn run(w: &mut Workspace, s: &mut Session, tool: &str, args: Value) -> String {
    let result = call(w, s, tool, &args);
    assert!(!result.is_error, "{tool}: {}", result.text);
    result.text
}
fn id(text: &str) -> String {
    text.split('`').nth(1).unwrap().into()
}

#[test]
fn bounded_and_ranged_reads_keep_provenance_even_when_the_whole_raw_fits() {
    let (d, mut w, mut s) = fixture();
    std::fs::write(d.path().join("evidence.md"), "原本の証拠").unwrap();
    let raw = "短いRaw🧠。\r\n結論も保存する。";
    let mid = id(&run(
        &mut w,
        &mut s,
        "write_context",
        json!({"content":raw,"source_ref":"evidence.md:L1"}),
    ));
    for extra in [
        json!({"token_budget":2000}),
        json!({"start":0,"length":2000}),
        json!({"start":0,"length":8,"token_budget":2000}),
    ] {
        let mut args = extra;
        args["id"] = json!(mid);
        args["verbose"] = json!(true);
        let text = run(&mut w, &mut s, "read_context", args.clone());
        assert!(
            text.contains("codex") && text.contains("evidence.md:L1"),
            "{text}"
        );
        assert!(
            text.contains("**status:** active") && text.contains("**記録時:**"),
            "{text}"
        );
        let len = args["length"].as_u64().unwrap_or(2000) as usize;
        let raw16 = Utf16Text::new(raw);
        assert!(
            text.contains(&raw16.slice(0, raw16.boundary(len.min(raw16.len())))),
            "{text}"
        );
        if args.get("token_budget").is_some() {
            assert!(estimate_tokens(&text) <= 2000);
        }
    }
    assert_eq!(query::view(w.conn(), &mid).unwrap().unwrap().content, raw);
}

#[test]
fn small_read_budget_preserves_raw_and_continuation_and_explains_missing_provenance() {
    let (_d, mut w, mut s) = fixture();
    let raw = "境界Raw🧠\r\n".repeat(300);
    let mid = id(&run(
        &mut w,
        &mut s,
        "write_context",
        json!({"content":raw,"source_ref":"experiment://evidence"}),
    ));
    let text = run(
        &mut w,
        &mut s,
        "read_context",
        json!({"id":mid,"token_budget":200,"verbose":true}),
    );
    assert!(estimate_tokens(&text) <= 200, "{text}");
    assert!(
        text.contains("出典") && (text.contains("experiment://evidence") || text.contains("省略")),
        "{text}"
    );
    let (page, next) = text.rsplit_once("\n続き: ").unwrap();
    let shown = page.rsplit_once("\n\n").unwrap().1;
    let offset = next
        .split("start=")
        .nth(1)
        .unwrap()
        .trim_end_matches(')')
        .parse::<usize>()
        .unwrap();
    assert!(
        !shown.is_empty() && raw.starts_with(shown) && !shown.contains('\u{fffd}'),
        "{text}"
    );
    assert_eq!(offset, shown.encode_utf16().count());
}

#[test]
fn a_small_range_of_a_large_record_can_keep_all_provenance() {
    let (_d, mut w, mut s) = fixture();
    let raw = "長いRaw🧠。".repeat(1000);
    let mid = id(&run(
        &mut w,
        &mut s,
        "write_context",
        json!({"content":raw,"source_ref":"experiment://long-record"}),
    ));
    let read = run(
        &mut w,
        &mut s,
        "read_context",
        json!({"id":mid,"length":20,"token_budget":2000,"verbose":true}),
    );
    assert!(
        read.contains("**記録時:**") && read.contains("experiment://long-record"),
        "{read}"
    );
    assert!(
        read.contains("続き:") && estimate_tokens(&read) <= 2000,
        "{read}"
    );
}

#[test]
fn partial_reobservation_is_visible_without_resolving_or_rewriting_the_unknown() {
    let (_d, mut w, mut s) = fixture();
    let raw = "試作の組立と対戦の両方が未確認。";
    let unknown = id(&run(
        &mut w,
        &mut s,
        "observe_context",
        json!({"kind":"unknown","topic":"試作の未確認点","content":raw}),
    ));
    let mut other = Session::new("other", "claude-code", "t");
    let observation = id(&run(
        &mut w,
        &mut other,
        "observe_context",
        json!({"kind":"observation","parent_id":unknown,"topic":"組立を確認、対戦は未確認","content":"組立は別報告と原本で確認。対戦は未確認のまま。"}),
    ));
    let list = run(&mut w, &mut s, "list_unknowns", json!({}));
    assert!(
        list.contains(&unknown) && list.contains(&observation) && list.contains("対戦は未確認"),
        "{list}"
    );
    assert!(list.contains("組立を確認、対戦は未確認"), "再観測の題名も辿れる: {list}");
    let search = run(
        &mut w,
        &mut s,
        "search_context",
        json!({"query":"試作","search_mode":"bm25"}),
    );
    assert!(
        search.contains(&unknown) && search.contains(&observation) && search.contains("再観測"),
        "{search}"
    );
    let read = run(&mut w, &mut s, "read_context", json!({"id":unknown}));
    assert!(
        read.contains(&observation)
            && read.contains("claude-code")
            && read.contains("対戦は未確認"),
        "{read}"
    );
    assert!(read.ends_with(raw), "元のRawを混ぜたり書き換えない: {read}");
    let bounded = run(
        &mut w,
        &mut s,
        "read_context",
        json!({"id":unknown,"token_budget":2000}),
    );
    assert!(
        bounded.contains(&observation) && bounded.contains("対戦は未確認"),
        "{bounded}"
    );
    assert_eq!(
        query::view(w.conn(), &unknown).unwrap().unwrap().content,
        raw
    );
    let (_, relations) = query::history(w.conn(), &unknown).unwrap();
    assert!(!relations.iter().any(|r| r.kind == "resolves"));
    run(
        &mut w,
        &mut s,
        "retract_context",
        json!({"id":observation,"reason":"観測を撤回した場合の表示確認"}),
    );
    let list = run(&mut w, &mut s, "list_unknowns", json!({}));
    assert!(
        list.contains(&unknown) && !list.contains(&observation),
        "{list}"
    );
}
