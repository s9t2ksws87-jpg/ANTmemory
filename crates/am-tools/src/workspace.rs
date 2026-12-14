//! workspaceの解決。v3のランチャー（bin/ant-memory.mjs）と同じ規則で、同じregistryを使う。
//!
//!   1. ANT_MEMORY_WORKSPACE（絶対パス or 名前）
//!   2. 作業フォルダの .antmemory-workspace（別の作業場所から同じ記憶を使う参照）
//!   3. cwdから上へ辿って目印（.git / CLAUDE.md など）を探す
//!   4. 環境変数のヒント（IDEから起動された場合）
//!   5. Antigravity IDE の workspaceStorage
//!   6. どれも無ければ _shared

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha1::Digest as _;

#[path = "workspace_process.rs"]
mod process;

const MARKERS: &[&str] = &[".git", "CLAUDE.md", "AGENTS.md", "GEMINI.md", ".agents", ".claude", "package.json", "pyproject.toml", "Cargo.toml", "go.mod"];
const ENV_HINTS: &[&str] =
    &["VSCODE_WORKSPACE_FOLDER", "WORKSPACE_FOLDER", "WORKSPACE_ROOT", "PROJECT_ROOT", "ANTIGRAVITY_WORKSPACE", "GEMINI_WORKSPACE", "INIT_CWD", "PWD"];

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Resolved {
    pub slug: String,
    pub root: Option<PathBuf>,
    pub source: String,
}

pub const WORKSPACE_LINK: &str = ".antmemory-workspace";
/// 作業先を特定できなかった時の注意（言語で切り替えるので関数。V6）。
#[allow(non_snake_case)]
pub fn FALLBACK_NOTICE() -> &'static str {
    pick!(
        "接続先: _shared（作業先未特定）。.antmemory-workspace で参照先を指定できます。",
        "Connected to: _shared (workspace not identified). A .antmemory-workspace file can name the target."
    )
}

/// 接続の最初の応答で一度だけ知らせる、接続先の注意。
/// - 作業先を特定できず `_shared` に落ちたとき
/// - `.antmemory-workspace` の参照で、この作業フォルダ以外の記憶へつないだとき。
///   参照ファイルは誰でも置ける（cloneしたrepoに含まれていることもある）ので、別の仕事部屋へつないだことを必ず見える形にする。
pub fn connection_notice(r: &Resolved) -> Option<String> {
    let source = r.source.strip_prefix("antigravity:add-dir:").unwrap_or(&r.source);
    if source.starts_with("fallback(") {
        return Some(FALLBACK_NOTICE().into());
    }
    let link = source.strip_prefix("binding:")?;
    let target = r.root.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "?".into());
    Some(tr!("接続先: {}（.antmemory-workspace）\n参照: {link} → {target}。意図しない参照なら、そのファイルを削除してつなぎ直す。", "Connected to: {} (.antmemory-workspace)\nLink: {link} → {target}. If this link is unintended, delete that file and reconnect.", r.slug))
}

/// 表示用の注意だけを予算内へ縮める。参照元/先の長いパスで、実際の検索やRawの枠を奪わない。
/// 通常は接続先と参照の種類だけ。明示的なverboseで、収まるときだけ完全な参照元/先も出す。
pub fn bounded_notice(notice: &str, budget: usize, verbose: bool) -> String {
    use crate::render::estimate_tokens;
    if verbose && estimate_tokens(notice) <= budget {
        return notice.to_string();
    }
    let summary = notice.lines().next().unwrap_or(notice);
    if estimate_tokens(summary) <= budget {
        return summary.to_string();
    }
    if let Some(slug) = summary.strip_prefix(pick!("接続先: ", "Connected to: ")).and_then(|s| s.strip_suffix(pick!("（.antmemory-workspace）", " (.antmemory-workspace)"))) {
        return fit_notice_middle(slug, budget, |value| tr!("接続先: {value}（.antmemory-workspace）", "Connected to: {value} (.antmemory-workspace)"));
    }
    if notice == FALLBACK_NOTICE() {
        let compact = pick!("接続先: _shared（未特定）", "Connected to: _shared (not identified)");
        if estimate_tokens(compact) <= budget {
            return compact.into();
        }
    }
    fit_notice_middle(summary, budget, |value| value.to_string())
}

