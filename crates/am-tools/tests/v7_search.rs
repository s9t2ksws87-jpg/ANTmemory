//! V7：部屋に無いことを「無い」と言う。覚えた語は、本文で当たる問いの順位を動かさない。

use am_store::Store;
use am_tools::ctx::{Session, Workspace};
use am_tools::tools::call;
use serde_json::{json, Value};

fn run(w: &mut Workspace, s: &mut Session, name: &str, args: Value) -> String {
    let r = call(w, s, name, &args);
    assert!(!r.is_error, "{name}: {}", r.text);
    r.text
}

fn room(records: &[&str]) -> (tempfile::TempDir, Workspace, Session, Vec<String>) {
    let d = tempfile::tempdir().unwrap();
    let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
    let mut w = Workspace::new("t", Some(d.path().into()), store, None, None, "t").unwrap();
    let mut s = Session::new("c1", "codex", "t");
    let ids = records.iter().map(|c| run(&mut w, &mut s, "write_context", json!({ "content": c })).split('`').nth(1).unwrap().to_string()).collect();
    (d, w, s, ids)
}

#[test]
fn a_topic_the_room_never_wrote_about_is_reported_as_absent_not_answered_with_neighbours() {
    // 「確定」「申告」は別々の記録にあるが、「確定申告」はどこにも無い。字の切れ端で当たった記録を答えにしない。
    let (_d, mut w, mut s, _) = room(&["日程が確定した。", "不具合の申告を受けた。"]);
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "確定申告 医療費控除" }));
    assert!(r.contains("この部屋の記録に「確定申告」「医療費控除」は出てこない") && r.contains("ファイルと git"), "{r}");
    // 語の一部が当たる記録は、答えとしてではなく、どの語で当たったかを添えた題だけで見せる。
    assert!(r.contains("語の一部が出てくる記録") && r.contains("（「確定」）") && r.contains("（「申告」）") && !r.contains("**read:**"), "{r}");
    // ファイルや識別子の名前でも同じ言い方をする。
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "install_native_hooks" }));
    assert!(r.contains("「install_native_hooks」は出てこない"), "{r}");
}

#[test]
fn a_partly_known_query_keeps_its_results_and_names_the_missing_word() {
    let (_d, mut w, mut s, ids) = room(&["AIちゃんの髪を直した。"]);
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "AIちゃん 髪飾り" }));
    assert!(r.contains(&ids[0]) && r.contains("(この部屋の記録に出てこない語: 「髪飾り」)"), "{r}");
    // 文で聞かれたときは、つないだ語が無いことをいちいち言わない。
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "AIちゃんの髪はどう直したのか" }));
    assert!(r.contains(&ids[0]) && !r.contains("出てこない"), "{r}");
}

#[test]
fn a_replaced_or_retracted_word_is_not_called_absent() {
    let (_d, mut w, mut s, ids) = room(&["旧案は風見鶏で決める。", "新案は天気図で決める。"]);
    run(&mut w, &mut s, "retract_context", json!({ "id": ids[0], "reason": "誤り" }));
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "風見鶏" }));
    assert!(!r.contains("出てこない") && !r.contains(&ids[0]), "撤回済みの記録にはある語なので「無い」とは言わない: {r}");
}

#[test]
fn learned_words_help_only_when_the_text_has_none_of_the_words() {
    let (_d, mut w, mut s, ids) = room(&["接地の判定を直した。接地の振動は残る。", "接地の音を直した。"]);
    // 「こんにゃく」で探して2件目を選んで読む。
    let found = run(&mut w, &mut s, "search_context", json!({ "query": "こんにゃく 音 直した" }));
    let read = found.split("**read:** `").skip(1).map(|p| p.split('`').next().unwrap()).find(|p| p.starts_with(ids[1].as_str())).unwrap().to_string();
    run(&mut w, &mut s, "read_context", json!({ "id": read }));
    // 本文に無い語だけの問いでは、前に選んだ記憶を理由つきで出す。
    let r = run(&mut w, &mut s, "search_context", json!({ "query": "こんにゃく" }));
    assert!(r.contains(&ids[1]) && r.contains("前にこの語") && r.contains("「こんにゃく」は出てこない"), "{r}");
    // 本文で当たる問いの順位は、読んだ実績で変わらない。
    let order = |r: &str| (r.find(ids[0].as_str()), r.find(ids[1].as_str()));
    let (a, b) = order(&run(&mut w, &mut s, "search_context", json!({ "query": "接地 振動 こんにゃく" })));
    assert!(a.unwrap() < b.unwrap());
}
