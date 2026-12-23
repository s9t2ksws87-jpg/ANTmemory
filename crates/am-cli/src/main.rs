//! antmemory — ANTmemory v4 のコマンド。
//!
//! - `serve`   : clientから起動されるshim。stdioのMCPをdaemonへ中継する
//! - `daemon`  : マシンに1つの常駐。書き手・embedding・接続の登録簿を持つ（shimが自動で起動する）
//! - `hook`    : Claude Code のhookから呼ばれ、会話の観測をdaemonへ渡す
//! - `migrate` : v3のstoreをv4へ（予行・本番・凍結後の差分）
//! - `cutover` : 本番切替の凍結と解除
//! - `export-v3` / `doctor` / `install` / `status` / `call` / `record`

// 出力の言語の切替（V6）：pick!・tr!。
#[macro_use]
extern crate am_domain;

mod cutover;
mod daemon;
mod hook;
mod ipc;
mod maintain;
mod migrate;
mod overall;
mod record;
mod parent;
mod serve;
mod viewer;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

pub const BUILD: &str = concat!("am-cli ", env!("CARGO_PKG_VERSION"));

#[derive(Parser)]
#[command(name = "antmemory", version, about = "ANTmemory")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = pick!("人間用の読取り専用ビューア（ブラウザで開く）。", "Read-only viewer for people (opens in a browser)."))]
    Viewer {
        #[arg(long, default_value_t = 3737)]
        port: u16,
        #[arg(help = pick!("ブラウザを自動で開かない。", "Do not open the browser automatically."))]
        #[arg(long)]
        no_open: bool,
    },
    #[command(about = pick!("clientから起動されるshim。daemonが無ければ起動してつなぐ。", "Shim started by an MCP client. Starts the daemon if needed and connects to it."))]
    Serve {
        #[arg(help = pick!("テスト用：daemonを通さず、このv4 DBを直接開く（同じDBをdaemonが使っていないときだけ）。", "For tests: open this v4 DB directly, without the daemon (only when no daemon uses the same DB)."))]
        #[arg(long)]
        direct: Option<PathBuf>,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long, default_value = "test")]
        client: String,
    },
    #[command(about = pick!("常駐のdaemon。通常はshimが起動する。", "The resident daemon. Normally started by the shim."))]
    Daemon,
    #[command(about = pick!("Claude Code のhook（stdinのJSONを読む）。", "Claude Code hook (reads JSON from stdin)."))]
    Hook {
        #[arg(long)]
        client: Option<String>,
        #[arg(long)]
        event: Option<String>,
    },
    #[command(about = pick!("全体目標の整理。--keep に残す札を書き、残りを作業の札にする（--apply が無ければ見せるだけ）。", "Tidy overall goals: name the ones to --keep; the rest become work cards (only shown unless --apply)."))]
    Overall {
        #[arg(long)]
        store: String,
        #[arg(long, value_delimiter = ',')]
        keep: Vec<String>,
        #[arg(help = pick!("ユーザーの言葉（理由として履歴に残す）。", "The user's words (kept in the history as the reason)."))]
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    #[command(about = pick!("daemonの状態。", "Daemon status."))]
    Status,
    #[command(about = pick!("daemonに、処理中の呼出しを終えてから終了するよう頼む。", "Ask the daemon to finish running calls and exit."))]
    Drain,
    #[command(about = pick!("テスト用：v4 DBに対してtoolを1回呼ぶ。", "For tests: call one tool against a v4 DB."))]
    Call {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        tool: String,
        #[arg(long, default_value = "{}")]
        args: String,
        #[arg(long, default_value = "test")]
        client: String,
    },
    #[command(about = pick!("stdioのMCPサーバーを子プロセスとして起動し、行き来するJSON-RPCを記録する（S0）。", "Start a stdio MCP server as a child process and record the JSON-RPC traffic (S0)."))]
    Record {
        #[arg(long)]
        log_dir: PathBuf,
        #[arg(trailing_var_arg = true, required = true, num_args = 1..)]
        command: Vec<String>,
    },
    #[command(about = pick!("v3のstoreをv4へ移す。", "Migrate an older store (v3, including public 2.x) to v4."))]
    Migrate {
        #[arg(help = pick!("予行：snapshotから別のディレクトリへ（v3には触らない）。", "Rehearsal: from a snapshot into a separate directory (the old store is untouched)."))]
        #[arg(long)]
        rehearse: bool,
        #[arg(help = pick!("本番：凍結したstoreを、同じディレクトリの v4.db へ。", "Final: convert a frozen store into v4.db in the same directory."))]
        #[arg(long = "final")]
        final_: bool,
        #[arg(help = pick!("凍結の後にv3へ書かれた記憶だけを取り込む。", "Import only memories written to the old store after the freeze."))]
        #[arg(long)]
        late: bool,
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        workspace_root: Option<PathBuf>,
        #[arg(long)]
        registry: Option<PathBuf>,
        #[arg(long)]
        store: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(help = pick!("embeddingの一致を確かめる標本の数（予行）。", "Number of samples for the embedding equality check (rehearsal)."))]
        #[arg(long, default_value_t = 0)]
        embed_sample: usize,
    },
    #[command(about = pick!("本番切替の凍結（freeze）と解除（thaw）。thaw-v4 は切戻しのためのv4の凍結を解く。", "Freeze and thaw for the final switch. thaw-v4 lifts the v4 freeze used for rollback."))]
    Cutover {
        #[arg(value_parser = ["freeze", "thaw", "thaw-v4"])]
        action: String,
        #[arg(long)]
        store: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(help = pick!("動いているv3のプロセスを止めてよい。", "Allow stopping running old-format processes."))]
        #[arg(long)]
        confirm_stop: bool,
    },
    #[command(about = pick!("切戻し：v4で増えたものを、凍結時のv3のコピーへ書き戻す。", "Rollback: write what v4 added back into the frozen copy of the old store."))]
    ExportV3 {
        #[arg(long)]
        store: String,
        #[arg(long)]
        out: PathBuf,
    },
    #[command(about = pick!("点検。", "Integrity check."))]
    Doctor {
        #[arg(long)]
        store: Option<String>,
        #[arg(help = pick!("v4.db のある全てのstore。", "Every store that has a v4.db."))]
        #[arg(long)]
        all: bool,
    },
    #[command(about = pick!("手入れ：点検（quick_check）・今日のバックアップ・WALの書き戻し。daemonも6時間ごとに行う。", "Maintenance: quick_check, today's backup and WAL checkpoint. The daemon also does this every 6 hours."))]
    Maintain {
        #[arg(long)]
        store: Option<String>,
        #[arg(long)]
        all: bool,
    },
    #[command(about = pick!("このexeを runtime/bin へ配置し、clientの設定例を出す。`--viewer` は人間用ビューアとして runtime/viewer へ別に配置する。", "Install this exe into runtime/bin and print client settings. `--viewer` installs it separately into runtime/viewer as the read-only viewer."))]
    Install {
        #[arg(long)]
        to: Option<PathBuf>,
        #[arg(help = pick!("人間用ビューアとして配置する（Agentの本体・daemon・配置記録には触れない）。", "Install as the read-only viewer (does not touch the agent binary, the daemon or the install record)."))]
        #[arg(long)]
        viewer: bool,
    },
}