fn fit_notice_middle(value: &str, budget: usize, wrap: impl Fn(&str) -> String) -> String {
    use crate::render::estimate_tokens;
    let chars: Vec<char> = value.chars().collect();
    let make = |keep: usize| {
        let tail = keep.min(8);
        let head = keep - tail;
        wrap(&format!("{}…{}", chars[..head].iter().collect::<String>(), chars[chars.len() - tail..].iter().collect::<String>()))
    };
    // suffixの衝突回避hashを優先して残す。Unicodeの途中で切らない。
    if estimate_tokens(&make(0)) <= budget {
        let mut lo = 0;
        let mut hi = chars.len().saturating_sub(1);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if estimate_tokens(&make(mid)) <= budget { lo = mid; } else { hi = mid - 1; }
        }
        return make(lo);
    }
    // 通常の公開toolの最小予算ではここへ来ないが、表示helper自体も上限を超えない。
    let mut out = String::new();
    for c in wrap(value).chars() {
        let mut trial = out.clone();
        trial.push(c);
        if estimate_tokens(&trial) > budget { break; }
        out = trial;
    }
    out
}

/// 明示されたローカル参照だけを読む。他repoや親のユーザーフォルダの設定を推測で流用しない。
pub fn local_binding(layout: &Layout, cwd: &Path) -> Result<Option<Resolved>, String> {
    for dir in cwd.ancestors() {
        if deny_roots(layout).contains(&norm(dir)) {
            break;
        }
        let link = dir.join(WORKSPACE_LINK);
        if link.exists() {
            let text = std::fs::read_to_string(&link).map_err(|e| tr!("{} を読めません: {e}", "Cannot read {}: {e}", link.display()))?;
            let value = text.trim().trim_start_matches('\u{feff}').trim();
            if value.is_empty() || value.lines().count() != 1 {
                return Err(tr!("{} に参照先フォルダを1行で指定してください", "Put the target folder on one line in {}", link.display()));
            }
            let target = Path::new(value);
            let target = if target.is_absolute() { target.to_path_buf() } else { dir.join(target) };
            let target = std::fs::canonicalize(&target).map_err(|e| tr!("{} の参照先 {} を開けません: {e}", "Cannot open the target {1} of {0}: {e}", link.display(), target.display()))?;
            let target = plain_canonical_path(&target);
            if !target.is_dir() || deny_roots(layout).contains(&norm(&target)) {
                return Err(tr!("{} の参照先は作業フォルダを指定してください", "The target of {} must be a work folder", link.display()));
            }
            return Ok(Some(Resolved { slug: slug_for(layout, &target)?, root: Some(target), source: format!("binding:{}", link.display()) }));
        }
        if MARKERS.iter().any(|m| dir.join(m).exists()) {
            break;
        }
    }
    Ok(None)
}

fn plain_canonical_path(path: &Path) -> PathBuf {
    let text = path.display().to_string();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

/// 古いshimのfallback接続も、daemon側で新しいローカル参照を読み直せる。
pub fn refresh_binding(layout: &Layout, cwd: &Path, resolved: &Resolved) -> Result<Resolved, String> {
    if resolved.source.starts_with("env:ANT_MEMORY_WORKSPACE(") {
        return Ok(resolved.clone());
    }
    // 親のadd-dirで選んだ部屋を、shimが継承したIDE起動cwdで上書きしない。
    if let Some(source) = resolved.source.strip_prefix("antigravity:add-dir:") {
        let candidate = source.strip_prefix("binding:").and_then(|link| Path::new(link).parent()).or(resolved.root.as_deref());
        if let Some(candidate) = candidate {
            let plain = Resolved { source: source.to_string(), ..resolved.clone() };
            let mut refreshed = refresh_binding(layout, candidate, &plain)?;
            refreshed.source = format!("antigravity:add-dir:{}", refreshed.source);
            return Ok(refreshed);
        }
        return Ok(resolved.clone());
    }
    if let Some(bound) = local_binding(layout, cwd)? {
        return Ok(bound);
    }
    if !resolved.source.starts_with("binding:") {
        return Ok(resolved.clone());
    }
    Ok(try_candidate(layout, &cwd.display().to_string(), "cwd")?
        .unwrap_or_else(|| Resolved { slug: "_shared".into(), root: None, source: format!("fallback(cwd={})", cwd.display()) }))
}

pub struct Layout {
    /// ANTmemoryのrepo（stores/、runtime/ を持つ）。
    pub antmemory_root: PathBuf,
}

impl Layout {
    pub fn stores(&self) -> PathBuf {
        self.antmemory_root.join("stores")
    }
    pub fn registry(&self) -> PathBuf {
        std::env::var_os("ANT_MEMORY_REGISTRY").map(PathBuf::from).unwrap_or_else(|| self.antmemory_root.join("runtime/workspaces.json"))
    }
    pub fn store_dir(&self, slug: &str) -> PathBuf {
        self.stores().join(slug)
    }
}

fn norm(p: &Path) -> String {
    let s = p.display().to_string();
    s.trim_end_matches(['\\', '/']).to_lowercase().replace('/', "\\")
}

pub fn sanitize(name: &str) -> String {
    let s: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
    let lead = s.chars().take_while(|c| *c == '.').count();
    let s = if lead > 0 { format!("_{}", &s[lead..]) } else { s };
    let s = s.trim_end_matches(['.', ' ']).trim().to_string();
    if s.is_empty() {
        "workspace".into()
    } else {
        s
    }
}

fn deny_roots(layout: &Layout) -> Vec<String> {
    let mut v: Vec<PathBuf> = vec![
        layout.stores(),
        layout.antmemory_root.join("server"),
        layout.antmemory_root.join("legacy"),
        layout.antmemory_root.join("runtime"),
        layout.antmemory_root.join("logs"),
    ];
    for k in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "windir"] {
        if let Some(p) = std::env::var_os(k) {
            v.push(PathBuf::from(p));
        }
    }
    v.iter().map(|p| norm(p)).collect()
}

