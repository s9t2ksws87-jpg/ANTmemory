//! 長く使うための手入れ。daemonが定期的に行い、`antmemory maintain` でも手で行える。
//!
//! - 毎日のバックアップ（`VACUUM INTO` で、1つの読取りtransactionの一貫した版）。新しい方から BACKUP_KEEP 個を残す
//! - WALの checkpoint と `PRAGMA optimize`（WALが育ち続けない・索引の統計を新しくする）
//! - ログの回転（daemon.log・hook.log が育ち続けない）
//!
//! どれも記憶・イベントは変えない（DBの内容を変えるのは `Store::apply` だけ）。

use std::path::{Path, PathBuf};

use am_store::Store;

pub const BACKUP_KEEP: usize = 14;
pub const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const LOG_KEEP: usize = 3;

pub fn backup_dir(store_dir: &Path) -> PathBuf {
    store_dir.join("backups")
}

struct PartialBackup(PathBuf);

impl Drop for PartialBackup {
    fn drop(&mut self) {
        // Only this invocation's incomplete file is ours to remove.
        std::fs::remove_file(&self.0).ok();
    }
}

/// 今日のバックアップが無ければ取る。古いものは BACKUP_KEEP 個を超えた分だけ外す。
/// 戻り値は、取ったときのパス。
pub fn daily_backup(store_dir: &Path, store: &Store) -> anyhow::Result<Option<PathBuf>> {
    let dir = backup_dir(store_dir);
    std::fs::create_dir_all(&dir)?;
    // Separate daemon/manual maintenance calls coordinate without the workspace mutex.
    // A busy backup is skipped explicitly, rather than claiming today's copy is complete.
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("backup.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, pick!("別の保守がバックアップ中のため今回は見送った", "skipped this time: another maintenance is taking a backup")).into());
        }
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    // All calls using this private prefix hold backup.lock, so leftovers are no
    // longer in progress. Historical fixed-name partials are not ours to delete.
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".antmemory-backup-") && name.ends_with(".db.partial") {
            std::fs::remove_file(entry.path()).ok();
        }
    }
    let today = chrono::Local::now().format("%Y%m%d").to_string();
    let dst = dir.join(format!("v4-{today}.db"));
    if dst.exists() {
        prune(&dir)?;
        return Ok(None);
    }
    // Unique even alongside an older maintenance process which does not know backup.lock.
    let tmp = dir.join(format!(".antmemory-backup-{today}.{}-{}.db.partial", std::process::id(), am_tools::ctx::new_id("backup")));
    let _partial = PartialBackup(tmp.clone());
    // 1つの読取りtransactionから書き出すので、他の接続が書いていても一貫した版になり、途中で取り直しもしない。
    // 読取り専用の接続からも実行できるので、daemonは書き手の接続（workspaceのlock）を使わずに取れる。
    store.reader().execute("VACUUM INTO ?1", [tmp.to_string_lossy()])?;
    std::fs::OpenOptions::new().read(true).write(true).open(&tmp)?.sync_all()?;
    // 取り切ったものだけを、完成した名前にする（途中で落ちても壊れた版を残さない）。
    std::fs::rename(&tmp, &dst)?;
    prune(&dir)?;
    Ok(Some(dst))
}

/// 新しい方から BACKUP_KEEP 個を残す（名前に日付があるので、名前の順が日付の順）。
fn prune(dir: &Path) -> anyhow::Result<()> {
    let mut olds: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("v4-") && n.to_string_lossy().ends_with(".db")))
        .collect();
    olds.sort();
    while olds.len() > BACKUP_KEEP {
        let p = olds.remove(0);
        std::fs::remove_file(&p).ok();
    }
    Ok(())
}

/// WALを本体へ書き戻して小さくし、索引の統計を更新する。
/// WALの書き戻しの結果。読んでいる接続があると最後まで書き戻せず、次の機会へ延びる（busy）。
#[derive(Debug)]
pub struct Checkpoint {
    pub busy: bool,
    pub wal_pages: i64,
    pub done_pages: i64,
}

impl Checkpoint {
    pub fn complete(&self) -> bool {
        !self.busy && self.done_pages >= self.wal_pages
    }
}

