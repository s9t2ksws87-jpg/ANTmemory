//! daemon と shim / hook の間の約束（設計案v2 §2）。named pipeの上を、1行1つのJSONで話す。
//!
//! 最初の1行が `{"am": ...}` の制御。hello の後は、MCPのJSON-RPCをそのまま中継する。

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use am_tools::workspace::{Layout, Resolved};
use interprocess::local_socket::{prelude::*, Listener, ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 1;

/// 同じ版のbuildかを比べる刻印。新しいbuildほど大きい。
pub fn build_stamp() -> u64 {
    env!("AM_BUILD_STAMP").parse().unwrap_or(0)
}

pub fn build_id() -> String {
    format!("am-cli {}+{}", env!("CARGO_PKG_VERSION"), build_stamp())
}

/// 配置（ANTmemoryのroot）の識別子。正規化したrootのsha256の先頭8桁。
/// 別の配置（開発のcheckout・公開版・試験のコピー）のdaemonへ取り違えてつながらないよう、pipe名とhelloで使う（R7）。
pub fn deployment_id(layout: &Layout) -> String {
    use sha2::Digest;
    let root = std::fs::canonicalize(&layout.antmemory_root).unwrap_or_else(|_| layout.antmemory_root.clone());
    let s = root.display().to_string();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('/', "\\").trim_end_matches('\\').to_lowercase();
    hex::encode(sha2::Sha256::digest(s.as_bytes()))[..8].to_string()
}

pub fn pipe_name(layout: &Layout) -> String {
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "user".into());
    let user: String = user.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    std::env::var("ANT_MEMORY_PIPE").unwrap_or_else(|_| format!("antmemory-{user}-{}", deployment_id(layout)))
}

