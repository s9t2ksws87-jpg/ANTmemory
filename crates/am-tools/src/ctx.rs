//! toolを動かす文脈：workspace（store・現物・embedding）と、接続ごとのsession。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use am_anchor::Resolver;
use am_domain::{ApplyCtx, Command};
use am_embed::Embedder;
use am_store::{query, Applied, Store};

/// gitの索引を読み直す間隔。取手の照合は毎回行うが、索引の読込みは重いので少し使い回す。
const RESOLVER_TTL: Duration = Duration::from_secs(60);
const HUB_TTL: Duration = Duration::from_secs(600);

/// 書いた記憶を知らせる先（workspaceのslug、記憶のid）。
pub type WriteNotify = Box<dyn Fn(&str, &str) + Send>;

pub struct Workspace {
    pub slug: String,
    pub root: Option<PathBuf>,
    pub store: Store,
    pub model_id: String,
    pub embedder: Option<Arc<Embedder>>,
    pub embed_note: Option<String>,
    resolver: Option<(Instant, Resolver)>,
    /// 取手の履歴照合を始めてよい期限（`set_anchor_budget`）。
    anchor_deadline: Option<Instant>,
    /// hookで観測した、会話ごとの「前回の書込以降に編集したファイル」（§3.5 touched）。
    pub touched: HashMap<String, Vec<String>>,
    /// 書いた記憶のidを、embeddingのworkerへ知らせる。
    pub notify_write: Option<WriteNotify>,
    /// ANTmemory自体の不具合の兆候（残ったプロセス・肥大化・hookの失敗）。daemonの手入れが更新し、板に出す。
    pub facility: Option<Arc<std::sync::Mutex<Vec<String>>>>,
    /// 通常toolの間だけ収集する。viewer等の読取りではDBへ書かない。
    pub(crate) anchor_observations: Option<Vec<am_domain::AnchorObservation>>,
    pub(crate) hook_tickets: HashMap<String, crate::hooks::Ticket>,
    /// 圧縮されたが、続きをまだ渡していない会話（`hooks::resume_text`）。
    pub(crate) resume_due: std::collections::HashSet<String>,
    /// `/clear` された会話と、その時の世代。圧縮と違い、話が変わるので作業先を持ち越さない（`Session::sync_generation`）。
    pub(crate) cleared: HashMap<String, i64>,
    /// 「みんなが触るファイル」の切れ目（`query::hub_cut`）と、それを数えた時刻。検索の結果ごとに数え直さない。
    hub: std::cell::Cell<Option<(Instant, Option<i64>)>>,
}

impl Workspace {
    pub fn new(
        slug: &str,
        root: Option<PathBuf>,
        mut store: Store,
        embedder: Option<Arc<Embedder>>,
        embed_note: Option<String>,
        build: &str,
    ) -> am_store::Result<Self> {
        let model_id = if let Some(e) = &embedder {
            let m = e.model_id().to_string();
            let current = query::meta(store.reader(), "active_model_id")?;
            if current.as_deref() != Some(&m) {
                let cx = ApplyCtx { actor: "embedding".into(), build: build.into(), ..Default::default() };
                let _applied = store.apply(&cx, Command::ActivateModel { model_id: m.clone() })?;
            }
            m
        } else {
            query::meta(store.reader(), "active_model_id")?.unwrap_or_else(|| am_store::v3read::MODEL_ID.to_string())
        };
        Ok(Workspace { slug: slug.to_string(), root, store, model_id, embedder, embed_note, resolver: None, anchor_deadline: None, touched: HashMap::new(), notify_write: None, facility: None, anchor_observations: None, hook_tickets: HashMap::new(), resume_due: Default::default(), cleared: HashMap::new(), hub: std::cell::Cell::new(None) })
    }

    pub fn resolver(&mut self) -> Option<&mut Resolver> {
        let root = self.root.clone()?;
        let stale = self.resolver.as_ref().is_none_or(|(at, _)| at.elapsed() > RESOLVER_TTL);
        if stale {
            self.resolver = Some((Instant::now(), Resolver::new_with_deadline(&root, self.anchor_deadline)));
        }
        let deadline = self.anchor_deadline;
        self.resolver.as_mut().map(|(_, r)| {
            r.set_deadline(deadline);
            r
        })
    }

    /// この呼出しで、取手の履歴照合（gitの子プロセス）に使ってよい時間を決める。
    /// toolの呼出しはworkspaceのlockを持ったまま進むので、改名を辿る照合が長引くと同じworkspaceの他の接続を待たせる。
    /// 上限を過ぎた取手は「未照合」として返し、read_context で個別に確かめられる。None で無制限（ビューアなど）。
    pub fn set_anchor_budget(&mut self, budget: Option<Duration>) {
        self.anchor_deadline = budget.map(|b| Instant::now() + b);
        if let Some((_, resolver)) = &mut self.resolver {
            resolver.set_deadline(self.anchor_deadline);
        }
    }