pub fn checkpoint(store: &Store) -> anyhow::Result<Checkpoint> {
    let c = store.reader();
    let (busy, wal_pages, done_pages): (i64, i64, i64) =
        c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    c.execute_batch("PRAGMA optimize;")?;
    Ok(Checkpoint { busy: busy != 0, wal_pages, done_pages })
}

/// daemonの手入れ用のWAL書き戻し。書き手とは別の接続で、待たずに試す。
/// PASSIVE はwriter lockを取りに行かず、進められる分だけ書き戻す。
/// 途中でもbusyがfalseの場合があるので、完了はページ数を含めて判定する。
pub fn checkpoint_without_waiting(db: &Path) -> anyhow::Result<Checkpoint> {
    let c =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(std::time::Duration::ZERO)?;
    let (busy, wal_pages, done_pages): (i64, i64, i64) =
        c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    // 索引の統計の更新は書込を伴う。書き手と重なれば今回は見送る（記憶は変えない派生情報）。
    let _optimized = c.execute_batch("PRAGMA optimize;");
    Ok(Checkpoint { busy: busy != 0, wal_pages, done_pages })
}

/// 中身の点検（SQLiteの quick_check）。"ok" 以外は、その内容を返す。
pub fn quick_check(store: &Store) -> anyhow::Result<Vec<String>> {
    let mut st = store.reader().prepare("PRAGMA quick_check")?;
    let rows: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(rows.into_iter().filter(|r| r != "ok").collect())
}

/// ログが LOG_MAX_BYTES を超えたら、log → log.1 → log.2 … と送り、LOG_KEEP 個を残す。
pub fn rotate(path: &Path) -> bool {
    let big = std::fs::metadata(path).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false);
    if !big {
        return false;
    }
    let name = |i: usize| PathBuf::from(format!("{}.{i}", path.display()));
    std::fs::remove_file(name(LOG_KEEP)).ok();
    for i in (1..LOG_KEEP).rev() {
        std::fs::rename(name(i), name(i + 1)).ok();
    }
    std::fs::rename(path, name(1)).is_ok()
}

