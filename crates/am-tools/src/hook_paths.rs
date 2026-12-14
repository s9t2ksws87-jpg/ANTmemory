//! 成功を観測できたfile toolだけを取手へ結ぶ。任意のshellプログラムの副作用は推測しない。
use crate::hooks::HookEvent;
use serde_json::Value;

fn response(ev: &HookEvent) -> Value {
    match &ev.tool_response {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| ev.tool_response.clone()),
        v => v.clone(),
    }
}

pub fn completed(ev: &HookEvent) -> Vec<(bool, String)> {
    if ev.event != "PostToolUse" || ev.error.as_ref().is_some_and(|e| !e.is_empty()) {
        return vec![];
    }
    let r = response(ev);
    if r["isError"] == true || r["is_error"] == true || r["success"] == false {
        return vec![];
    }
    for key in ["exit_code", "exitCode"] {
        if r.get(key).is_some_and(|v| !v.is_null() && v.as_i64() != Some(0)) {
            return vec![];
        }
    }
    let tool = ev.tool_name.as_deref().unwrap_or("");
    let input = &ev.tool_input;
    let path = |keys: &[&str]| keys.iter().find_map(|k| input.get(k).and_then(Value::as_str)).filter(|p| !p.is_empty());
    let action = match tool {
        "Read" | "read_file" | "view_file" | "view_image" | "mcp__filesystem__read_file" | "mcp__filesystem__read_text_file" => Some((false, path(&["file_path", "AbsolutePath", "Path", "path"]))),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "write_file" | "edit_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
            Some((true, path(&["file_path", "notebook_path", "TargetFile", "Path", "path"])))
        }
        _ => None,
    };
    if let Some((edited, path)) = action {
        return path.map(|p| vec![(edited, resolve_input_path(ev, p))]).unwrap_or_default();
    }
    if tool == "apply_patch" {
        let rendered = r.as_str().or_else(|| r["output"].as_str()).or_else(|| r["content"][0]["text"].as_str()).unwrap_or("");
        if !rendered.trim_start().starts_with("Success. Updated the following files:") {
            return vec![];
        }
        let Some(patch) = input.get("command").or_else(|| input.get("patch")).and_then(Value::as_str) else {
            return vec![];
        };
        return patch
            .lines()
            .filter_map(|line| {
                ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "*** Move to: "]
                    .iter()
                    .find_map(|prefix| line.strip_prefix(prefix))
            })
            .map(|path| (true, resolve_input_path(ev, path)))
            .collect();
    }
    if matches!(tool, "Bash" | "run_command") {
        // 非同期開始や失敗は読んだ実績にしない。Antigravityのrun_commandは結果が無いため対象外。
        let rendered = r.as_str().unwrap_or("");
        let success = r["exit_code"].as_i64() == Some(0)
            || r["exitCode"].as_i64() == Some(0)
            || rendered
                .lines()
                .take_while(|l| l.trim() != "Output:")
                .any(|l| matches!(l.trim(), "Process exited with code 0" | "Process exit code: 0"));
        if !success {
            return vec![];
        }
        let Some(cmd) = input.get("command").and_then(Value::as_str) else { return vec![] };
        return simple_read_paths(cmd).into_iter().map(|p| (false, resolve_input_path(ev, &p))).collect();
    }
    vec![]
}

fn resolve_input_path(ev: &HookEvent, path: &str) -> String {
    let p = std::path::Path::new(path);
    if p.is_absolute() || path.as_bytes().get(1) == Some(&b':') {
        return path.into();
    }
    let cwd = ev
        .tool_input
        .get("workdir")
        .or_else(|| ev.tool_input.get("cwd"))
        .and_then(Value::as_str)
        .or(ev.cwd.as_deref());
    cwd.map(|c| std::path::Path::new(c).join(path).display().to_string()).unwrap_or_else(|| path.into())
}

/// 制御構文も展開も無いcat/Get-Content/rtk readだけ。成功した任意PythonをReadとみなさない。
fn simple_read_paths(command: &str) -> Vec<String> {
    if command.contains([';', '|', '&', '<', '>', '$', '`', '\n', '\r', '*', '?']) {
        return vec![];
    }
    let mut words = vec![];
    let mut word = String::new();
    let mut quote = None;
    for c in command.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if quote.is_some() {
        return vec![];
    }
    if !word.is_empty() {
        words.push(word);
    }
    let rtk = words.first().is_some_and(|w| w == "rtk");
    if rtk {
        words.remove(0);
    }
    if rtk && words.first().is_some_and(|w| w == "proxy") {
        words.remove(0);
    }
    if !words
        .first()
        .is_some_and(|w| ["cat", "get-content"].contains(&w.to_lowercase().as_str()) || (rtk && w == "read"))
    {
        return vec![];
    }
    words.remove(0);
    let mut paths = vec![];
    let mut it = words.into_iter();
    while let Some(w) = it.next() {
        match w.to_lowercase().as_str() {
            "-raw" | "-literalpath" | "-path" | "--" | "-n" => {}
            "-encoding" => {
                if it.next().is_none() {
                    return vec![];
                }
            }
            _ if w.starts_with('-') => return vec![],
            _ => paths.push(w),
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn output_text_is_not_a_success_signal_and_relative_paths_use_tool_cwd() {
        let mut e = HookEvent {
            client: "codex".into(),
            event: "PostToolUse".into(),
            session_id: "s".into(),
            cwd: Some("F:/repo".into()),
            source: None,
            tool_name: Some("Bash".into()),
            tool_input: json!({"command":"rtk read 'a b.md'", "workdir":"F:/repo/sub"}),
            tool_response: json!("Process exited with code 1\nOutput:\nProcess exited with code 0"),
            error: None,
        };
        assert!(completed(&e).is_empty());
        e.tool_response = json!({"exit_code":0});
        assert_eq!(completed(&e)[0].1.replace('\\', "/"), "F:/repo/sub/a b.md");
        e.tool_response = json!({"exit_code":null,"session_id":42});
        assert!(completed(&e).is_empty());
        e.tool_name = Some("apply_patch".into());
        e.tool_input = json!({"command":"*** Update File: a.md"});
        e.tool_response = json!("Failed to find expected lines:\nSuccess. Updated the following files:");
        assert!(completed(&e).is_empty());
        e.tool_response = json!({"output":"Success. Updated the following files:\nM a.md"});
        assert_eq!(completed(&e).len(), 1);
    }
    #[test]
    fn recognizes_literal_reads_without_interpreting_programs() {
        assert_eq!(simple_read_paths("rtk proxy Get-Content -LiteralPath 'doc/a b.md' -Raw"), vec!["doc/a b.md"]);
        assert_eq!(simple_read_paths("rtk read doc/a.md"), vec!["doc/a.md"]);
        for s in [
            "echo cat doc/a.md",
            "cat a.md; echo ok",
            "cat *.md",
            "python -c 'if False: open(\"a.md\")'",
            "cat $file",
            "cat 'unterminated",
        ] {
            assert!(simple_read_paths(s).is_empty(), "{s}");
        }
    }
}
