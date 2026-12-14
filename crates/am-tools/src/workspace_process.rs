//! 起動元の agy の引数だけを読む。別ウィンドウのプロセスから作業先を借りない。

// Windows でだけ parent_add_dirs から呼ぶ（ほかの OS では試験だけが使う）。Linux の clippy -D warnings で止まらないように。
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn add_dirs(args: &[String]) -> Vec<String> {
    let mut dirs = vec![];
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--add-dir" {
            if let Some(dir) = args.next().filter(|s| !s.starts_with('-')) { dirs.push(dir.clone()); }
        } else if let Some(dir) = arg.strip_prefix("--add-dir=").filter(|s| !s.is_empty()) {
            dirs.push(dir.to_string());
        }
    }
    dirs
}

#[cfg(windows)]
fn split_command_line(command: &str) -> Option<Vec<String>> {
    #[link(name = "shell32")]
    unsafe extern "system" { fn CommandLineToArgvW(command: *const u16, count: *mut i32) -> *mut *mut u16; }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn LocalFree(memory: *mut std::ffi::c_void) -> *mut std::ffi::c_void; }
    let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    // CommandLineToArgvW owns one allocation; copy each terminated argument, then free once.
    unsafe {
        let argv = CommandLineToArgvW(wide.as_ptr(), &mut count);
        if argv.is_null() { return None; }
        let mut args = vec![];
        for i in 0..count as usize {
            let arg = *argv.add(i);
            let mut len = 0;
            while *arg.add(len) != 0 { len += 1; }
            args.push(String::from_utf16_lossy(std::slice::from_raw_parts(arg, len)));
        }
        LocalFree(argv.cast());
        Some(args)
    }
}

pub(super) fn parent_add_dirs() -> Vec<String> {
    #[cfg(windows)]
    {
        let script = format!(r#"
$ErrorActionPreference = 'Stop'
$taskPid = {}
for ($depth = 0; $depth -lt 8; $depth++) {{
    $process = Get-CimInstance Win32_Process -Filter "ProcessId=$taskPid"
    if (-not $process) {{ break }}
    if ($process.Name -ieq 'agy.exe') {{
        [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
        ConvertTo-Json -Compress -InputObject ([string]$process.CommandLine)
        break
    }}
    if ($process.ParentProcessId -eq $taskPid) {{ break }}
    $taskPid = $process.ParentProcessId
}}
"#, std::process::id());
        let result = am_anchor::proc::silent("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script]).output();
        if let Ok(out) = result {
            if out.status.success() {
                if let Ok(command) = serde_json::from_slice::<String>(&out.stdout) {
                    if let Some(args) = split_command_line(&command) { return add_dirs(&args); }
                }
            }
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn add_dir_flags_ignore_prompt_text_and_keep_all_directories() {
        let args = ["agy.exe", "-p", "please use --add-dir F:/wrong", "--add-dir=F:/one", "--add-dir", "F:/two words"];
        assert_eq!(add_dirs(&args.map(String::from)), ["F:/one", "F:/two words"]);
    }
    #[cfg(windows)]
    #[test]
    fn windows_quotes_and_non_ascii_paths() {
        let args = split_command_line(r#""C:\Program Files\agy.exe" -p "--add-dir F:\wrong" --add-dir="F:\制作 場" --add-dir F:\project"#).unwrap();
        assert_eq!(add_dirs(&args), [r"F:\制作 場", r"F:\project"]);
    }
}