/// ANTmemoryのrepo。ANT_MEMORY_ROOT、無ければ実行ファイルから上へ辿って stores/ と runtime/（v3の頃の配置なら server/）を持つ所。
pub fn layout() -> anyhow::Result<Layout> {
    if let Some(r) = std::env::var_os("ANT_MEMORY_ROOT") {
        return Ok(Layout { antmemory_root: PathBuf::from(r) });
    }
    let exe = std::env::current_exe()?;
    let mut dir = exe.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        if d.join("stores").is_dir() && (d.join("runtime").is_dir() || d.join("server").is_dir()) {
            return Ok(Layout { antmemory_root: d });
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    anyhow::bail!("{}", tr!("ANTmemoryのrootが分からない（ANT_MEMORY_ROOT を設定してください）", "ANTmemory root unknown (set ANT_MEMORY_ROOT)"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub am: String,
    pub protocol: u32,
    pub build: String,
    pub stamp: u64,
    pub client: String,
    pub cwd: String,
    pub workspace: Resolved,
    pub shim_pid: u32,
    pub parents: serde_json::Value,
    /// clientが渡した会話の識別子（(client, session)）。
    pub conversation: Option<(String, String)>,
    pub model: Option<String>,
    pub provider: Option<String>,
    /// 観測用：会話・作業空間の手がかりになりそうな環境変数の名前（値は送らない）。
    pub env_names: Vec<String>,
    /// 接続元の配置（deployment_id）。daemonの配置と違えば拒否する。
    #[serde(default)]
    pub deployment: String,
    /// 接続元のexe。新しいbuildでも、配置済みのexe（`installed_exe`）でなければdaemonを入れ替えない。
    #[serde(default)]
    pub exe: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloReply {
    pub am: String,
    pub ok: bool,
    pub build: String,
    pub stamp: u64,
    pub conn_id: Option<String>,
    pub reason: Option<String>,
    pub level: Option<String>,
}

/// daemonの待ち受けの名前。Windowsは名前付きpipe（リモートからの接続は拒否される）。
/// Unixはファイルのsocket：名前空間のsocket（Linuxのabstract namespace）には権限が無く、
/// 同じマシンの別のユーザーも接続できてしまうため、所有者だけが読み書きできるファイルにする。
fn socket_name(layout: &Layout) -> std::io::Result<Name<'static>> {
    #[cfg(windows)]
    {
        pipe_name(layout).to_ns_name::<interprocess::local_socket::GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        unix_socket_path(layout)?.to_fs_name::<interprocess::local_socket::GenericFilePath>()
    }
}

/// Unixのsocketファイル。socketのパスは約100バイトまでなので、rootが深くて収まらなければ
/// XDG_RUNTIME_DIR（ユーザーごと）、それも無ければ一時フォルダの自分専用のフォルダに置く。
#[cfg(not(windows))]
pub fn unix_socket_path(layout: &Layout) -> std::io::Result<PathBuf> {
    const MAX: usize = 100;
    let file = format!("{}.sock", pipe_name(layout));
    let fits = |p: &Path| p.as_os_str().len() < MAX;
    let path = runtime_dir(layout).join(&file);
    if fits(&path) {
        return Ok(path);
    }
    if let Some(p) = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join(&file)).filter(|p| fits(p)) {
        return Ok(p);
    }
    let p = private_tmp_dir()?.join(&file);
    if !fits(&p) {
        return Err(std::io::Error::other(tr!("daemonのsocketのパスが長すぎる: {}（ANT_MEMORY_PIPE を短くする）", "the daemon socket path is too long: {} (shorten ANT_MEMORY_PIPE)", p.display())));
    }
    Ok(p)
}

/// 一時フォルダの、このユーザーだけが使えるフォルダ（無ければ 0700 で作る）。
/// 他のユーザーが先に作ったフォルダや、他人が書けるフォルダは使わない（socketの乗っ取りを防ぐ）。
#[cfg(not(windows))]
fn private_tmp_dir() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // SAFETY: geteuid は引数を取らず、失敗しない。
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::temp_dir().join(format!("antmemory-{uid}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(std::io::Error::other(tr!("{} は自分専用のフォルダではない（所有者か権限が違う）", "{} is not a private folder (owner or permissions differ)", dir.display())));
    }
    Ok(dir)
}

pub fn connect(layout: &Layout) -> std::io::Result<Stream> {
    Stream::connect(socket_name(layout)?)
}

/// 新しいowner-only socketへ届かないのにdaemonの排他が残る場合、旧transportへは戻らず停止手順を返す。
/// 起動中のdaemonもこの状態になるので、serveは通常の起動待ちを終えてからこれを使う。
#[cfg(unix)]
fn transport_upgrade_notice(layout: &Layout) -> std::io::Result<Option<String>> {
    let lock_path = runtime_dir(layout).join("daemon.lock");
    let lock = match std::fs::OpenOptions::new().write(true).open(&lock_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match lock.try_lock() {
        Ok(()) => {
            lock.unlock()?;
            Ok(None)
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let installed = selected_installed_exe(layout)?.unwrap_or_else(|| installed_exe(layout));
            Ok(Some(tr!(
                "DAEMON_UPGRADE_REQUIRED: daemon.lockは保持されていますがowner-only socketへ接続できません。旧abstract-socket版、または未応答のdaemonが残っています。\
                 旧exe（配置先 {}、置換済みなら退避した antmemory.old-*）を使い、ANT_MEMORY_ROOT={} の環境で旧exeの `drain` を実行し、終了後に新しいexeをinstallして再接続してください。\
                 daemon.lockは削除しないでください。記憶RPCを旧transportへ戻すことはありません。", "DAEMON_UPGRADE_REQUIRED: daemon.lock is held but the owner-only socket cannot be reached. An old abstract-socket daemon, or an unresponsive daemon, is still running. \
                 Use the old exe (installed at {}, or the moved antmemory.old-* if replaced), run its `drain` with ANT_MEMORY_ROOT={}, then install the new exe and reconnect. \
                 Do not delete daemon.lock. Memory RPC is never sent back to the old transport.",
                installed.display(), layout.antmemory_root.display()
            )))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// installより先に旧exeを退けると、そのexeで旧transportを止められなくなる。
/// Unixの旧daemonは、旧exeから停止してから新しい配置へ切り替える。
pub fn check_install_transition(layout: &Layout) -> anyhow::Result<()> {
    #[cfg(unix)]
    if connect(layout).is_err() {
        if let Some(why) = transport_upgrade_notice(layout)? {
            anyhow::bail!(why);
        }
    }
    #[cfg(not(unix))]
    let _ = layout;
    Ok(())
}

/// daemonの待ち受けを作る。daemon.lock を持ったdaemonだけが呼ぶ。
pub fn listen(layout: &Layout) -> std::io::Result<Listener> {
    #[cfg(windows)]
    {
        ListenerOptions::new().name(socket_name(layout)?).create_sync()
    }
    #[cfg(not(windows))]
    {
        use interprocess::os::unix::local_socket::ListenerOptionsExt;
        let path = unix_socket_path(layout)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // 前のdaemonが残したsocketファイルは、lockを持つ今のdaemonが片付けてよい。
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        ListenerOptions::new().name(socket_name(layout)?).mode(0o600).create_sync()
    }
}

/// daemonにつながるまで待つ。つながらなければ、排他してdaemonを起動する（上限5秒）。
pub fn connect_or_spawn(layout: &Layout) -> anyhow::Result<Stream> {
    if let Ok(s) = connect(layout) {
        return Ok(s);
    }
    spawn_daemon(layout)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Ok(s) = connect(layout) {
            return Ok(s);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    #[cfg(unix)]
    if let Some(why) = transport_upgrade_notice(layout)? {
        anyhow::bail!(why);
    }
    anyhow::bail!("{}", tr!("DAEMON_UNAVAILABLE: daemonを起動したが5秒以内につながらない（{}を確認）", "DAEMON_UNAVAILABLE: started the daemon but could not connect within 5 s (check {})", daemon_log(layout).display()))
}

pub fn executable_name() -> &'static str {
    if cfg!(windows) {
        "antmemory.exe"
    } else {
        "antmemory"
    }
}

/// 配置先フォルダの役割を記すファイル。ビューアの配置にだけ置く（中身は `viewer`）。
pub const ROLE_FILE: &str = "antmemory.role";

/// 人間用ビューアの標準の配置先。Agentの本体（runtime/bin）とは必ず分ける。
pub fn viewer_dir(layout: &Layout) -> PathBuf {
    layout.antmemory_root.join("runtime").join("viewer")
}

/// 役割ファイルが存在するのに読めない場合、未指定のAgent配置として扱わない。
pub fn viewer_role(dir: &Path) -> std::io::Result<bool> {
    let path = dir.join(ROLE_FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            tr!("DEPLOYMENT_ROLE_UNREADABLE: {} は通常の役割ファイルではありません", "DEPLOYMENT_ROLE_UNREADABLE: {} is not a regular role file", path.display()),
        ));
    }
    let text = std::fs::read_to_string(&path)?;
    if text.trim().trim_start_matches('\u{feff}').trim() != "viewer" {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            tr!("DEPLOYMENT_ROLE_INVALID: {} の役割を確認できません", "DEPLOYMENT_ROLE_INVALID: cannot confirm the role of {}", path.display()),
        ));
    }
    Ok(true)
}

/// そのフォルダがビューアの配置か（役割ファイル、または標準のビューア配置先）。
pub fn is_viewer_dir(layout: &Layout, dir: &Path) -> std::io::Result<bool> {
    Ok(viewer_role(dir)? || same_executable(dir, &viewer_dir(layout)))
}

/// 2つのフォルダ（またはファイル）が同じか。Windowsは大文字小文字を区別しない。
pub fn same_dir(a: &Path, b: &Path) -> bool {
    same_executable(a, b)
}

/// 記録されたAgentの本体の配置先フォルダ。読めない記録を「Agent配置なし」にしない。
pub fn selected_agent_dir(layout: &Layout) -> std::io::Result<Option<PathBuf>> {
    Ok(selected_installed_exe(layout)?.and_then(|exe| exe.parent().map(Path::to_path_buf)))
}

/// このexeがビューアとして配置されたものか。ビューアのexeは `viewer` 以外のコマンドを受け付けない。
pub fn running_as_viewer() -> std::io::Result<bool> {
    let Some(dir) = std::env::current_exe()?.parent().map(Path::to_path_buf) else { return Ok(false) };
    if viewer_role(&dir)? {
        return Ok(true);
    }
    Ok(layout().is_ok_and(|l| same_executable(&dir, &viewer_dir(&l))))
}

fn check_agent_executable_role(layout: &Layout, exe: &Path) -> std::io::Result<()> {
    if let Some(dir) = exe.parent() {
        if is_viewer_dir(layout, dir)? {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, tr!(
                "INSTALLATION_IS_VIEWER: {} はビューアの配置を指しています。Agentの本体は `antmemory install`（runtime/bin）で配置し直してください", "INSTALLATION_IS_VIEWER: {} points at the viewer installation. Reinstall the agent binary with `antmemory install` (runtime/bin)", exe.display()
            )));
        }
    }
    Ok(())
}

