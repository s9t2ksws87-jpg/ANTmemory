//! `antmemory call`（1回きりの呼出し）の読取りが、誰の物か分かること（V6）。
//! 前は接続id "call" を使い回して接続の行を作らず、実利用の部屋で246件の読取りの出所が分からなかった
use std::process::Command;

use am_domain::{ApplyCtx, Command as C, NewMemory};
use am_store::Store;

#[test]
fn one_shot_call_records_its_connection_and_reads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("antmemory");
    std::fs::create_dir_all(root.join("stores/project")).unwrap();
    std::fs::create_dir_all(root.join("runtime")).unwrap();
    let db = root.join("stores/project/v4.db");
    {
        let mut store = Store::create(&db, "t").unwrap();
        let cx = ApplyCtx { actor: "seed".into(), build: "t".into(), ..Default::default() };
        let mem = NewMemory {
            id: "aaaaaaaaaa".into(),
            topic: "撮り方の記録".into(),
            content: "5秒を二つの方法で撮って比べた。".into(),
            tags: vec![],
            importance: "medium".into(),
            expires_at: None,
            source_ref: None,
            anchors: vec![],
            env: None,
        };
        let _a = store.apply(&cx, C::Write { mem, reason: "seed".into(), lineage: None, goal: None, uses: vec![] }).unwrap();
    }
    for _ in 0..2 {
        let out = Command::new(env!("CARGO_BIN_EXE_antmemory"))
            .args(["call", "--db"])
            .arg(&db)
            .args(["--tool", "read_context", "--args", r#"{"id":"aaaaaaaaaa"}"#, "--client", "codex"])
            .env("ANT_MEMORY_ROOT", &root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let conn = rusqlite::Connection::open(&db).unwrap();
    let calls: Vec<(String, String)> =
        conn.prepare("SELECT conn_id, client FROM connections WHERE conn_id LIKE 'ccall%'").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(calls.len(), 2, "呼出しごとに別の接続: {calls:?}");
    assert!(calls.iter().all(|(_, c)| c == "codex"));
    let orphans: i64 =
        conn.query_row("SELECT count(*) FROM reads r WHERE NOT EXISTS (SELECT 1 FROM connections c WHERE c.conn_id=r.conn_id)", [], |r| r.get(0)).unwrap();
    assert_eq!(orphans, 0, "接続の行の無い読取りを残さない");
    let reads: i64 = conn.query_row("SELECT count(*) FROM reads WHERE conn_id LIKE 'ccall%'", [], |r| r.get(0)).unwrap();
    assert_eq!(reads, 2);
}
