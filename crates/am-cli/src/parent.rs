//! shimの寿命を、起動したclientの寿命に合わせる。
//!
//! shimは stdin が閉じたら終わる作りだが、Windowsではclientが死んでも、そのパイプの書き口を
//! 兄弟のプロセス（同じclientが起動した他のMCPサーバーや、別のshim）が受け継いで持ち続けることがある。
//! そのとき stdin は閉じず、親の無いshimが残り続ける（2026-11-10、実利用の部屋等で11/04から256個を観測）。
//! 親プロセスの終了を直接待ち、終わったらこのshimも終える。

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

fn leave(why: &str) -> ! {
    eprintln!("{}", tr!("[antmemory] {why}。shimを終える", "[antmemory] {why}. Ending the shim"));
    std::process::exit(0)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };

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
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: 有効なprocess handleと、書込先のFILETIMEを渡す。
        let ok = unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) } != 0;
        ok.then_some(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
    }

    pub fn watch() {
        let Some(ppid) = parent_pid(std::process::id()) else { return };
        // SAFETY: 失敗時はnullが返る。成功したhandleは見張りのthreadが最後まで持つ。
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, ppid) };
        if h.is_null() {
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

    pub fn watch() {}
}