/// 明示の配置記録が無いときに使う、標準の配置先。
pub fn installed_exe(layout: &Layout) -> PathBuf {
    layout.antmemory_root.join("runtime").join("bin").join(executable_name())
}

#[derive(Serialize, Deserialize)]
struct Installation {
    deployment: String,
    root: PathBuf,
    exe: PathBuf,
}

fn same_executable(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    #[cfg(windows)]
    {
        am_tools::workspace::same_root(&canon(a), &canon(b))
    }
    #[cfg(not(windows))]
    {
        canon(a) == canon(b)
    }
}

fn installation_path(layout: &Layout) -> PathBuf {
    runtime_dir(layout).join("installed-exe.json")
}

/// `install --to`を含む、最後に明示配置したexeだけを使う。
/// 壊れた記録や他deploymentの記録をdefault扱いせず、配置の取り違えを止める。
fn selected_installed_exe(layout: &Layout) -> std::io::Result<Option<PathBuf>> {
    let path = installation_path(layout);
    match std::fs::read(&path) {
        Ok(bytes) => {
            let installation: Installation =
                serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, format!("INSTALLATION_UNREADABLE: {}: {e}", path.display()))
                })?;
            if installation.deployment != deployment_id(layout)
                || !same_executable(&installation.root, &layout.antmemory_root)
                || !installation.exe.is_absolute()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    tr!(
                        "INSTALLATION_MISMATCH: {} はこの配置の記録ではありません。正しいrootでinstallをやり直してください", "INSTALLATION_MISMATCH: {} is not the record of this installation. Install again with the correct root",
                        path.display()
                    ),
                ));
            }
            check_agent_executable_role(layout, &installation.exe)?;
            if !installation.exe.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    tr!("INSTALLATION_MISSING: {} がありません。installをやり直してください", "INSTALLATION_MISSING: {} is missing. Install again", installation.exe.display()),
                ));
            }
            Ok(Some(installation.exe))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let default = installed_exe(layout);
            if default.is_file() {
                check_agent_executable_role(layout, &default)?;
                return Ok(Some(default));
            }
            // 旧Unix版のinstallは .exe を付けていた。明示記録が無い既存配置だけ引き継ぐ。
            #[cfg(unix)]
            {
                let old = layout.antmemory_root.join("runtime/bin/antmemory.exe");
                if old.is_file() {
                    check_agent_executable_role(layout, &old)?;
                    return Ok(Some(old));
                }
            }
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// exeの配置成功後だけ呼ぶ。記録できなければinstall側がexeの差替えを戻す。
pub fn record_installed_exe(layout: &Layout, exe: &Path) -> std::io::Result<()> {
    let exe = std::fs::canonicalize(exe)?;
    let installation = Installation { deployment: deployment_id(layout), root: std::fs::canonicalize(&layout.antmemory_root)?, exe };
    let path = installation_path(layout);
    std::fs::create_dir_all(runtime_dir(layout))?;
    let temp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), am_tools::ctx::new_id("install")));
    let result = (|| {
        let bytes = serde_json::to_vec_pretty(&installation).map_err(std::io::Error::other)?;
        let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() {
        std::fs::remove_file(&temp).ok();
    }
    result
}

/// `exe` が配置済みのexeか。同じrootを持つ開発のbuild（target/ など）は、配置済みではない。
/// 空（exeを送らない古いshim）は、これまでどおり配置済みとして扱う。
pub fn is_installed_exe(layout: &Layout, exe: &str) -> bool {
    if exe.is_empty() {
        return true;
    }
    selected_installed_exe(layout).ok().flatten().is_some_and(|installed| same_executable(Path::new(exe), &installed))
}

/// 旧daemonはexe欄を知らずstampだけでdrainするため、送信側も未配置buildの更新要求を抑える。
/// 実際のbuild情報はhello.buildに残し、stampは自動更新の要求としてだけ使う。
pub fn hello_stamp(layout: &Layout, exe: &str) -> u64 {
    if !exe.is_empty() && is_installed_exe(layout, exe) {
        build_stamp()
    } else {
        0
    }
}

/// daemonとして起動するexe。配置済みのexeがあればそれを使う。
/// 開発のbuildから接続しても、本番のdaemonを開発のexeで動かさない（再buildでexeを上書きできなくなる・未配置の版で本番の記憶を書く）。
fn daemon_exe(layout: &Layout) -> std::io::Result<PathBuf> {
    if let Some(installed) = selected_installed_exe(layout)? {
        return Ok(installed);
    }
    std::env::current_exe()
}

pub fn runtime_dir(layout: &Layout) -> PathBuf {
    layout.antmemory_root.join("runtime").join("v4")
}

pub fn daemon_log(layout: &Layout) -> PathBuf {
    runtime_dir(layout).join("daemon.log")
}

/// 自分の標準入出力を、起動するdaemonに継がせない。
/// 継がせると、clientがshim（やhook）の出力の終わりを受け取れず、終わったshimを待ち続ける。
fn no_inherit_stdio() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: 自分のプロセスの標準ハンドルの属性を変えるだけで、ハンドルは閉じない。
            unsafe {
                let h = GetStdHandle(which);
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }
}

