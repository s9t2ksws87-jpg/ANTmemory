//! 取手を現物と照合する（設計案v2 §3.5の手順）。読むだけで、何も書かない。
//!
//! 1. 記録した場所にある
//! 2. 無ければ、最後にそのパスを触ったcommitで改名・移動を辿る
//! 3. 辿れなければ、消える直前の中身（blob）と同じファイルを今の索引から探す
//!    （まだcommitしていない移動も拾うため、同じ名前の未追跡ファイルも中身で照合する）
//! 4. それも無ければ、gitの履歴から記録時の版を読めるかを確かめる

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use am_domain::{Anchor, AnchorStatus};

const MAX_RENAME_HOPS: u32 = 5;

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub struct Resolver {
    root: PathBuf,
    git: bool,
    /// 今の索引（HEADの作業ツリーに登録されたファイル）の blob → パス。
    index_by_blob: HashMap<String, Vec<String>>,
    /// パス → blob（今の索引）。
    index_by_path: HashMap<String, String>,
    rename_cache: HashMap<String, Vec<(String, String)>>,
    path_cache: HashMap<String, AnchorStatus>,
    /// 未追跡（.gitignoreで除外されない）ファイルのファイル名 → パス。必要になった時に一度だけ読む。
    untracked_by_name: Option<HashMap<String, Vec<String>>>,
    index_ready: bool,
    /// 履歴の照合（gitの子プロセス）を始めてよい期限。過ぎたら未照合として返す（呼出し元のlockを長く持たない）。
    deadline: Option<std::time::Instant>,
}

/// 期限で履歴の照合を省いたときの理由。
#[allow(non_snake_case)]
pub fn SKIPPED_FOR_TIME() -> &'static str {
    pick!("履歴の照合は時間の上限で省いた（read_context で個別に確かめる）", "history check skipped at the time limit (check each with read_context)")
}

fn run_git(root: &Path, args: &[&str], deadline: Option<std::time::Instant>) -> Result<Option<String>, ()> {
    let mut command = crate::proc::silent("git");
    command.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "--no-pager", "-C"]).arg(root).args(args);
    let output = match deadline {
        Some(deadline) => crate::proc::output_before_deadline(&mut command, deadline),
        None => command.output(),
    };
    let out = match output {
        Ok(out) => out,
        Err(e) if deadline.is_some() && e.kind() == std::io::ErrorKind::TimedOut => return Err(()),
        Err(_) => return Ok(None),
    };
    if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
        return Err(());
    }
    if !out.status.success() {
        return Ok(None);
    }
    Ok(String::from_utf8(out.stdout).ok())
}

impl Resolver {
    pub fn new(root: &Path) -> Resolver {
        Self::new_with_deadline(root, None)
    }

    pub fn new_with_deadline(root: &Path, deadline: Option<std::time::Instant>) -> Resolver {
        let mut resolver = Resolver {
            root: root.to_path_buf(), git: false, index_by_blob: HashMap::new(), index_by_path: HashMap::new(),
            rename_cache: HashMap::new(), path_cache: HashMap::new(), untracked_by_name: None, index_ready: false, deadline,
        };
        // A timed-out initial index is deferred, not a cached "not a git repository".
        resolver.initialize_index().ok();
        resolver
    }

    fn initialize_index(&mut self) -> Result<(), ()> {
        if self.index_ready {
            return Ok(());
        }
        self.git = run_git(&self.root, &["rev-parse", "--is-inside-work-tree"], self.deadline)?.is_some_and(|s| s.trim() == "true");
        let mut index_by_blob: HashMap<String, Vec<String>> = HashMap::new();
        let mut index_by_path = HashMap::new();
        if self.git {
            // -z：日本語のパスを引用符やエスケープなしで受け取る。
            if let Some(out) = run_git(&self.root, &["-c", "core.quotepath=false", "ls-files", "-s", "-z"], self.deadline)? {
                for entry in out.split('\0').filter(|e| !e.is_empty()) {
                    if self.out_of_time() {
                        return Err(());
                    }
                    // "<mode> <blob> <stage>\t<path>"
                    if let Some((meta, path)) = entry.split_once('\t') {
                        if let Some(blob) = meta.split(' ').nth(1) {
                            index_by_blob.entry(blob.to_string()).or_default().push(path.to_string());
                            index_by_path.insert(path.to_string(), blob.to_string());
                        }
                    }
                }
            }
        }
        self.index_by_blob = index_by_blob;
        self.index_by_path = index_by_path;
        self.index_ready = true;
        Ok(())
    }