fn find_root(start: &Path) -> Option<(PathBuf, &'static str)> {
    let mut dir = Some(start.to_path_buf());
    while let Some(d) = dir {
        for m in MARKERS {
            if d.join(m).exists() {
                return Some((d, m));
            }
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    None
}

fn short_hash(p: &Path) -> String {
    hex::encode(sha1::Sha1::digest(norm(p).as_bytes()))[..8].to_string()
}

/// registry（slug → 絶対パス）を読む。ファイルが無いのは初回なので空として扱う。
///
/// 読めない・JSONとして解釈できないときは空として扱わず、理由を返す。空として扱うと、次の登録で
/// 既存の対応が全て上書きされ、同じ名前の別フォルダが他のworkspaceのDBへ入る（1つのworkspaceに1つのDB、が崩れる）。
/// 手で編集したときに付きやすい先頭のBOMだけは読み飛ばす。
pub fn read_registry(layout: &Layout) -> Result<BTreeMap<String, String>, String> {
    let path = layout.registry();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(registry_error(&path, &e.to_string())),
    };
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| registry_error(&path, &e.to_string()))
}

fn registry_error(path: &Path, why: &str) -> String {
    tr!(
        "REGISTRY_UNREADABLE: {} を読めない（{why}）。別のworkspaceのDBへつながないよう、直すまで作業先を決めない。\
         JSON（{{\"slug\": \"絶対パス\"}}）を直すか、ANT_MEMORY_WORKSPACE に名前を指定する", "REGISTRY_UNREADABLE: cannot read {} ({why}). No workspace is chosen until it is fixed, so as not to connect to another workspace's DB. \
         Fix the JSON ({{\"slug\": \"absolute path\"}}) or set a name in ANT_MEMORY_WORKSPACE",
        path.display()
    )
}