fn spawn_daemon(layout: &Layout) -> anyhow::Result<()> {
    let dir = runtime_dir(layout);
    std::fs::create_dir_all(&dir)?;
    let executable = daemon_exe(layout)?;
    // 起動の排他。同時に起動されても、daemon自身もlockで1つに絞る。
    let lock = dir.join("spawn.lock");
    if let Ok(meta) = std::fs::metadata(&lock) {
        if meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|e| e < Duration::from_secs(10)) {
            return Ok(());
        }
    }
    let owner = format!("{}:{}", std::process::id(), am_tools::ctx::new_id("spawn"));
    std::fs::write(&lock, &owner)?;
    no_inherit_stdio();
    let mut cmd = std::process::Command::new(executable);
    cmd.arg("daemon")
        .env("ANT_MEMORY_ROOT", &layout.antmemory_root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    match cmd.spawn() {
        Ok(_) => Ok(()),
        Err(error) => {
            clear_failed_spawn_lock(&lock, &owner);
            Err(error.into())
        }
    }
}

fn clear_failed_spawn_lock(path: &Path, owner: &str) {
    if std::fs::read_to_string(path).ok().as_deref() == Some(owner) {
        std::fs::remove_file(path).ok();
    }
}

pub fn send_line(w: &mut impl Write, v: &impl Serialize) -> std::io::Result<()> {
    let mut s = serde_json::to_string(v).map_err(std::io::Error::other)?;
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()
}