    pub(crate) fn with_anchor_budget<T>(&mut self, budget: Option<Duration>, run: impl FnOnce(&mut Self) -> T) -> T {
        self.set_anchor_budget(budget);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self)));
        self.set_anchor_budget(None);
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// 書いた直後の照合が、古い索引の結果を使わないようにする。
    /// 後の記録の手がかりにしないファイルの切れ目（V6）。10分は数え直さない（記録の増え方は遅い）。
    /// 数えられなければ `None`（今まで通り全部のファイルを使う）。
    pub fn hub_cut(&self) -> Option<i64> {
        if let Some((at, cut)) = self.hub.get() {
            if at.elapsed() < HUB_TTL {
                return cut;
            }
        }
        let cut = query::hub_cut(self.conn()).ok().flatten();
        self.hub.set(Some((Instant::now(), cut)));
        cut
    }

    pub fn invalidate_resolver(&mut self) {
        self.resolver = None;
    }

    pub fn apply(&mut self, cx: &ApplyCtx, cmd: Command) -> am_store::Result<Applied> {
        self.store.apply(cx, cmd)
    }

    pub fn conn(&self) -> &rusqlite::Connection {
        self.store.reader()
    }

    pub fn root_path(&self) -> Option<&Path> {
        self.root.as_deref()
    }
}

#[cfg(test)]
mod anchor_budget_tests {
    use super::*;

    #[test]
    fn anchor_budget_is_cleared_after_a_panicking_operation() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::create(&d.path().join("v4.db"), "test").unwrap();
        let mut ws = Workspace::new("test", None, store, None, None, "test").unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ws.with_anchor_budget(Some(Duration::ZERO), |ws| {
                assert!(ws.anchor_deadline.is_some());
                panic!("forced operation failure");
            });
        }));
        assert!(result.is_err());
        assert!(ws.anchor_deadline.is_none(), "later observations do not inherit the failed call's deadline");
    }
}

/// 連携段階（§5.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    C0,
    C1,
    C2,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::C0 => "C0",
            Level::C1 => "C1",
            Level::C2 => "C2",
        }
    }
}

/// その接続で、札のツリーをどこまで見せたか（保持している版）。
#[derive(Debug, Clone)]
pub struct Held {
    pub seq: i64,
    pub full_at: Instant,
    pub complete: bool,
    pub root: Option<String>,
}

pub struct PreverifiedQuote {
    pub(crate) quote: String,
    pub(crate) workspace_root: Option<PathBuf>,
    pub(crate) closing: Option<crate::utter::ClosingCheck>,
    pub(crate) outcome: crate::utter::Outcome,
}

pub struct Session {
    pub conn_id: String,
    pub client: String,
    pub cwd: Option<String>,
    /// 未特定/リンク接続の注意。最初の成功した整形応答で一度だけ知らせる（get_stateのRaw値には混ぜない）。
    pub workspace_notice: Option<String>,
    /// 接続通知を除いた、この1回の表示予算。公開引数の検証後にだけ使い、Raw値や次の呼出しへ持ち越さない。
    pub(crate) response_budget: Option<usize>,
    /// (client, session)。検証できる経路（clientが渡した環境変数・hook）で届いたときだけ持つ。
    pub conversation: Option<(String, String)>,
    /// hookで1呼出しだけ会話を結ぶ前のtransport側識別。次の無印呼出しへ漏らさない。
    pub(crate) hook_transport: Option<Option<(String, String)>>,
    pub(crate) hook_cwd: Option<Option<String>>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub build: String,
    pub focus: Option<String>,
    /// この接続で、作業先を戻せるか確かめたか（`restore_focus`）。
    pub(crate) focus_checked: bool,
    pub held: Option<Held>,
    /// C2 の同じ文脈世代で実際に返した検索表示だけ。接続・世代をまたいで共有しない。
    pub memory_held: HashMap<String, String>,
    pub gen_seen: Option<i64>,
    /// 接続時の案内（MCPの instructions）に載せた板。案内を会話に入れ続けるclientの接続だけが持つ（V6）。
    /// show_board は、これと同じ行を畳む（`board::fold_entry`）。
    pub entry_board: Option<String>,
    /// 検索の末尾に実際に出した1行。同じなら次の検索では繰り返さない（V6はC2だけ、V7から全ての接続）。
    /// 入室・圧縮・clear・作業先の変化でまた出す。
    pub footer_shown: Option<String>,
    /// workspaceのlockを持たずに済ませた照合。対象rootと終了条件も結び付け、その呼出しの中でだけ使う。
    pub preverified: Option<PreverifiedQuote>,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// 10桁のhex（v3と同じ形）。時刻・プロセス・連番から作る。
pub fn new_id(seed: &str) -> String {
    use sha1::Digest;
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut h = sha1::Sha1::new();
    h.update(format!("{seed}:{nanos}:{}:{n}", std::process::id()).as_bytes());
    hex::encode(h.finalize())[..10].to_string()
}

impl Session {
    pub fn new(conn_id: &str, client: &str, build: &str) -> Session {
        Session {
            conn_id: conn_id.into(),
            client: client.into(),
            cwd: None,
            workspace_notice: None,
            response_budget: None,
            conversation: None,
            hook_transport: None,
            hook_cwd: None,
            model: None,
            provider: None,
            build: build.into(),
            focus: None,
            focus_checked: false,
            held: None,
            memory_held: HashMap::new(),
            gen_seen: None,
            entry_board: None,
            footer_shown: None,
            preverified: None,
        }
    }