/// registryの対応（slug → 絶対パス）を引く。無ければ作って記録する（v3と同じファイル）。
///
/// 読む→空いているslugを選ぶ→書く、の全体をプロセス間でlockする。lockが無いと、同じ名前の別フォルダが
/// 同時に初めてつながったとき、どちらも古い対応を読んで同じslugを選び、別のworkspaceが同じDBへ入る（独立レビュー I1）。
/// registryを読めないときは書かずに理由を返す（read_registry）。
pub fn slug_for(layout: &Layout, abs: &Path) -> Result<String, String> {
    let reg_path = layout.registry();
    if let Some(dir) = reg_path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(reg_path.with_extension("json.lock"));
    let _guard = match &lock {
        Ok(f) => match f.lock() {
            Ok(()) => Some(f),
            Err(e) => {
                eprintln!("{}", tr!("[antmemory] registryのlockを取れない（lockなしで続ける）: {e}", "[antmemory] cannot lock the registry (going on without a lock): {e}"));
                None
            }
        },
        Err(e) => {
            eprintln!("{}", tr!("[antmemory] registryのlockファイルを開けない（lockなしで続ける）: {e}", "[antmemory] cannot open the registry lock file (going on without a lock): {e}"));
            None
        }
    };
    let mut reg = read_registry(layout)?;
    // 綴りだけ違う同じフォルダ（8.3 の短い名前など）にも同じ slug を返す。別の slug にすると、同じフォルダに 2 つ目の DB ができる。
    let known = reg.iter().find(|(_, recorded)| norm(Path::new(recorded.as_str())) == norm(abs))
        .or_else(|| reg.iter().find(|(_, recorded)| same_root(Path::new(recorded.as_str()), abs)));
    if let Some((slug, _)) = known {
        return Ok(slug.clone());
    }
    let base = sanitize(&abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let slug = if reg.contains_key(&base) { format!("{base}-{}", short_hash(abs)) } else { base };
    reg.insert(slug.clone(), abs.display().to_string());
    if let Some(dir) = reg_path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("{}", tr!("[antmemory] registryのディレクトリを作れない: {e}", "[antmemory] cannot create the registry directory: {e}"));
        }
    }
    // 記録できなかった対応は、次に同じ名前の別フォルダが来たとき同じslugを選ばせる。
    // 1つのworkspaceに1つのDBを保てないので、記録できなければ接続しない。
    // 別のshimが同時に書いても壊れないよう、一時ファイルに書いてから置き換える。
    let text = serde_json::to_string_pretty(&reg).map_err(|e| e.to_string())?;
    let tmp = reg_path.with_extension(format!("json.{}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, text + "\n").and_then(|_| std::fs::rename(&tmp, &reg_path)) {
        std::fs::remove_file(&tmp).ok();
        return Err(tr!("REGISTRY_UNWRITABLE: {} に新しい対応（{slug} → {}）を記録できない: {e}", "REGISTRY_UNWRITABLE: cannot record the new mapping ({slug} → {1}) in {0}: {e}", reg_path.display(), abs.display()));
    }
    if let Some(f) = _guard {
        f.unlock().ok();
    }
    Ok(slug)
}

/// 2つのrootが同じフォルダか（大文字小文字・区切り・末尾の区切りを無視）。綴りが同じならそれで決まる。違う時だけ、正式な形（Windows の 8.3 の短い名前 `RUNNER~1` を長い名前に）に
/// そろえて比べ直す。目印から見つけた root は渡された綴りのまま、`.antmemory-workspace` から辿った root は正式な形で返るので、
/// 同じフォルダを別の部屋と判定していた（GitHub の Windows の一時フォルダで試験が落ちて分かった。2026-12-15）。
pub fn same_root(a: &Path, b: &Path) -> bool {
    if norm(a) == norm(b) {
        return true;
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).map(|c| plain_canonical_path(&c));
    matches!((canonical(a), canonical(b)), (Ok(x), Ok(y)) if norm(&x) == norm(&y))
}

pub fn lookup_root(layout: &Layout, slug: &str) -> Result<Option<PathBuf>, String> {
    Ok(read_registry(layout)?.get(slug).map(PathBuf::from))
}

/// storeのフォルダ名として安全なslugか（パス区切り・ドライブ指定・`.`/`..` を含まない）。
/// shim・hookから届いたslugをそのまま `stores/<slug>` に使う前に確かめる。
pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty() && slug != "." && slug != ".." && !slug.contains(['/', '\\', ':']) && !slug.chars().any(|c| (c as u32) < 0x20)
}

fn try_candidate(layout: &Layout, dir: &str, label: &str) -> Result<Option<Resolved>, String> {
    let d = dir.trim();
    if d.is_empty() {
        return Ok(None);
    }
    let p = Path::new(d);
    if !p.exists() {
        return Ok(None);
    }
    if let Some(bound) = local_binding(layout, p)? {
        return Ok(Some(bound));
    }
    let Some((root, marker)) = find_root(p) else { return Ok(None) };
    if deny_roots(layout).contains(&norm(&root)) {
        return Ok(None);
    }
    Ok(Some(Resolved { slug: slug_for(layout, &root)?, root: Some(root), source: format!("{label}:{marker}") }))
}