pub fn read_line(r: &mut BufReader<impl std::io::Read>) -> std::io::Result<Option<String>> {
    let mut s = String::new();
    if r.read_line(&mut s)? == 0 {
        return Ok(None);
    }
    Ok(Some(s.trim_end_matches(['\n', '\r']).to_string()))
}

/// 1つの制御メッセージを送り、1行の返事を受け取る（hook・status・drain用）。
pub fn request(msg: &serde_json::Value, layout: &Layout, spawn: bool) -> anyhow::Result<serde_json::Value> {
    let connection = if spawn { connect_or_spawn(layout) } else { connect(layout).map_err(anyhow::Error::from) };
    let stream = match connection {
        Ok(stream) => stream,
        Err(error) => {
            #[cfg(unix)]
            if !spawn && matches!(msg["am"].as_str(), Some("status" | "drain")) {
                if let Some(why) = transport_upgrade_notice(layout)? {
                    if msg["am"] == "status" {
                        return Ok(
                            serde_json::json!({"am":"status", "reachable":false, "daemon_lock_held":true, "upgrade_required":true, "reason":why}),
                        );
                    }
                    anyhow::bail!(why);
                }
            }
            return Err(error);
        }
    };
    let mut msg = msg.clone();
    msg["deployment"] = serde_json::json!(deployment_id(layout));
    let (mut r, mut send) = split(stream);
    send_line(&mut send, &msg)?;
    let line = read_line(&mut r)?.ok_or_else(|| anyhow::anyhow!("{}", tr!("daemonが返事をせずに閉じた", "the daemon closed without replying")))?;
    Ok(serde_json::from_str(&line)?)
}

/// 明示installの完了後にだけ、現在のtransportへ一度停止を依頼する。
/// 途中版のdaemonはcustom配置の認定記録を知らないので、helloの更新判定だけには任せない。
/// daemon不在は正常。別deploymentの返答や停止拒否は成功として扱わない。
pub fn notify_installed(layout: &Layout) -> anyhow::Result<bool> {
    let status = match request(&serde_json::json!({ "am": "status" }), layout, false) {
        Ok(status) => status,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)) =>
        {
            return Ok(false)
        }
        Err(error) => return Err(error),
    };
    let matches_root = status["root"].as_str().is_some_and(|root| same_executable(Path::new(root), &layout.antmemory_root));
    anyhow::ensure!(
        status["am"] == "status" && status.get("ok") != Some(&serde_json::Value::Bool(false)) && matches_root,
        pick!("DAEMON_SWITCH_REFUSED: 配置先のdaemonだと確認できないので停止しません: {status}", "DAEMON_SWITCH_REFUSED: not stopping it, since it cannot be confirmed as the installed daemon: {status}")
    );
    let reply = request(&serde_json::json!({ "am": "drain" }), layout, false)?;
    anyhow::ensure!(
        reply["am"] == "drain_ok" && reply.get("ok") != Some(&serde_json::Value::Bool(false)),
        pick!("DAEMON_SWITCH_REFUSED: daemonは停止要求を受け付けませんでした: {reply}", "DAEMON_SWITCH_REFUSED: the daemon refused the stop request: {reply}")
    );
    Ok(true)
}

