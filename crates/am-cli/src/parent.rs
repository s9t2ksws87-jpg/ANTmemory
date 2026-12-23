//! shimの寿命を、起動したclientの寿命に合わせる。
//!
//! shimは stdin が閉じたら終わる作りだが、Windowsではclientが死んでも、そのパイプの書き口を
//! 兄弟のプロセス（同じclientが起動した他のMCPサーバーや、別のshim）が受け継いで持ち続けることがある。
//! そのとき stdin は閉じず、親の無いshimが残り続ける（2026-11-10、実利用の部屋等で11/04から256個を観測）。
//! 親プロセスの終了を直接待ち、終わったらこのshimも終える。
//!
//! shimが動き出す前に親が消えることもある。clientは子を「止めた状態で作ってから動かす」ので、その間に
//! 強制終了されると、1命令も実行していないプロセスが残る（2026-12-23、`agy --hub` を使用量の表示のたびに起動して
//! 強制終了する拡張で再現。4日で74個）。この形はshim自身では終われないので、daemonが片付ける（`clear_never_started`）。

/// 親が終わったら、このプロセスを終える見張りを始める。見張れないときは何もしない（従来どおりstdinで終わる）。
/// `ANT_MEMORY_PARENT_WATCH=off` で止められる。
pub fn exit_when_parent_dies() {
    if std::env::var("ANT_MEMORY_PARENT_WATCH").as_deref() == Ok("off") {
        return;
    }
    imp::watch();
}

/// 動いている antmemory のプロセス数（数えられない環境では None）。残ったshimを見つけるために使う。
pub fn antmemory_processes() -> Option<usize> {
    imp::count()
}

/// `bin` のexeから作られ、一度も動かないまま親を失ったプロセスを終わらせ、その数を返す。
///
/// 動いているshimは見張りのthreadを持ち、CPUも使っているので当てはまらない。
pub fn clear_never_started(bin: &std::path::Path, min_age: std::time::Duration) -> usize {
    imp::clear_never_started(bin, min_age)
}

fn leave(why: &str) -> ! {
    eprintln!("{}", tr!("[antmemory] {why}。shimを終える", "[antmemory] {why}. Ending the shim"));
    std::process::exit(0)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, INFINITE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    /// 関数を抜けるときに閉じるprocess handle。
    struct Process(HANDLE);

    impl Process {
        fn open(pid: u32, access: u32) -> Option<Self> {
            // SAFETY: 失敗時はnullが返る。
            let h = unsafe { OpenProcess(access, 0, pid) };
            (!h.is_null()).then_some(Process(h))
        }

        /// 作られた時刻と、使ったCPU時間（どちらも100ナノ秒単位）。
        fn times(&self) -> Option<(u64, u64)> {
            times(self.0)
        }

        fn exe(&self) -> Option<std::path::PathBuf> {
            let mut buf = vec![0u16; 32_768];
            let mut len = buf.len() as u32;
            // SAFETY: 有効なprocess handleと、長さを添えた書込先を渡す。
            let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, buf.as_mut_ptr(), &mut len) } != 0;
            ok.then(|| String::from_utf16_lossy(&buf[..len as usize]).into())
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: openで得たhandleを一度だけ閉じる。
            unsafe { CloseHandle(self.0) };
        }
    }

    /// 今のプロセスの一覧を1つずつ見る。`each` が false を返したら止める。
    fn each_process(mut each: impl FnMut(&PROCESSENTRY32W) -> bool) -> Option<()> {
        // SAFETY: スナップショットのhandleはこの関数の中で閉じる。構造体は dwSize を設定してから渡す。
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return None;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok && each(&e) {
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            Some(())
        }
    }

    fn parent_pid(me: u32) -> Option<u32> {
        let mut found = None;
        each_process(|e| {
            if e.th32ProcessID == me {
                found = Some(e.th32ParentProcessID);
            }
            found.is_none()
        })?;
        found
    }

    pub fn count() -> Option<usize> {
        let mut n = 0;
        each_process(|e| {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case("antmemory.exe") {
                n += 1;
            }
            true
        })?;
        Some(n)
    }

    fn created(h: HANDLE) -> Option<u64> {
        times(h).map(|(created, _)| created)
    }

    fn times(h: HANDLE) -> Option<(u64, u64)> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: 有効なprocess handleと、書込先のFILETIMEを渡す。
        let ok = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) } != 0;
        let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        ok.then_some((ticks(c), ticks(k) + ticks(u)))
    }

    /// 1601年からの100ナノ秒単位で表した今（プロセスの作成時刻と同じ単位）。
    fn now() -> Option<u64> {
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(116_444_736_000_000_000 + (unix.as_nanos() / 100) as u64)
    }

    pub fn clear_never_started(bin: &std::path::Path, min_age: std::time::Duration) -> usize {
        let (Ok(bin), Some(now)) = (std::fs::canonicalize(bin), now()) else { return 0 };
        let mut all = std::collections::HashSet::new();
        let mut single = Vec::new();
        let listed = each_process(|e| {
            all.insert(e.th32ProcessID);
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            // 入れ替えで名前の変わった旧exe（antmemory.old-…）も含める。
            if e.cntThreads == 1 && String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase().starts_with("antmemory") {
                single.push((e.th32ProcessID, e.th32ParentProcessID));
            }
            true
        });
        if listed.is_none() {
            return 0;
        }
        let stuck = |&(pid, ppid): &(u32, u32)| -> Option<Process> {
            let p = Process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE)?;
            let (born, cpu) = p.times()?;
            if cpu != 0 || u128::from(now.saturating_sub(born)) * 100 < min_age.as_nanos() {
                return None;
            }
            // 親のPIDが生きていても、子より後に作られていれば使い回し。確かめられなければ触らない。
            if all.contains(&ppid) && Process::open(ppid, PROCESS_QUERY_LIMITED_INFORMATION)?.times()?.0 <= born {
                return None;
            }
            let dir = std::fs::canonicalize(p.exe()?.parent()?).ok()?;
            (dir == bin).then_some(p)
        };
        // SAFETY: 終了の権限つきで開いた、有効なprocess handleを渡す。
        single.iter().filter_map(stuck).filter(|p| unsafe { TerminateProcess(p.0, 1) } != 0).count()
    }

    pub fn watch() {
        let Some(ppid) = parent_pid(std::process::id()) else { return };
        // SAFETY: 失敗時はnullが返る。成功したhandleは見張りのthreadが最後まで持つ。
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, ppid) };
        if h.is_null() {
            // そのPIDのプロセスがもう無い。見張れないまま残らないよう、ここで終える。
            // SAFETY: 直前の呼出しの失敗の理由を読むだけ。
            if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
                super::leave(pick!("起動したclientが既に終わっている", "the client that started this has already ended"));
            }
            return;
        }
        // 親が先に終わってPIDが別のプロセスに使い回されていたら、それは親ではない。
        // SAFETY: GetCurrentProcessは閉じる必要の無い疑似handle。
        let me = created(unsafe { GetCurrentProcess() });
        if let (Some(parent), Some(me)) = (created(h), me) {
            if parent > me {
                // SAFETY: 開いたhandleを閉じる。
                unsafe { CloseHandle(h) };
                super::leave(pick!("起動したclientが既に終わっている", "the client that started this has already ended"));
            }
        }
        let raw = h as isize;
        std::thread::spawn(move || {
            // SAFETY: handleはこのthreadだけが使う。
            unsafe { WaitForSingleObject(raw as HANDLE, INFINITE) };
            super::leave(pick!("起動したclientが終わった", "the client that started this has ended"));
        });
    }
}