/// Antigravity IDE：開いているウィンドウのフォルダを workspaceStorage から探す（v3と同じ規則）。
fn antigravity_workspace() -> Option<(PathBuf, String)> {
    let mut bases = vec![];
    if let Some(cache) = std::env::var_os("VSCODE_CODE_CACHE_PATH") {
        if let Some(prod) = Path::new(&cache).parent().and_then(|p| p.parent()) {
            bases.push(prod.join("User/workspaceStorage"));
        }
    }
    if let Some(app) = std::env::var_os("APPDATA") {
        bases.push(Path::new(&app).join("Antigravity IDE/User/workspaceStorage"));
    }
    let mut cands: Vec<(PathBuf, String)> = vec![];
    for b in bases {
        let Ok(rd) = std::fs::read_dir(&b) else { continue };
        for e in rd.flatten() {
            let ws = e.path().join("workspace.json");
            let Some(folder) = std::fs::read_to_string(&ws)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("folder").and_then(|f| f.as_str()).map(String::from))
            else {
                continue;
            };
            let Some(dir) = file_url_to_path(&folder) else { continue };
            if !dir.exists() {
                continue;
            }
            cands.push((dir, folder));
        }
    }
    if cands.is_empty() {
        return None;
    }
    if cands.len() > 1 {
        if let Some((id, how)) = antigravity_workspace_id() {
            let fid = id.to_lowercase();
            let re = regex::Regex::new("[^A-Za-z0-9]+").expect("regex");
            for (dir, folder) in &cands {
                let h = hex::encode(sha2::Sha256::digest(folder.as_bytes()));
                let slug = re.replace_all(folder, "_").to_lowercase();
                if h == fid || slug == fid {
                    return Some((dir.clone(), how));
                }
            }
        }
    }
    // 更新時刻だけでは、どのウィンドウから接続したかは分からない。
    let first = &cands[0].0;
    if cands.iter().any(|c| !same_root(first, &c.0)) { return None; }
    Some((first.clone(), "single-workspace".into()))
}

fn antigravity_workspace_id() -> Option<(String, String)> {
    if !cfg!(windows) {
        return None;
    }
    let script = format!(
        "$ErrorActionPreference = 'SilentlyContinue'\n$id = {}\nfor ($i = 0; $i -lt 6; $i++) {{\n  $p = Get-CimInstance Win32_Process -Filter \"ProcessId=$id\"\n  if (-not $p) {{ break }}\n  if ($p.CommandLine -match '--workspace_id[\\s=]+([0-9a-zA-Z_]+)') {{ Write-Output \"CHAIN $($matches[1])\" }}\n  if ($p.ParentProcessId -eq $id) {{ break }}\n  $id = $p.ParentProcessId\n}}\nGet-CimInstance Win32_Process -Filter \"Name LIKE 'language_server%'\" | ForEach-Object {{\n  if ($_.CommandLine -match '--workspace_id[\\s=]+([0-9a-zA-Z_]+)') {{ Write-Output \"LSP $($matches[1])\" }}\n}}",
        std::process::id()
    );
    let out =
        am_anchor::proc::silent("powershell.exe").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut chain = vec![];
    let mut lsp = std::collections::BTreeSet::new();
    for l in text.lines() {
        if let Some(x) = l.strip_prefix("CHAIN ") {
            chain.push(x.trim().to_string());
        } else if let Some(x) = l.strip_prefix("LSP ") {
            lsp.insert(x.trim().to_lowercase());
        }
    }
    if let Some(c) = chain.first() {
        return Some((c.clone(), "workspace_id".into()));
    }
    if lsp.len() == 1 {
        return Some((lsp.into_iter().next()?, pick!("workspace_id(単一ウィンドウ)", "workspace_id(single window)").into()));
    }
    None
}

pub(crate) fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file:///")?;
    let mut bytes = vec![];
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            bytes.push(u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16).ok()?);
            i += 3;
        } else {
            bytes.push(b[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?.replace('/', "\\")))
}

/// 接続してきたclient。ANT_MEMORY_CLIENT が無ければ、clientが自分で置く環境変数から推す
/// （設定に書き忘れても、記録の書き手が unknown にならないように）。
pub fn infer_client(env: &dyn Fn(&str) -> Option<String>, names: &[String]) -> String {
    if let Some(c) = env("ANT_MEMORY_CLIENT").filter(|c| !c.trim().is_empty()) {
        return c;
    }
    if env("CLAUDECODE").is_some() || env("CLAUDE_CODE_SESSION_ID").is_some() || env("CLAUDE_PROJECT_DIR").is_some() {
        return "claude-code".into();
    }
    if env("ANTIGRAVITY_EDITOR_APP_ROOT").is_some() || env("ANTIGRAVITY_AGENTAPI_EXE").is_some() || env("ANTIGRAVITY_VSCODE_HOST").is_some() {
        return "antigravity".into();
    }
    if names.iter().any(|n| n.to_uppercase().starts_with("CODEX_")) {
        return "codex".into();
    }
    "unknown".into()
}