/// 親プロセスの連鎖（pid と exe名）。Windowsでは1回のPowerShellで取る。
pub fn parent_chain() -> serde_json::Value {
    // PowerShellの起動に約0.5秒かかるので、観測するときだけ取る（ANT_MEMORY_TRACE_PARENTS=1）。
    if !cfg!(windows) || std::env::var("ANT_MEMORY_TRACE_PARENTS").as_deref() != Ok("1") {
        return serde_json::json!([]);
    }
    let script = format!(
        "$id={};$o=@();for($i=0;$i -lt 5;$i++){{$p=Get-CimInstance Win32_Process -Filter \"ProcessId=$id\";if(-not $p){{break}};$o+=\"$($p.ProcessId) $($p.Name)\";if($p.ParentProcessId -eq $id){{break}};$id=$p.ParentProcessId}};$o -join \"`n\"",
        std::process::id()
    );
    let out = am_anchor::proc::silent("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let v: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| l.trim().split_once(' ').map(|(p, n)| serde_json::json!({ "pid": p.parse::<u64>().ok(), "exe": n })))
        .collect();
    serde_json::Value::Array(v)
}

/// named pipeの1接続。読む側と書く側を別のthreadで使えるよう、Arcで共有する。
#[derive(Clone)]
pub struct Pipe(pub std::sync::Arc<Stream>);

impl std::io::Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl std::io::Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        (&*self.0).write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        (&*self.0).flush()
    }
}