    pub fn conversation_id(&self) -> Option<String> {
        self.conversation.as_ref().map(|(c, s)| format!("{c}:{s}"))
    }

    /// 別workspaceへ切り替えるとき、前のDBの焦点・表示済み判定・引用照合を持ち越さない。
    pub fn forget_context(&mut self) {
        self.gen_seen = None;
        self.focus = None;
        self.focus_checked = false;
        self.held = None;
        self.memory_held.clear();
        self.preverified = None;
        self.entry_board = None;
        self.footer_shown = None;
    }

    /// 会話の分からない接続での入室（show_board）。前の会話の作業先を持ち越さない。
    /// Hermes は常駐の1本の接続を複数の会話で使うので、前の会話が掲げた札が次の会話の作業先になり、
    /// 無関係なメモがその札の報告に結ばれていた（2026-12-23、sonnet 5.6 に使わせて見つけた）。
    /// 会話の分かる接続では何もしない。
    pub fn enter_room(&mut self) {
        if self.conversation.is_some() {
            return;
        }
        self.held = None;
        self.memory_held.clear();
        self.footer_shown = None;
        self.focus = None;
    }

    /// 「役に立った」を数える単位。会話が分かればそれ、分からなければ接続。
    pub fn scope_key(&self) -> String {
        self.conversation_id().unwrap_or_else(|| format!("conn:{}", self.conn_id))
    }

    pub fn apply_ctx(&self) -> ApplyCtx {
        ApplyCtx {
            actor: self.client.clone(),
            build: self.build.clone(),
            conn_id: Some(self.conn_id.clone()),
            conversation_id: self.conversation_id(),
            model: self.model.clone(),
            provider: self.provider.clone(),
        }
    }

    /// 連携段階。会話が分かり、そのclientのhookが届いていればC2。
    pub fn level(&self, ws: &Workspace) -> Level {
        let Some(id) = self.conversation_id() else { return Level::C0 };
        let hooked: bool = ws.conn().query_row("SELECT source='hook' FROM conversations WHERE conversation_id=?1", [&id], |r| r.get(0)).unwrap_or(false);
        if hooked {
            Level::C2
        } else {
            Level::C1
        }
    }

    /// 作業先は接続ごとに持つので、daemonの入替えや再接続で消える。会話が分かるclientでは、
    /// 同じ会話が掲げて今も掲示中の作業の札があれば、接続の最初の呼出しで一度だけ戻す
    /// （Agentは札を掲げたつもりのまま、報告が札に結ばれなくなるのを防ぐ）。
    /// clearの後（`sync_generation`）や、明示的に外した後は戻さない。
    pub fn restore_focus(&mut self, ws: &Workspace) {
        if std::mem::replace(&mut self.focus_checked, true) || self.focus.is_some() {
            return;
        }
        let Some(conv) = self.conversation_id() else { return };
        self.focus = ws
            .conn()
            .query_row(
                "SELECT id FROM goals WHERE posted_conversation=?1 AND state='posted' AND kind='work' ORDER BY posted_at DESC, id DESC LIMIT 1",
                [&conv],
                |r| r.get(0),
            )
            .ok();
    }

    /// 会話の世代が進んでいたら（圧縮・clear）、表示済みの判定を捨てて見せ直す。
    ///
    /// 作業先は、圧縮では保つ。同じ会話が同じ作業を続けているだけなのに、V6までは圧縮のたびに外していたので、
    /// その後の記録が札に結ばれなかった。実利用の部屋で12月に掲げた札のうち、「報告なし」なのに同じ会話が
    /// 期間中に記録を書いていた176枚は、すべて間に圧縮（かclear）があった（2026-12-23）。
    pub fn sync_generation(&mut self, ws: &Workspace) -> bool {
        let Some(id) = self.conversation_id() else { return false };
        let gen = query::conversation_gen(ws.conn(), &id).ok().flatten();
        let changed = self.gen_seen.is_some() && gen != self.gen_seen;
        if changed {
            if gen.is_some() && ws.cleared.get(&id).copied() == gen {
                self.focus = None;
            }
            self.held = None;
            self.memory_held.clear();
            self.footer_shown = None;
        }
        self.gen_seen = gen;
        changed
    }
}