pub fn resolve(layout: &Layout, cwd: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<Resolved, String> {
    if let Some(v) = env("ANT_MEMORY_WORKSPACE").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        let p = Path::new(&v);
        if p.is_absolute() {
            return Ok(Resolved { slug: slug_for(layout, p)?, root: Some(p.to_path_buf()), source: "env:ANT_MEMORY_WORKSPACE(path)".into() });
        }
        return Ok(Resolved { slug: sanitize(&v), root: None, source: "env:ANT_MEMORY_WORKSPACE(name)".into() });
    }
    let antigravity = infer_client(env, &[]) == "antigravity";
    if let Some(r) = local_binding(layout, cwd)? {
        return Ok(r);
    }
    if let Some(r) = try_candidate(layout, &cwd.display().to_string(), "cwd")? {
        return Ok(r);
    }
    for k in ENV_HINTS {
        if let Some(v) = env(k) {
            if let Some(r) = try_candidate(layout, &v, &format!("env:{k}"))? {
                return Ok(r);
            }
        }
    }
    if let Some((dir, how)) = antigravity.then(antigravity_workspace).flatten() {
        if let Some(r) = try_candidate(layout, &dir.display().to_string(), &format!("antigravity:{how}"))? {
            return Ok(r);
        }
    }
    Ok(Resolved { slug: "_shared".into(), root: None, source: format!("fallback(cwd={})", cwd.display()) })
}

