//! clientが終わったのにstdinの書き口が他のプロセスに残る（Windowsのhandle継承）と、
//! shimはEOFを受け取れず残り続けた。親の終了でshimが終わることを、同じ状況を作って確かめる。
#![cfg(windows)]

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn shim_exits_when_its_parent_dies_even_if_stdin_stays_open() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("antmemory");
    for d in ["stores", "runtime"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    // 中間の親（cmd）がshimを起動する。stdinの書き口はこの試験が持ち続ける＝親が死んでもEOFにならない。
    let mut parent = Command::new("cmd")
        .args(["/d", "/c"])
        .arg(env!("CARGO_BIN_EXE_antmemory"))
        .arg("serve")
        .current_dir(&project)
        .env("ANT_MEMORY_ROOT", &root)
        .env("ANT_MEMORY_WORKSPACE", &project)
        .env("ANT_MEMORY_PIPE", format!("orphan-shim-test-{}", std::process::id()))
        .env_remove("ANT_MEMORY_PARENT_WATCH")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _stdin_kept_open = parent.stdin.take().unwrap();
    let mut err = parent.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // stderrの書き口はshimも持つ。shimが終わるまでEOFにならない。
        let mut s = String::new();
        err.read_to_string(&mut s).ok();
        tx.send(s).ok();
    });
    std::thread::sleep(Duration::from_millis(1500));
    parent.kill().unwrap();
    parent.wait().unwrap();
    let out = rx.recv_timeout(Duration::from_secs(15)).expect("親が終わった後もshimが残った");
    assert!(out.contains("起動したclientが終わった"), "{out}");
}