/// 1つのstoreの手入れ（手動の `antmemory maintain`）。
/// 1つのstoreの手入れ（手動の `antmemory maintain`）。
/// 点検で問題が見つかれば、バックアップを取らずに（壊れた版で古い良い版を押し出さないよう）エラーで返す（独立レビュー I4）。
pub fn run_store(store_dir: &Path) -> anyhow::Result<String> {
    let store = Store::open(&store_dir.join("v4.db"), false)?;
    let problems = quick_check(&store)?;
    if !problems.is_empty() {
        anyhow::bail!("{}", tr!("点検で問題 {}件（バックアップは取っていない）: {}", "{} problems found in the check (no backup taken): {}", problems.len(), problems.join("; ")));
    }
    let b = daily_backup(store_dir, &store)?;
    let cp = checkpoint(&store)?;
    let wal = if cp.complete() {
        tr!("WAL {}ページを書き戻した", "checkpointed {} WAL pages", cp.done_pages)
    } else {
        tr!("WALの書き戻しは途中（{}/{}ページ。読んでいる接続がある。次の手入れで続ける）", "WAL checkpoint partial ({}/{} pages; a reader is connected; continues at the next maintenance)", cp.done_pages, cp.wal_pages)
    };
    Ok(tr!("点検 ok / バックアップ {} / {wal}", "check ok / backup {} / {wal}", b.map(|p| p.display().to_string()).unwrap_or_else(|| "今日の分はある".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_once_per_day_and_rotation() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
        let first = daily_backup(d.path(), &store).unwrap();
        assert!(first.as_ref().is_some_and(|p| p.is_file()));
        assert!(daily_backup(d.path(), &store).unwrap().is_none(), "同じ日に2回は取らない");
        let back = Store::open(first.as_ref().unwrap(), true).unwrap();
        assert!(quick_check(&back).unwrap().is_empty());
        drop(back);
        for i in 0..20 {
            std::fs::write(backup_dir(d.path()).join(format!("v4-2000010{i:02}.db")), "x").unwrap();
        }
        std::fs::remove_file(first.unwrap()).ok();
        daily_backup(d.path(), &store).unwrap();
        let n =
            std::fs::read_dir(backup_dir(d.path())).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".db")).count();
        assert_eq!(n, BACKUP_KEEP);

        let log = d.path().join("daemon.log");
        std::fs::write(&log, vec![b'x'; (LOG_MAX_BYTES + 1) as usize]).unwrap();
        assert!(rotate(&log));
        assert!(!log.exists() && d.path().join("daemon.log.1").exists());
        assert!(!rotate(&log));
    }

    #[test]
    fn integrity_problem_fails_and_takes_no_backup() {
        let d = tempfile::tempdir().unwrap();
        {
            let store = Store::create(&d.path().join("v4.db"), "t").unwrap();
            // CHECK制約に反する行を、制約の検査を外して入れる（quick_check が問題として返す）。
            store
                .reader()
                .execute_batch("CREATE TABLE damaged(x INTEGER CHECK (x > 0)); PRAGMA ignore_check_constraints=1; INSERT INTO damaged VALUES (-1); PRAGMA ignore_check_constraints=0;")
                .unwrap();
            assert!(!quick_check(&store).unwrap().is_empty());
        }
        let e = run_store(d.path()).unwrap_err().to_string();
        assert!(e.contains("点検で問題"), "{e}");
        assert!(!backup_dir(d.path()).exists() || std::fs::read_dir(backup_dir(d.path())).unwrap().count() == 0);
    }

    /// daemonの手入れは書き手の接続を使わない：読取り専用の接続からバックアップを取り、
    /// 書込の最中のWAL書き戻しは待たずに見送る。
    #[test]
    fn maintenance_runs_beside_the_writer_without_waiting() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("v4.db");
        let writer = Store::create(&p, "t").unwrap();
        writer.reader().execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").unwrap();
        // 書き手が書込transactionの途中でも、読取り専用の接続から一貫したバックアップが取れる。
        writer.reader().execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (2);").unwrap();
        let reader = Store::open(&p, true).unwrap();
        let started = std::time::Instant::now();
        let backup = daily_backup(d.path(), &reader).unwrap().unwrap();
        let cp = checkpoint_without_waiting(&p).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "書き手を待たない");
        assert!(!cp.busy, "PASSIVE may checkpoint committed pages beside an active writer: {cp:?}");
        writer.reader().execute_batch("COMMIT;").unwrap();
        let copy = rusqlite::Connection::open(&backup).unwrap();
        assert_eq!(copy.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "確定前の書込は含まない");
        drop(reader);
        assert!(checkpoint_without_waiting(&p).unwrap().complete());
    }

    #[test]
    fn competing_backup_is_skipped_instead_of_waiting_or_claiming_completion() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("v4.db");
        let _store = Store::create(&db, "test").unwrap();
        std::fs::create_dir_all(backup_dir(d.path())).unwrap();
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(backup_dir(d.path()).join("backup.lock")).unwrap();
        lock.lock().unwrap();
        let root = d.path().to_path_buf();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let reader = Store::open(&db, true).unwrap();
            send.send(daily_backup(&root, &reader)).ok();
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(5));
        drop(lock); // Also release the worker if a regression made it wait.
        worker.join().unwrap();
        let error = result.expect("a competing maintenance call must not wait for the backup lock").unwrap_err();
        assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::WouldBlock);
        assert!(!backup_dir(d.path()).read_dir().unwrap().flatten().any(|e| e.path().extension().is_some_and(|e| e == "db")));
    }

    #[test]
    fn parallel_backups_publish_one_complete_snapshot_and_keep_foreign_partials() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("v4.db");
        let source = Store::create(&db, "test").unwrap();
        let raw = "原文🧠は改変しない。\n二行目もそのまま。";
        source.reader().execute_batch("CREATE TABLE fixture(raw TEXT, payload BLOB);").unwrap();
        source.reader().execute("INSERT INTO fixture VALUES (?1, zeroblob(8388608))", [raw]).unwrap();
        let dir = backup_dir(d.path());
        std::fs::create_dir_all(&dir).unwrap();
        let foreign = dir.join(format!("v4-{}.db.partial", chrono::Local::now().format("%Y%m%d")));
        std::fs::write(&foreign, b"another invocation owns this partial").unwrap();
        let abandoned = dir.join(".antmemory-backup-abandoned.db.partial");
        std::fs::write(&abandoned, b"left after an interrupted current-generation backup").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2).map(|_| {
            let root = d.path().to_path_buf();
            let db = db.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let reader = Store::open(&db, true).unwrap();
                barrier.wait();
                daily_backup(&root, &reader)
            })
        }).collect();
        let mut created = Vec::new();
        for worker in workers {
            match worker.join().unwrap() {
                Ok(Some(path)) => created.push(path),
                Ok(None) => {}
                Err(error) => assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::WouldBlock),
            }
        }
        assert_eq!(created.len(), 1);
        let backup = Store::open(&created[0], true).unwrap();
        assert!(quick_check(&backup).unwrap().is_empty());
        let (copied, bytes): (String, i64) = backup.reader().query_row("SELECT raw, length(payload) FROM fixture", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(copied, raw);
        assert_eq!(bytes, 8388608);
        assert_eq!(std::fs::read(&foreign).unwrap(), b"another invocation owns this partial");
        assert!(!abandoned.exists());
        assert_eq!(dir.read_dir().unwrap().flatten().filter(|e| e.path().extension().is_some_and(|e| e == "partial")).count(), 1);
    }

    #[test]
    fn checkpoint_reports_busy_reader() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("v4.db");
        let store = Store::create(&p, "t").unwrap();
        store.reader().execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").unwrap();
        // 別の接続が読取りのtransactionを開いたままにすると、書き戻しは最後まで進まない。
        let r = rusqlite::Connection::open(&p).unwrap();
        r.execute_batch("BEGIN; SELECT count(*) FROM t;").unwrap();
        store.reader().execute_batch("INSERT INTO t VALUES (2);").unwrap();
        let cp = checkpoint(&store).unwrap();
        assert!(!cp.complete(), "{cp:?}");
        r.execute_batch("COMMIT;").unwrap();
        assert!(checkpoint(&store).unwrap().complete());
    }
}

