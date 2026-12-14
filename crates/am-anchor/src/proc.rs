//! 子プロセス（git・powershell）を、画面にウィンドウを出さずに起動する。
//!
//! GUIのclient（Antigravity IDE など）の配下からコンソールのコマンドを起動すると、Windowsは
//! ウィンドウの枠を一瞬作って消す。検索や記録のたびに点滅するので、全ての子プロセスをここから作る。

use std::process::Command;

/// Collect a completed child's stdout without waiting for inherited pipes to close.
/// Process creation and filesystem scheduling are OS operations, so this is a best-effort
/// subprocess bound, not a wall-clock limit for the whole caller. Reaping a killed child
/// happens outside the caller's workspace lock. Anonymous-file capture needs no reader
/// thread; descendants keeping stdout open do not retain one after the call returns.
pub fn output_before_deadline(command: &mut Command, deadline: std::time::Instant) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Seek};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let timed_out = || std::io::Error::new(std::io::ErrorKind::TimedOut, "git observation deadline elapsed");
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    let mut capture = tempfile::tempfile()?;
    command.stdout(Stdio::from(capture.try_clone()?)).stderr(Stdio::null());
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    let mut child = command.spawn()?;
    let status = loop {
        if Instant::now() >= deadline {
            child.kill().ok();
            std::thread::spawn(move || { child.wait().ok(); });
            return Err(timed_out());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now()))),
            Err(error) => {
                child.kill().ok();
                std::thread::spawn(move || { child.wait().ok(); });
                return Err(error);
            }
        }
    };
    // Freeze the amount to read when the direct child exits. Later descendant
    // output is not part of this observation and cannot keep extending the read.
    let length = capture.metadata()?.len();
    capture.rewind()?;
    let mut stdout = Vec::new();
    capture.take(length).read_to_end(&mut stdout)?;
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    Ok(std::process::Output { status, stdout, stderr: Vec::new() })
}

pub fn silent(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_deadline_does_not_start_a_child() {
        let mut command = silent("antmemory-deliberately-missing-command");
        let error = output_before_deadline(&mut command, std::time::Instant::now()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn slow_child_is_stopped_without_waiting_for_its_full_duration() {
        let mut command = if cfg!(windows) {
            let mut c = silent("powershell.exe");
            c.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30"]);
            c
        } else {
            let mut c = silent("sh");
            c.args(["-c", "exec sleep 30"]);
            c
        };
        let started = std::time::Instant::now();
        let error = output_before_deadline(&mut command, started + std::time::Duration::from_millis(250)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "did not wait for the 30-second child");
    }

    #[test]
    fn completed_child_stdout_is_collected_exactly() {
        let expected = silent("git").arg("--version").output().unwrap();
        let mut command = silent("git");
        command.arg("--version");
        let output = output_before_deadline(&mut command, std::time::Instant::now() + std::time::Duration::from_secs(10)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, expected.stdout);
    }

    #[cfg(unix)]
    #[test]
    fn inherited_stdout_does_not_wait_for_a_grandchild() {
        let mut command = silent("sh");
        command.args(["-c", "sleep 3 & printf 'direct-output'"]);
        let output = output_before_deadline(&mut command, std::time::Instant::now() + std::time::Duration::from_secs(1)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"direct-output");
    }
}