/// --store か --all で、v4.db のあるstoreを選ぶ。
fn v4_stores(l: &am_tools::workspace::Layout, store: Option<String>, all: bool) -> anyhow::Result<Vec<String>> {
    if let Some(s) = store {
        return Ok(vec![s]);
    }
    if !all {
        anyhow::bail!("{}", tr!("--store <slug> か --all", "--store <slug> or --all"));
    }
    let mut v: Vec<String> = std::fs::read_dir(l.stores())?
        .flatten()
        .filter(|e| e.path().join("v4.db").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    Ok(v)
}

fn main() -> anyhow::Result<()> {
    // 言語（V6）：ANT_MEMORY_LANG が無ければ、root の runtime/settings.json の "lang"。help の文字にも効くよう、parse の前に決める。
    if let Ok(l) = ipc::layout() {
        am_domain::lang::init_from_root(&l.antmemory_root);
    }
    let cli = Cli::parse();
    // ビューアとして配置したexeは、人間用の閲覧だけに使う（Agentの本体・daemon・hookとして動かさない）。
    if !matches!(cli.cmd, Cmd::Viewer { .. }) && ipc::running_as_viewer()? {
        anyhow::bail!("{}", tr!("VIEWER_ONLY: このexeは人間用ビューアとして配置されている。`viewer` だけを受け付ける。Agentには runtime/bin のexeを使う", "VIEWER_ONLY: this exe is installed as the human viewer and accepts only `viewer`. Agents use the exe in runtime/bin"));
    }
    match cli.cmd {
        Cmd::Viewer { port, no_open } => viewer::run(ipc::layout()?, port, !no_open),
        Cmd::Serve { direct: Some(db), root, client } => serve::run_direct(&db, root, &client),
        Cmd::Serve { .. } => serve::run(),
        Cmd::Daemon => daemon::run(),
        Cmd::Hook { client, event } => std::process::exit(hook::run(client, event)),
        Cmd::Status => {
            let l = ipc::layout()?;
            match ipc::request(&serde_json::json!({ "am": "status" }), &l, false) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v)?),
                Err(e) => println!("{}", tr!("daemonは動いていない（{e}）", "the daemon is not running ({e})")),
            }
            Ok(())
        }
        Cmd::Overall { store, keep, reason, apply } => overall::run(&store, &keep, reason.as_deref(), apply),
        Cmd::Drain => {
            let l = ipc::layout()?;
            println!("{}", ipc::request(&serde_json::json!({ "am": "drain" }), &l, false)?);
            Ok(())
        }
        Cmd::Call { db, root, tool, args, client } => {
            let mut ws = serve::open_direct(&db, root)?;
            // 1回きりの呼出しも、ほかの接続と同じく接続の行を残す（V6）。
            // 前は接続id "call" を全部の呼出しで使い回し、接続の行を作らなかったので、その読取りは誰の物か分からなかった
            // （実利用の部屋で246件、2026-11-30〜12-10）。
            let conn_id = format!("ccall{}", am_tools::ctx::new_id(&client));
            let mut s = am_tools::Session::new(&conn_id, &client, &ipc::build_id());
            s.cwd = std::env::current_dir().ok().map(|p| p.display().to_string());
            let rec = am_domain::ConnectionRecord {
                conn_id: conn_id.clone(),
                client: client.clone(),
                cwd: s.cwd.clone(),
                shim_pid: Some(std::process::id() as i64),
                parents: serde_json::json!({ "via": "antmemory call", "tool": tool }),
                conversation: None,
                level: s.level(&ws).as_str().into(),
                build: ipc::build_id(),
            };
            if let Err(e) = ws.apply(&s.apply_ctx(), am_domain::Command::RecordConnection(rec)) {
                eprintln!("{}", tr!("接続の記録に失敗した（呼出しは続ける）: {e}", "failed to record the connection (the call goes on): {e}"));
            }
            let r = am_tools::tools::call(&mut ws, &mut s, &tool, &serde_json::from_str(&args)?);
            println!("{}", r.text);
            if r.is_error {
                std::process::exit(1);
            }
            Ok(())
        }
        Cmd::Record { log_dir, command } => {
            let code = record::run(&log_dir, &command)?;
            std::process::exit(code);
        }
        Cmd::Migrate { rehearse, final_, late, from, out_dir, workspace_root, registry, store, all, embed_sample } => {
            if rehearse {
                let (Some(from), Some(out)) = (from, out_dir) else { anyhow::bail!("{}", tr!("--rehearse には --from と --out-dir", "--rehearse needs --from and --out-dir")) };
                let ok = migrate::rehearse(&from, &out, workspace_root, registry, embed_sample)?;
                std::process::exit(if ok { 0 } else { 2 });
            }
            let l = ipc::layout()?;
            if final_ {
                let slugs: Vec<String> = if all {
                    std::fs::read_dir(l.stores())?
                        .flatten()
                        .filter(|e| e.path().join("V3_FROZEN").is_file() && !e.path().join("v4.db").exists() && e.path().join("store.db").is_file())
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                } else {
                    vec![store.ok_or_else(|| anyhow::anyhow!("{}", tr!("--store <slug> か --all", "--store <slug> or --all")))?]
                };
                let mut all_ok = true;
                for s in slugs {
                    match migrate::final_(&l, &s) {
                        Ok(ok) => all_ok &= ok,
                        Err(e) => {
                            println!("{s}: {e}");
                            all_ok = false;
                        }
                    }
                }
                std::process::exit(if all_ok { 0 } else { 2 });
            }
            if late {
                return migrate::late(&l, &store.ok_or_else(|| anyhow::anyhow!("--store <slug>"))?);
            }
            anyhow::bail!("{}", tr!("--rehearse / --final / --late のどれか", "one of --rehearse / --final / --late"))
        }
        Cmd::Cutover { action, store, all, confirm_stop } => {
            let l = ipc::layout()?;
            if action == "freeze" {
                std::process::exit(cutover::freeze(&l, store.as_deref(), all, confirm_stop)?);
            }
            if action == "thaw-v4" {
                return cutover::thaw_v4(&l, &store.ok_or_else(|| anyhow::anyhow!("--store <slug>"))?);
            }
            cutover::thaw(&l, store.as_deref(), all)
        }
        Cmd::ExportV3 { store, out } => {
            let ok = cutover::export_v3(&ipc::layout()?, &store, &out)?;
            std::process::exit(if ok { 0 } else { 2 });
        }
        Cmd::Doctor { store, all } => {
            let l = ipc::layout()?;
            let mut ok = true;
            for s in v4_stores(&l, store, all)? {
                println!("
## {s}");
                match cutover::doctor(&l, &s) {
                    Ok(good) => ok &= good,
                    Err(e) => {
                        println!("{}", tr!("✗ 開けない: {e}", "✗ cannot open: {e}"));
                        ok = false;
                    }
                }
            }
            let found = maintain::facility(&l.antmemory_root);
            println!("{}", tr!("\n## 設備", "\n## Facility"));
            if found.is_empty() {
                println!("{}", tr!("✓ runtime/ の検証用データなどは上限内", "✓ test data etc. in runtime/ within the limit"));
            }
            for w in &found {
                println!("✗ {w}");
                ok = false;
            }
            // プロセス数だけでは残留と判定できない。調査の手掛かりとして参考表示に留める。
            if let Some(n) = parent::antmemory_processes() {
                let connections = ipc::request(&serde_json::json!({ "am": "status" }), &l, false)
                    .ok().and_then(|v| v["connections"].as_u64());
                let suffix = connections.map(|n| tr!("、daemonへの接続 {n}件", ", {n} connections to the daemon")).unwrap_or_default();
                println!("{}", tr!("参考: antmemory のプロセス {}個（このdoctorを除く）{suffix}", "For reference: {} antmemory processes (excluding this doctor){suffix}", n.saturating_sub(1)));
            }
            std::process::exit(if ok { 0 } else { 2 });
        }
        Cmd::Maintain { store, all } => {
            let l = ipc::layout()?;
            let mut ok = true;
            for s in v4_stores(&l, store, all)? {
                match maintain::run_store(&l.store_dir(&s)) {
                    Ok(msg) => println!("{s}: {msg}"),
                    Err(e) => {
                        println!("{s}: ✗ {e}");
                        ok = false;
                    }
                }
            }
            std::process::exit(if ok { 0 } else { 2 });
        }
        Cmd::Install { to, viewer: true } => cutover::install_viewer(&ipc::layout()?, to),
        Cmd::Install { to, viewer: false } => cutover::install(&ipc::layout()?, to),
    }
}