/// 検証などの残りで `runtime/` が育ったと見なす大きさ。
pub const RUNTIME_MAX_BYTES: u64 = 1024 * 1024 * 1024;

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_bytes(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

/// 現物で確認でき、対処が必要な設備の状態だけを板・status・doctorへ出す。
pub fn facility(antmemory_root: &Path) -> Vec<String> {
    let runtime = antmemory_root.join("runtime");
    let extra: u64 = std::fs::read_dir(&runtime)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| !matches!(e.file_name().to_string_lossy().as_ref(), "bin" | "v4" | "viewer"))
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| dir_bytes(&e.path()))
                .sum()
        })
        .unwrap_or(0);
    if extra > RUNTIME_MAX_BYTES {
        return vec![tr!(
            "runtime/ の検証用データなどが {:.1} GiB。不要な複製を確認してください", "test data etc. in runtime/ is {:.1} GiB. Check for unneeded copies",
            extra as f64 / RUNTIME_MAX_BYTES as f64
        )];
    }
    vec![]
}

#[cfg(test)]
mod facility_tests {
    use super::*;

    #[test]
    fn facility_warning_clears_with_the_current_disk_usage() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("runtime/bin")).unwrap();
        std::fs::create_dir_all(root.join("runtime/v4")).unwrap();
        // 検証の残り：本体（bin・v4・viewer）は数えない。
        let big = std::fs::File::create(root.join("runtime/bin/antmemory.exe")).unwrap();
        big.set_len(RUNTIME_MAX_BYTES + 1).unwrap();
        assert!(facility(root).is_empty());
        std::fs::create_dir_all(root.join("runtime/github-fixes-x/models")).unwrap();
        let copy = std::fs::File::create(root.join("runtime/github-fixes-x/models/model.onnx")).unwrap();
        copy.set_len(RUNTIME_MAX_BYTES + 1).unwrap();
        let w = facility(root);
        assert!(w.len() == 1 && w[0].contains("runtime/ の検証用データ"), "{w:?}");
        drop(copy);
        std::fs::remove_dir_all(root.join("runtime/github-fixes-x")).unwrap();

        for i in 0..4 {
            std::fs::write(root.join(format!("runtime/bin/antmemory.old-{i}.exe")), b"x").unwrap();
        }
        std::fs::write(root.join("runtime/v4/hook.log"), "2026-11-10T00:00:00Z hook: cwd missing\n").unwrap();
        assert!(facility(root).is_empty(), "過去のhook失敗や旧exeだけでは警告しない");
    }
}