    /// 履歴の照合を始めてよい期限を決める（None で無制限）。今そこにあるかの確認は期限に関係なく行う。
    pub fn set_deadline(&mut self, deadline: Option<std::time::Instant>) {
        self.deadline = deadline;
    }

    fn out_of_time(&self) -> bool {
        self.deadline.is_some_and(|d| std::time::Instant::now() >= d)
    }

    pub fn is_git(&self) -> bool {
        self.git
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 今のgit indexにある、そのパスのblob。
    pub fn index_blob(&mut self, path: &str) -> Option<&str> {
        self.initialize_index().ok()?;
        self.index_by_path.get(path).map(|s| s.as_str())
    }

    pub fn index_ready(&self) -> bool {
        self.index_ready
    }

    pub fn resolve(&mut self, anchor: &Anchor) -> AnchorStatus {
        match anchor {
            Anchor::File { path, external: true, .. } => {
                if Path::new(path).exists() {
                    AnchorStatus::Present { blob: None }
                } else {
                    AnchorStatus::Missing { reason: pick!("workspaceの外のパスで、記録した場所に無い", "a path outside the workspace, not where it was recorded").into() }
                }
            }
            Anchor::File { path, external: false, .. } => {
                // resolverの索引は短時間再利用するが、今そこにあるかは毎回見る。
                if self.root.join(path).exists() {
                    return AnchorStatus::Present { blob: self.index_by_path.get(path).cloned() };
                }
                if let Some(s) = self.path_cache.get(path) {
                    let still_valid = match s {
                        AnchorStatus::Present { .. } => false,
                        AnchorStatus::Moved { to, .. } => self.root.join(to).exists(),
                        AnchorStatus::SameContentAt { paths, blob } => paths.iter().all(|p| self.matches_blob(p, blob)),
                        _ => true,
                    };
                    if still_valid { return s.clone(); }
                }
                let s = self.resolve_path(path);
                // 時間で省いた結果は覚えない（次の呼出しで照合する）。
                if !matches!(&s, AnchorStatus::NotChecked { .. }) {
                    self.path_cache.insert(path.clone(), s.clone());
                }
                s
            }
            Anchor::Commit { sha, .. } => {
                if self.initialize_index().is_err() {
                    return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() };
                }
                if !self.git {
                    return AnchorStatus::NotChecked { reason: pick!("workspaceがgit管理外", "the workspace is not under git").into() };
                }
                if self.out_of_time() {
                    return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() };
                }
                let spec = format!("{sha}^{{commit}}");
                match run_git(&self.root, &["rev-parse", "--verify", "--quiet", &spec], self.deadline) {
                    Ok(Some(full)) => AnchorStatus::Present { blob: Some(full.trim().to_string()) },
                    Ok(None) => AnchorStatus::Missing { reason: pick!("このworkspaceのrepoに、そのcommitが無い", "this workspace\'s repo does not have that commit").into() },
                    Err(()) => AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
                }
            }
            Anchor::Conversation { .. } => AnchorStatus::NotChecked { reason: pick!("会話ログの照合はS4で行う", "conversation logs are checked in S4").into() },
            Anchor::Url { .. } => AnchorStatus::NotChecked { reason: pick!("URLは取得しない", "URLs are not fetched").into() },
            Anchor::Opaque { .. } => AnchorStatus::NotChecked { reason: pick!("取手として解釈できない文字列", "a string that cannot be read as a handle").into() },
        }
    }

    fn resolve_path(&mut self, path: &str) -> AnchorStatus {
        if self.root.join(path).exists() {
            return AnchorStatus::Present { blob: self.index_by_path.get(path).cloned() };
        }
        if self.initialize_index().is_err() {
            return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() };
        }
        if !self.git {
            return AnchorStatus::Missing { reason: pick!("記録した場所に無く、workspaceがgit管理外", "not where it was recorded, and the workspace is not under git").into() };
        }

        let mut current = path.to_string();
        let mut hops = 0;
        loop {
            if self.out_of_time() {
                return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() };
            }
            let last = match run_git(&self.root, &["log", "--all", "-n1", "--format=%H", "--", &current], self.deadline) {
                Ok(last) => last.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                Err(()) => return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
            };
            let Some(last) = last else {
                return if hops == 0 {
                    AnchorStatus::Missing { reason: pick!("記録した場所に無く、gitの履歴にも無い", "not where it was recorded, and not in the git history").into() }
                } else {
                    AnchorStatus::Missing { reason: tr!("改名を{hops}回辿った先 {current} が履歴に無い", "after following {hops} renames, {current} is not in the history") }
                };
            };

            let renamed = match self.renamed_in(&last, &current) {
                Ok(to) => to,
                Err(()) => return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
            };
            if let Some(to) = renamed {
                hops += 1;
                if self.root.join(&to).exists() {
                    return AnchorStatus::Moved { to, via_commit: last, hops };
                }
                if hops >= MAX_RENAME_HOPS {
                    return AnchorStatus::Missing { reason: tr!("改名を{hops}回辿っても現物に届かない（最後: {to}）", "{hops} renames followed without reaching the file (last: {to})") };
                }
                current = to;
                continue;
            }

            // 改名ではなく削除だった。消える直前の中身を探す。
            let before = format!("{last}^:{current}");
            let at = format!("{last}:{current}");
            let (blob, version_commit) = match run_git(&self.root, &["rev-parse", "--verify", "--quiet", &before], self.deadline) {
                Ok(Some(b)) => (b.trim().to_string(), format!("{last}^")),
                Err(()) => return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
                Ok(None) => match run_git(&self.root, &["rev-parse", "--verify", "--quiet", &at], self.deadline) {
                    Ok(Some(b)) => (b.trim().to_string(), last.clone()),
                    Err(()) => return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
                    Ok(None) => {
                        return AnchorStatus::Missing { reason: tr!("{last} の前後どちらにも中身が無い", "no content before or after {last}") };
                    }
                },
            };
            if let Some(paths) = self.index_by_blob.get(&blob) {
                let paths: Vec<String> = paths.iter().filter(|p| self.matches_blob(p, &blob)).cloned().collect();
                if !paths.is_empty() { return AnchorStatus::SameContentAt { paths, blob }; }
            }
            // commit前の移動（mvしただけ）。移動先はまだ索引に無いので、同じ名前の未追跡ファイルを中身で確かめる。
            let paths = match self.untracked_same_content(&current, &blob) {
                Ok(p) => p,
                Err(()) => return AnchorStatus::NotChecked { reason: SKIPPED_FOR_TIME().into() },
            };
            if !paths.is_empty() {
                return AnchorStatus::SameContentAt { paths, blob };
            }
            return AnchorStatus::RecoverableFromGit { commit: version_commit, path: current };
        }
    }

    /// `path` と同じファイル名で、中身が `blob` と同じ未追跡ファイル。名前が同じでも中身が違えば数えない。
    fn untracked_same_content(&mut self, path: &str, blob: &str) -> Result<Vec<String>, ()> {
        if self.untracked_by_name.is_none() {
            let out = run_git(&self.root, &["-c", "core.quotepath=false", "ls-files", "--others", "--exclude-standard", "-z"], self.deadline)?
                .unwrap_or_default();
            let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
            for p in out.split('\0').filter(|p| !p.is_empty()) {
                by_name.entry(file_name(p).to_string()).or_default().push(p.to_string());
            }
            self.untracked_by_name = Some(by_name);
        }
        let candidates = self.untracked_by_name.as_ref().and_then(|m| m.get(file_name(path))).cloned().unwrap_or_default();
        Ok(candidates.into_iter().filter(|p| p != path && self.matches_blob(p, blob)).collect())
    }

    fn matches_blob(&self, path: &str, blob: &str) -> bool {
        std::fs::read(self.root.join(path)).is_ok_and(|bytes| crate::capture::git_blob_sha(&bytes) == blob)
    }

    /// そのcommitで `path` が改名されていれば、新しいパスを返す。
    fn renamed_in(&mut self, commit: &str, path: &str) -> Result<Option<String>, ()> {
        if !self.rename_cache.contains_key(commit) {
            let out = run_git(
                &self.root,
                &["-c", "core.quotepath=false", "show", "-M", "--name-status", "-z", "--format=", commit],
                self.deadline,
            )?.unwrap_or_default();
            // -z では "R100\0old\0new\0" のように並ぶ。
            let mut pairs = Vec::new();
            let mut it = out.split('\0').filter(|s| !s.is_empty());
            while let Some(status) = it.next() {
                if self.out_of_time() {
                    return Err(());
                }
                if status.starts_with('R') || status.starts_with('C') {
                    if let (Some(old), Some(new)) = (it.next(), it.next()) {
                        if status.starts_with('R') {
                            pairs.push((old.to_string(), new.to_string()));
                        }
                    }
                } else {
                    it.next();
                }
            }
            self.rename_cache.insert(commit.to_string(), pairs);
        }
        Ok(self.rename_cache[commit].iter().find(|(old, _)| old == path).map(|(_, new)| new.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        git(d.path(), &["init", "-q"]);
        git(d.path(), &["config", "user.email", "t@example.com"]);
        git(d.path(), &["config", "user.name", "t"]);
        std::fs::create_dir_all(d.path().join("doc")).unwrap();
        std::fs::write(d.path().join("doc/計画.md"), "# 計画\n中身\n").unwrap();
        std::fs::write(d.path().join("doc/消す.md"), "消える中身\n").unwrap();
        std::fs::write(d.path().join("doc/複製元.md"), "同じ中身\n").unwrap();
        git(d.path(), &["add", "."]);
        git(d.path(), &["commit", "-qm", "init"]);
        d
    }

    fn file(p: &str) -> Anchor {
        Anchor::File { path: p.into(), external: false, locator: None, commit: None }
    }

    #[test]
    fn current_location_is_rechecked_while_index_is_cached() {
        let d = tempfile::tempdir().unwrap();
        let mut r = Resolver::new(d.path());
        let p = d.path().join("memo.md");
        assert!(matches!(r.resolve(&file("memo.md")), AnchorStatus::Missing { .. }));
        std::fs::write(&p, "memo").unwrap();
        assert!(matches!(r.resolve(&file("memo.md")), AnchorStatus::Present { .. }));
        std::fs::remove_file(&p).unwrap();
        assert!(matches!(r.resolve(&file("memo.md")), AnchorStatus::Missing { .. }));
    }

    #[test]
    fn present_moved_recoverable() {
        let d = repo();
        std::fs::create_dir_all(d.path().join("archive")).unwrap();
        git(d.path(), &["mv", "doc/計画.md", "archive/計画.md"]);
        git(d.path(), &["rm", "-q", "doc/消す.md"]);
        git(d.path(), &["commit", "-qm", "archive"]);

        let mut r = Resolver::new(d.path());
        assert!(matches!(r.resolve(&file("doc/複製元.md")), AnchorStatus::Present { blob: Some(_) }));
        match r.resolve(&file("doc/計画.md")) {
            AnchorStatus::Moved { to, hops, .. } => {
                assert_eq!(to, "archive/計画.md");
                assert_eq!(hops, 1);
            }
            other => panic!("{other:?}"),
        }
        match r.resolve(&file("doc/消す.md")) {
            AnchorStatus::RecoverableFromGit { path, .. } => assert_eq!(path, "doc/消す.md"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(r.resolve(&file("doc/無い.md")), AnchorStatus::Missing { .. }));
    }

    #[test]
    fn history_tracing_stops_at_the_deadline_without_caching() {
        let d = repo();
        std::fs::create_dir_all(d.path().join("archive")).unwrap();
        git(d.path(), &["mv", "doc/計画.md", "archive/計画.md"]);
        git(d.path(), &["commit", "-qm", "archive"]);
        let mut r = Resolver::new(d.path());
        // 期限を過ぎていても、今そこにあるかは確かめる。
        r.set_deadline(Some(std::time::Instant::now()));
        assert!(matches!(r.resolve(&file("doc/複製元.md")), AnchorStatus::Present { .. }));
        // 履歴を辿る照合は省き、未照合として返す。
        match r.resolve(&file("doc/計画.md")) {
            AnchorStatus::NotChecked { reason } => assert_eq!(reason, SKIPPED_FOR_TIME()),
            other => panic!("{other:?}"),
        }
        assert!(matches!(r.resolve(&Anchor::Commit { sha: "abcdef1".into(), repo: None }), AnchorStatus::NotChecked { .. }));
        // 省いた結果は覚えず、期限が無ければ次は辿る。
        r.set_deadline(None);
        assert!(matches!(r.resolve(&file("doc/計画.md")), AnchorStatus::Moved { .. }));
    }

    #[test]
    fn cold_index_deadline_is_retried_instead_of_remembered_as_not_git() {
        let d = repo();
        std::fs::create_dir_all(d.path().join("archive")).unwrap();
        git(d.path(), &["mv", "doc/計画.md", "archive/計画.md"]);
        git(d.path(), &["commit", "-qm", "archive"]);
        let mut r = Resolver::new_with_deadline(d.path(), Some(std::time::Instant::now()));
        assert!(!r.index_ready);
        assert!(matches!(r.resolve(&file("doc/複製元.md")), AnchorStatus::Present { .. }));
        assert!(matches!(r.resolve(&file("doc/計画.md")), AnchorStatus::NotChecked { .. }));
        assert!(r.path_cache.is_empty());
        r.set_deadline(None);
        assert!(matches!(r.resolve(&file("doc/計画.md")), AnchorStatus::Moved { .. }));
        assert!(r.index_ready);
    }

    #[test]
    fn same_content_elsewhere() {
        let d = repo();
        std::fs::write(d.path().join("doc/写し.md"), "同じ中身\n").unwrap();
        git(d.path(), &["add", "."]);
        git(d.path(), &["commit", "-qm", "copy"]);
        // 写しを残して元を消す。rename検出が働かないよう、別のcommitで消す。
        git(d.path(), &["rm", "-q", "doc/複製元.md"]);
        git(d.path(), &["commit", "-qm", "remove original"]);

        let mut r = Resolver::new(d.path());
        match r.resolve(&file("doc/複製元.md")) {
            AnchorStatus::SameContentAt { paths, .. } => assert_eq!(paths, vec!["doc/写し.md".to_string()]),
            other => panic!("{other:?}"),
        }
        // 索引のblobが同じでも、作業ツリーが変わった後は「同じ内容」と断定しない。
        std::fs::write(d.path().join("doc/写し.md"), "書き換えた内容").unwrap();
        assert!(matches!(r.resolve(&file("doc/複製元.md")), AnchorStatus::RecoverableFromGit { .. }));
    }

    #[test]
    fn uncommitted_move_is_found_by_name_and_content() {
        // 実利用の部屋の実例：docs/X/ を docs/archive/X/ へmvしただけで、commitしていない。
        let d = repo();
        std::fs::create_dir_all(d.path().join("archive/doc")).unwrap();
        std::fs::rename(d.path().join("doc/計画.md"), d.path().join("archive/doc/計画.md")).unwrap();
        // 同じ名前でも中身が違う未追跡ファイルは移動先と見なさない。
        std::fs::create_dir_all(d.path().join("other")).unwrap();
        std::fs::write(d.path().join("other/計画.md"), "別の計画\n").unwrap();
        let mut r = Resolver::new(d.path());
        match r.resolve(&file("doc/計画.md")) {
            AnchorStatus::SameContentAt { paths, .. } => assert_eq!(paths, vec!["archive/doc/計画.md".to_string()]),
            other => panic!("{other:?}"),
        }
        // 移動先で書き換えたら、もう同じ中身とは言わない（記録時の版はgitから読める）。
        let mut r = Resolver::new(d.path());
        std::fs::write(d.path().join("archive/doc/計画.md"), "移した後に書き換え\n").unwrap();
        assert!(matches!(r.resolve(&file("doc/計画.md")), AnchorStatus::RecoverableFromGit { .. }));
        // .gitignoreで除外した場所は探さない。
        std::fs::write(d.path().join(".gitignore"), "ignored/\n").unwrap();
        std::fs::create_dir_all(d.path().join("ignored")).unwrap();
        std::fs::write(d.path().join("ignored/消す.md"), "消える中身\n").unwrap();
        std::fs::remove_file(d.path().join("doc/消す.md")).unwrap();
        let mut r = Resolver::new(d.path());
        assert!(matches!(r.resolve(&file("doc/消す.md")), AnchorStatus::RecoverableFromGit { .. }));
    }
}