/// serveのcwdはIDEの起動フォルダの場合がある。hookの明示cwdにはこの推測を適用しない。
pub fn resolve_for_serve(layout: &Layout, cwd: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<Resolved, String> {
    if env("ANT_MEMORY_WORKSPACE").is_some_and(|v| !v.trim().is_empty()) { return resolve(layout, cwd, env); }
    if matches!(infer_client(env, &[]).as_str(), "antigravity" | "unknown") {
        if let Some(r) = resolve_add_dirs(layout, &process::parent_add_dirs())? { return Ok(r); }
    }
    resolve(layout, cwd, env)
}

fn resolve_add_dirs(layout: &Layout, dirs: &[String]) -> Result<Option<Resolved>, String> {
    let mut found: Option<Resolved> = None;
    for dir in dirs {
        let Some(mut r) = try_candidate(layout, dir, "antigravity:add-dir")? else {
            return Err(tr!("agy --add-dir の作業先を特定できません: {dir}。ANT_MEMORY_WORKSPACE で指定してください", "Cannot identify the workspace of agy --add-dir: {dir}. Set ANT_MEMORY_WORKSPACE"));
        };
        if r.source.starts_with("binding:") { r.source = format!("antigravity:add-dir:{}", r.source); }
        if found.as_ref().is_some_and(|old| old.root.as_ref().zip(r.root.as_ref()).is_none_or(|(a,b)| !same_root(a,b))) {
            return Err(pick!("agy --add-dir が複数の仕事部屋を指しています。ANT_MEMORY_WORKSPACE で指定してください", "agy --add-dir points at several work rooms. Set ANT_MEMORY_WORKSPACE").into());
        }
        found = Some(r);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_directories_follow_bindings_and_never_pick_a_different_room() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let project = d.path().join("project");
        let scratch = d.path().join("scratch");
        let other = d.path().join("other");
        for p in [&project, &scratch, &other] { std::fs::create_dir_all(p).unwrap(); }
        for p in [&project, &other] { std::fs::write(p.join("Cargo.toml"), "").unwrap(); }
        std::fs::write(scratch.join(WORKSPACE_LINK), project.display().to_string()).unwrap();
        let dirs = [project.display().to_string(), scratch.display().to_string()];
        assert_eq!(resolve_add_dirs(&layout, &dirs).unwrap().unwrap().slug, "project");
        let bound = resolve_add_dirs(&layout, &dirs).unwrap().unwrap();
        assert_eq!(refresh_binding(&layout, &other, &bound).unwrap().slug, "project");
        assert!(connection_notice(&bound).unwrap().contains(WORKSPACE_LINK));
        assert!(resolve_add_dirs(&layout, &[dirs[0].clone(), other.display().to_string()]).is_err());
        assert!(resolve_add_dirs(&layout, &[d.path().join("missing").display().to_string()]).is_err());
        assert_eq!(infer_client(&|k| (k == "ANTIGRAVITY_VSCODE_HOST").then(|| "1".into()), &[]), "antigravity");
    }

    #[test]
    fn sanitize_like_v3() {
        assert_eq!(sanitize("a:b"), "a_b");
        assert_eq!(sanitize("..x"), "_x");
        assert_eq!(sanitize("x. "), "x");
        assert_eq!(sanitize(""), "workspace");
        assert_eq!(file_url_to_path("file:///f%3A/ANTIGRABTY/%E3%83%9F").unwrap(), PathBuf::from("f:\\ANTIGRABTY\\ミ"));
    }

    #[test]
    fn local_link_binds_scratch_and_respects_explicit_workspace_and_repo_boundaries() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let target = d.path().join("actual-project");
        let scratch = d.path().join("scratch");
        let child = scratch.join("nested");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(target.join("Cargo.toml"), "").unwrap();
        std::fs::write(scratch.join(WORKSPACE_LINK), "../actual-project\n").unwrap();
        let bound = resolve(&layout, &child, &|_| None).unwrap();
        assert_eq!(bound.slug, "actual-project");
        // 参照でつないだことは、最初の応答で必ず見える（参照ファイルは他人のrepoにも含まれ得る）。
        let notice = connection_notice(&bound).unwrap();
        assert!(notice.contains("接続先: actual-project") && notice.contains(WORKSPACE_LINK), "{notice}");
        // Windows CI may expose TEMP through an 8.3 alias; bindings return its canonical path.
        let canonical_target = plain_canonical_path(&std::fs::canonicalize(&target).unwrap());
        assert!(same_root(bound.root.as_ref().unwrap(), &canonical_target));
        let explicit = resolve(&layout, &child, &|k| (k == "ANT_MEMORY_WORKSPACE").then(|| "chosen".into())).unwrap();
        assert_eq!(explicit.slug, "chosen");
        let own_repo = child.join("independent");
        std::fs::create_dir_all(&own_repo).unwrap();
        std::fs::write(own_repo.join("Cargo.toml"), "").unwrap();
        let own = resolve(&layout, &own_repo, &|_| None).unwrap();
        assert_eq!(own.slug, "independent");
        assert!(connection_notice(&own).is_none(), "自分のフォルダへの通常の接続には注意を出さない");
        assert!(connection_notice(&explicit).is_none(), "明示した ANT_MEMORY_WORKSPACE にも出さない");
        std::fs::write(scratch.join(WORKSPACE_LINK), "../missing-project").unwrap();
        assert!(resolve(&layout, &child, &|_| None).unwrap_err().contains("参照先"));
    }

    #[test]
    fn old_fallback_hello_is_rebound_but_explicit_shared_is_not() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let target = d.path().join("project");
        let scratch = d.path().join("scratch");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let old = Resolved { slug: "_shared".into(), root: None, source: "fallback(cwd=scratch)".into() };
        // TEMPの親（例: F:\ の .agents）に目印がある環境でも、参照を外せば通常のcwd解決へ戻る。
        let without_link = try_candidate(&layout, &scratch.display().to_string(), "cwd").unwrap().unwrap_or_else(|| old.clone());
        assert_eq!(refresh_binding(&layout, &scratch, &old).unwrap().slug, "_shared");
        std::fs::write(scratch.join(WORKSPACE_LINK), target.display().to_string()).unwrap();
        let bound = refresh_binding(&layout, &scratch, &old).unwrap();
        assert_eq!(bound.slug, "project");
        let ancestor = Resolved { slug: "drive-root".into(), root: Some(d.path().into()), source: "cwd:.agents".into() };
        assert_eq!(refresh_binding(&layout, &scratch, &ancestor).unwrap().slug, "project");
        let explicit = Resolved { source: "env:ANT_MEMORY_WORKSPACE(name)".into(), ..old.clone() };
        assert_eq!(refresh_binding(&layout, &scratch, &explicit).unwrap(), explicit);
        std::fs::remove_file(scratch.join(WORKSPACE_LINK)).unwrap();
        assert_eq!(refresh_binding(&layout, &scratch, &bound).unwrap().slug, without_link.slug);
    }

    #[test]
    fn canonical_network_path_keeps_the_network_root() {
        let root = plain_canonical_path(Path::new(r"\\?\UNC\server\share\project"));
        assert_eq!(root, PathBuf::from(r"\\server\share\project"));
        assert_eq!(plain_canonical_path(Path::new(r"\\?\F:\project")), PathBuf::from(r"F:\project"));
    }

    #[test]
    fn removing_a_link_in_a_repo_restores_that_repos_own_workspace() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        let own = d.path().join("own-project");
        let target = d.path().join("other-project");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(own.join("Cargo.toml"), "").unwrap();
        std::fs::write(own.join(WORKSPACE_LINK), target.display().to_string()).unwrap();
        let linked = resolve(&layout, &own, &|_| None).unwrap();
        assert_eq!(linked.slug, "other-project");
        std::fs::remove_file(own.join(WORKSPACE_LINK)).unwrap();
        let current = refresh_binding(&layout, &own, &linked).unwrap();
        assert_eq!(current.slug, "own-project");
        assert!(same_root(current.root.as_ref().unwrap(), &own));
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;

    /// 同じ名前の別フォルダが同時に初めて登録されても、slugは全て別になる（独立レビュー I1）。
    #[test]
    fn concurrent_first_registration_gets_distinct_slugs() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("deploy");
        std::fs::create_dir_all(root.join("runtime")).unwrap();
        let dirs: Vec<PathBuf> = (0..8).map(|i| d.path().join(format!("p{i}")).join("same-name")).collect();
        for p in &dirs {
            std::fs::create_dir_all(p).unwrap();
        }
        let slugs: Vec<String> = std::thread::scope(|sc| {
            let hs: Vec<_> = dirs
                .iter()
                .map(|p| {
                    let root = root.clone();
                    sc.spawn(move || slug_for(&Layout { antmemory_root: root }, p).unwrap())
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let distinct: std::collections::HashSet<&String> = slugs.iter().collect();
        assert_eq!(distinct.len(), 8, "{slugs:?}");
        let reg: BTreeMap<String, String> = serde_json::from_str(&std::fs::read_to_string(root.join("runtime/workspaces.json")).unwrap()).unwrap();
        assert_eq!(reg.len(), 8, "{reg:?}");
    }

    /// registryを読めないとき、空として上書きしない。上書きすると同じ名前の別フォルダが他のDBへ入る。
    #[test]
    fn unreadable_registry_is_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        let layout = Layout { antmemory_root: d.path().join("deploy") };
        std::fs::create_dir_all(layout.antmemory_root.join("runtime")).unwrap();
        let a = d.path().join("a").join("proj");
        let b = d.path().join("b").join("proj");
        let other = d.path().join("other");
        for p in [&a, &b, &other] {
            std::fs::create_dir_all(p).unwrap();
        }
        assert_eq!(slug_for(&layout, &a).unwrap(), "proj");
        let b_slug = slug_for(&layout, &b).unwrap();
        assert_ne!(b_slug, "proj");

        // 手で保存したときに付くBOMは読み飛ばし、既存の対応を保つ。
        let reg_path = layout.registry();
        let text = std::fs::read_to_string(&reg_path).unwrap();
        std::fs::write(&reg_path, format!("\u{feff}{text}")).unwrap();
        assert_eq!(slug_for(&layout, &b).unwrap(), b_slug);

        // JSONとして壊れていれば、登録も参照もせず理由を返す。ファイルはそのまま残る。
        let broken = format!("{},", text.trim_end());
        std::fs::write(&reg_path, &broken).unwrap();
        assert!(slug_for(&layout, &other).unwrap_err().starts_with("REGISTRY_UNREADABLE"));
        assert!(lookup_root(&layout, "proj").is_err());
        std::fs::write(b.join("AGENTS.md"), "").unwrap();
        assert!(resolve(&layout, &b, &|_| None).unwrap_err().starts_with("REGISTRY_UNREADABLE"));
        assert_eq!(std::fs::read_to_string(&reg_path).unwrap(), broken);

        // 名前の明示は registry を使わないので、壊れていても使える。
        let named = resolve(&layout, &b, &|k| (k == "ANT_MEMORY_WORKSPACE").then(|| "chosen".into())).unwrap();
        assert_eq!(named.slug, "chosen");
    }
}