#[cfg(unix)]
mod imp {
    pub fn count() -> Option<usize> {
        None
    }

    pub fn clear_never_started(_bin: &std::path::Path, _min_age: std::time::Duration) -> usize {
        0
    }

    pub fn watch() {
        // SAFETY: getppid は常に成功する。
        let first = unsafe { libc::getppid() };
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            // SAFETY: 同上。
            if unsafe { libc::getppid() } != first {
                super::leave(pick!("起動したclientが終わった", "the client that started this has ended"));
            }
        });
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn count() -> Option<usize> {
        None
    }

    pub fn clear_never_started(_bin: &std::path::Path, _min_age: std::time::Duration) -> usize {
        0
    }

    pub fn watch() {}
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const CREATE_SUSPENDED: u32 = 4;

    /// 下の試験が別プロセスとして呼ぶ：渡されたexeを止めた状態で作り、動かさずに終わる。
    #[test]
    #[allow(clippy::zombie_processes, reason = "親が待たずに終わる状況を作るのが目的")]
    fn helper_leaves_a_suspended_child() {
        if let Ok(exe) = std::env::var("ANT_TEST_SUSPENDED_EXE") {
            let child = Command::new(exe).creation_flags(CREATE_SUSPENDED).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            std::fs::write(std::env::var("ANT_TEST_SUSPENDED_PID").unwrap(), child.id().to_string()).unwrap();
        }
    }

    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist").args(["/fo", "csv", "/nh", "/fi", &format!("PID eq {pid}")]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    #[test]
    fn only_a_never_started_process_of_this_installation_without_a_parent_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, other) = (dir.path().join("bin"), dir.path().join("other"));
        for d in [&bin, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let exe = bin.join("antmemory.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();

        // 親が生きている間は触らない。
        let mut held = Command::new(&exe).creation_flags(CREATE_SUSPENDED).stdout(Stdio::null()).spawn().unwrap();
        assert_eq!(clear_never_started(&bin, Duration::ZERO), 0);
        assert!(alive(held.id()));
        held.kill().unwrap();
        held.wait().unwrap();

        // PIDはファイルで受け取る。止まった子は出力のパイプも受け継ぐので、パイプで読むと終わりが来ない。
        let told = dir.path().join("pid");
        let helper = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "parent::tests::helper_leaves_a_suspended_child"])
            .env("ANT_TEST_SUSPENDED_EXE", &exe)
            .env("ANT_TEST_SUSPENDED_PID", &told)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(helper.success());
        let pid: u32 = std::fs::read_to_string(&told).unwrap().parse().unwrap();
        assert!(alive(pid), "親が終わっても、止まった子は残る");
        assert_eq!(clear_never_started(&bin, Duration::from_secs(600)), 0, "作られたばかりの物は待つ");
        assert_eq!(clear_never_started(&other, Duration::ZERO), 0, "別の配置先の物は触らない");
        assert!(alive(pid));
        assert_eq!(clear_never_started(&bin, Duration::ZERO), 1);
        for _ in 0..50 {
            if !alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("片付けた後も残っている");
    }
}
