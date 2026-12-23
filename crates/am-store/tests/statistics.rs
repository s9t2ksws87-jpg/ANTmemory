//! 表の統計（派生情報）。小さい頃の統計が残ると、検索のたびに全文検索をやり直して遅くなる（V7）。

use am_domain::{ApplyCtx, Command, NewMemory};
use am_store::Store;

fn write(s: &mut Store, n: usize) {
    let cx = ApplyCtx { actor: "t".into(), build: "t".into(), conn_id: Some("c1".into()), ..Default::default() };
    for i in 0..n {
        let mem = NewMemory {
            id: format!("{:010x}", s.reader().query_row("SELECT count(*) FROM memories", [], |r| r.get::<_, i64>(0)).unwrap() as usize * 1000 + i),
            topic: format!("記録{i}"),
            content: "AIちゃんの髪を揺らす".into(),
            tags: vec![],
            importance: "medium".into(),
            expires_at: None,
            source_ref: None,
            anchors: vec![],
            env: None,
        };
        let _a = s.apply(&cx, Command::Write { mem, reason: "write_context".into(), lineage: None, goal: None, uses: vec![] }).unwrap();
    }
}

fn rows_in_statistics(s: &Store) -> i64 {
    let stat: String = s.reader().query_row("SELECT stat FROM sqlite_stat1 WHERE tbl='memory_state'", [], |r| r.get(0)).unwrap();
    stat.split(' ').next().unwrap().parse().unwrap()
}

/// 全文検索の候補を引くとき、状態の表を全件なめる計画になっていないか。
fn scans_state_table(s: &Store) -> bool {
    let mut st = s
        .reader()
        .prepare(
            "EXPLAIN QUERY PLAN SELECT m.id FROM memories_fts JOIN memories m ON m.id = memories_fts.id JOIN memory_state s ON s.id=m.id
              WHERE memories_fts MATCH '\"aiちゃん\"' AND s.status='active'",
        )
        .unwrap();
    let plan: Vec<String> = st.query_map([], |r| r.get(3)).unwrap().map(Result::unwrap).collect();
    plan.iter().any(|p| p.starts_with("SCAN s"))
}

#[test]
fn statistics_follow_the_room_as_it_grows_on_the_open_connection_and_on_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("v4.db");
    let mut s = Store::create(&path, "t").unwrap();
    write(&mut s, 2);
    s.reader().execute_batch("ANALYZE").unwrap();
    write(&mut s, 300);
    assert_eq!(rows_in_statistics(&s), 2);
    assert!(scans_state_table(&s), "2件の頃の統計では全件なめる計画になる（この試験が見張る不具合）");

    // 長く開いている接続（daemon）は、自分で取り直す。
    s.refresh_statistics().unwrap();
    assert_eq!(rows_in_statistics(&s), 302);
    assert!(!scans_state_table(&s));

    // 古い統計を持つ部屋は、開いた時に直る。
    s.reader().execute_batch("UPDATE sqlite_stat1 SET stat='2 1'").unwrap();
    drop(s);
    let s = Store::open(&path, false).unwrap();
    assert_eq!(rows_in_statistics(&s), 302);
    assert!(!scans_state_table(&s));
}