pub fn split(s: Stream) -> (BufReader<Pipe>, Pipe) {
    let p = Pipe(std::sync::Arc::new(s));
    (BufReader::new(p.clone()), p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_exe_replaces_the_daemon() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let installed = installed_exe(&layout);
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::write(&installed, b"exe").unwrap();
        let dev = d.path().join("target").join("release").join("antmemory.exe");
        std::fs::create_dir_all(dev.parent().unwrap()).unwrap();
        std::fs::write(&dev, b"exe").unwrap();
        assert!(is_installed_exe(&layout, &installed.display().to_string()));
        assert!(!is_installed_exe(&layout, &dev.display().to_string()), "同じrootの開発のbuildは本番のdaemonを入れ替えない");
        assert!(is_installed_exe(&layout, ""), "exeを送らない古いshimは従来どおり");
        assert_eq!(daemon_exe(&layout).unwrap(), installed, "配置済みのexeがあれば、daemonはそれで起動する");
    }

    #[test]
    fn uninstalled_shim_does_not_request_an_upgrade_from_a_legacy_daemon() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let installed = installed_exe(&layout);
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::write(&installed, b"old installed exe").unwrap();
        let dev = d.path().join("target/release").join(executable_name());
        std::fs::create_dir_all(dev.parent().unwrap()).unwrap();
        std::fs::write(&dev, b"newer uninstalled exe").unwrap();
        let stamp = hello_stamp(&layout, &dev.display().to_string());
        assert_eq!(stamp, 0);
        let legacy_stamp = 1;
        assert!(stamp <= legacy_stamp, "旧daemonはexe欄を知らずstampだけでdrainを決める");
        assert_eq!(hello_stamp(&layout, &installed.display().to_string()), build_stamp());
    }

    #[test]
    fn explicit_custom_installation_wins_over_the_old_default() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let default = installed_exe(&layout);
        let custom = d.path().join("custom bin").join(executable_name());
        for exe in [&default, &custom] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"exe").unwrap();
        }
        record_installed_exe(&layout, &custom).unwrap();
        assert_eq!(daemon_exe(&layout).unwrap(), std::fs::canonicalize(&custom).unwrap());
        assert!(is_installed_exe(&layout, &custom.display().to_string()));
        assert!(!is_installed_exe(&layout, &default.display().to_string()));
        assert_eq!(hello_stamp(&layout, &default.display().to_string()), 0);

        let copied = Layout { antmemory_root: d.path().join("other-deployment") };
        std::fs::create_dir_all(runtime_dir(&copied)).unwrap();
        std::fs::copy(installation_path(&layout), installation_path(&copied)).unwrap();
        assert!(daemon_exe(&copied).unwrap_err().to_string().contains("INSTALLATION_MISMATCH"));
        std::fs::remove_file(&custom).unwrap();
        assert!(daemon_exe(&layout).unwrap_err().to_string().contains("INSTALLATION_MISSING"));
    }

    #[test]
    fn invalid_installation_metadata_does_not_select_another_executable() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let installed = installed_exe(&layout);
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::write(&installed, b"old exe").unwrap();
        std::fs::create_dir_all(runtime_dir(&layout)).unwrap();
        std::fs::write(installation_path(&layout), b"{broken").unwrap();
        assert!(daemon_exe(&layout).unwrap_err().to_string().contains("INSTALLATION_UNREADABLE"));
        assert!(!is_installed_exe(&layout, &installed.display().to_string()));
    }

    #[test]
    fn installation_metadata_failures_leave_no_spawn_backoff_lock() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        std::fs::create_dir_all(runtime_dir(&layout)).unwrap();
        std::fs::write(installation_path(&layout), b"{broken").unwrap();
        assert!(spawn_daemon(&layout).unwrap_err().to_string().contains("INSTALLATION_UNREADABLE"));
        assert!(!runtime_dir(&layout).join("spawn.lock").exists());

        let exe = d.path().join(executable_name());
        std::fs::write(&exe, b"fixture").unwrap();
        record_installed_exe(&layout, &exe).unwrap();
        std::fs::remove_file(exe).unwrap();
        assert!(spawn_daemon(&layout).unwrap_err().to_string().contains("INSTALLATION_MISSING"));
        assert!(!runtime_dir(&layout).join("spawn.lock").exists());
    }

    #[test]
    fn viewer_deployment_is_never_the_agent_installation() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let viewer = viewer_dir(&layout).join(executable_name());
        let custom_viewer = d.path().join("my-viewer");
        for dir in [viewer.parent().unwrap(), custom_viewer.as_path()] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(executable_name()), b"exe").unwrap();
        }
        std::fs::write(custom_viewer.join(ROLE_FILE), "viewer\n").unwrap();
        assert!(is_viewer_dir(&layout, viewer.parent().unwrap()).unwrap(), "標準のビューア配置先");
        assert!(is_viewer_dir(&layout, &custom_viewer).unwrap(), "役割ファイルのある任意の配置先");
        assert!(!is_viewer_dir(&layout, installed_exe(&layout).parent().unwrap()).unwrap());
        // 以前のinstallがビューアを配置記録にしていても、Agentのdaemonとして起動しない。
        for exe in [viewer.clone(), custom_viewer.join(executable_name())] {
            record_installed_exe(&layout, &exe).unwrap();
            assert!(daemon_exe(&layout).unwrap_err().to_string().contains("INSTALLATION_IS_VIEWER"));
            assert!(!is_installed_exe(&layout, &exe.display().to_string()));
            assert_eq!(hello_stamp(&layout, &exe.display().to_string()), 0);
        }
    }

    #[test]
    fn unreadable_or_invalid_role_is_not_an_unmarked_agent_deployment() {
        let d = tempfile::tempdir().unwrap();
        let role = d.path().join(ROLE_FILE);
        std::fs::create_dir(&role).unwrap();
        assert!(viewer_role(d.path()).unwrap_err().to_string().contains("DEPLOYMENT_ROLE_UNREADABLE"));
        std::fs::remove_dir(&role).unwrap();
        std::fs::write(&role, b"unknown-role").unwrap();
        assert!(viewer_role(d.path()).unwrap_err().to_string().contains("DEPLOYMENT_ROLE_INVALID"));
        std::fs::write(&role, b"\xef\xbb\xbfviewer\r\n").unwrap();
        assert!(viewer_role(d.path()).unwrap());
    }

    #[test]
    fn spawn_failure_cleans_only_its_own_backoff_lock() {
        let d = tempfile::tempdir().unwrap();
        let lock = d.path().join("spawn.lock");
        std::fs::write(&lock, "another-spawn").unwrap();
        clear_failed_spawn_lock(&lock, "failed-spawn");
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "another-spawn");
        std::fs::write(&lock, "failed-spawn").unwrap();
        clear_failed_spawn_lock(&lock, "failed-spawn");
        assert!(!lock.exists());
    }

    fn installation_notification_exchange(wrong_root: bool, refuse_drain: bool) -> (anyhow::Result<bool>, Vec<serde_json::Value>) {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let listener = listen(&layout).unwrap();
        let expected = if wrong_root { 1 } else { 2 };
        let deployment = deployment_id(&layout);
        let root = if wrong_root { d.path().join("another-deployment") } else { d.path().to_path_buf() };
        let peer = std::thread::spawn(move || {
            let mut messages = Vec::new();
            for n in 0..expected {
                let stream = listener.accept().unwrap();
                let (mut reader, mut writer) = split(stream);
                let message: serde_json::Value = serde_json::from_str(&read_line(&mut reader).unwrap().unwrap()).unwrap();
                assert_eq!(message["deployment"], deployment);
                let reply = if n == 0 {
                    serde_json::json!({"am":"status", "root":root})
                } else if refuse_drain {
                    serde_json::json!({"am":"hello_err", "ok":false, "reason":"deployment mismatch"})
                } else {
                    serde_json::json!({"am":"drain_ok"})
                };
                messages.push(message);
                send_line(&mut writer, &reply).unwrap();
            }
            messages
        });
        let result = notify_installed(&layout);
        (result, peer.join().unwrap())
    }

    #[test]
    fn explicit_install_notifies_the_matching_daemon_once() {
        let (result, messages) = installation_notification_exchange(false, false);
        assert!(result.unwrap());
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["am"], "status");
        assert_eq!(messages[1]["am"], "drain");
    }

    #[test]
    fn explicit_install_does_not_drain_another_deployment_or_accept_a_refusal() {
        let (result, messages) = installation_notification_exchange(true, false);
        assert!(result.unwrap_err().to_string().contains("DAEMON_SWITCH_REFUSED"));
        assert_eq!(messages.len(), 1, "別rootのstatusへdrainを続けない");
        let (result, messages) = installation_notification_exchange(false, true);
        assert!(result.unwrap_err().to_string().contains("DAEMON_SWITCH_REFUSED"));
        assert_eq!(messages.len(), 2);
    }

    #[test]
    fn explicit_install_without_a_running_daemon_needs_no_spawn() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        assert!(!notify_installed(&layout).unwrap());
        assert!(!runtime_dir(&layout).join("spawn.lock").exists());
    }

    #[cfg(unix)]
    #[test]
    fn installed_executable_identity_is_case_sensitive_on_unix() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let installed = d.path().join("Bin/antmemory");
        let other = d.path().join("bin/antmemory");
        for file in [&installed, &other] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"exe").unwrap();
        }
        std::fs::create_dir_all(&layout.antmemory_root).unwrap();
        record_installed_exe(&layout, &installed).unwrap();
        assert!(!is_installed_exe(&layout, &other.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn legacy_unix_install_name_remains_usable_without_metadata() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let old = layout.antmemory_root.join("runtime/bin/antmemory.exe");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"legacy Unix exe").unwrap();
        assert_eq!(daemon_exe(&layout).unwrap(), old);
        assert!(is_installed_exe(&layout, &old.display().to_string()));
        assert_eq!(executable_name(), "antmemory");
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        let listener = listen(&layout).unwrap();
        let path = unix_socket_path(&layout).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
        drop(listener);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn old_abstract_daemon_requires_explicit_upgrade_without_legacy_rpc_fallback() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().to_path_buf() };
        std::fs::create_dir_all(runtime_dir(&layout)).unwrap();
        let lock = std::fs::OpenOptions::new().create_new(true).write(true).open(runtime_dir(&layout).join("daemon.lock")).unwrap();
        lock.lock().unwrap();
        let old_name = pipe_name(&layout).to_ns_name::<interprocess::local_socket::GenericNamespaced>().unwrap();
        let _old_listener = ListenerOptions::new().name(old_name).create_sync().unwrap();

        assert!(connect(&layout).is_err(), "通常接続を旧abstract socketへ戻さない");
        let status = request(&serde_json::json!({"am":"status"}), &layout, false).unwrap();
        assert_eq!(status["reachable"], false);
        assert_eq!(status["daemon_lock_held"], true);
        assert_eq!(status["upgrade_required"], true);
        assert!(status["reason"].as_str().unwrap().contains("旧exe"));
        assert!(request(&serde_json::json!({"am":"drain"}), &layout, false).unwrap_err().to_string().contains("DAEMON_UPGRADE_REQUIRED"));
        assert!(check_install_transition(&layout).unwrap_err().to_string().contains("DAEMON_UPGRADE_REQUIRED"));
        drop(lock);
        assert!(transport_upgrade_notice(&layout).unwrap().is_none());
    }
}
