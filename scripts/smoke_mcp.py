"""Hermetic normal-MCP, Viewer, language, upgrade and public-2.x migration checks (Python stdlib only)."""
from pathlib import Path
import argparse, hashlib, json, os, queue, re, socket, sqlite3, subprocess, threading, time, tomllib, urllib.error, urllib.request, uuid

REPO = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((REPO/'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--exe', type=Path)
parser.add_argument('--release-root', type=Path, help='extracted ZIP; verifies native root/model discovery without ANT_MEMORY_* settings')
parser.add_argument('--semantic', action='store_true', help='require real local embedding inference')
parser.add_argument('--migration', action='store_true', help='exercise the archived public-2.x implementation; requires Node 24+')
parser.add_argument('--compat', action='store_true', help='check both Node compatibility entry points in --release-root')
parser.add_argument('--lang', choices=['ja', 'en'], default='ja', help='write runtime/settings.json with this language first')
parser.add_argument('--upgrade-from', type=Path, help='an older antmemory executable (4.x): it writes first, then this build must read its store')
args = parser.parse_args()
if args.compat and not args.release_root:
    parser.error('--compat requires --release-root')
if args.upgrade_from and args.release_root:
    parser.error('--upgrade-from runs on the source layout; omit --release-root')
target = Path(os.environ.get('CARGO_TARGET_DIR', str(REPO/'target')))
EXE = (args.exe or target/'release'/('antmemory.exe' if os.name=='nt' else 'antmemory')).resolve()
RUN = REPO/'runtime'/('smoke-'+uuid.uuid4().hex[:8])
RUN.mkdir(parents=True)
LAYOUT = args.release_root.resolve() if args.release_root else RUN/'deployment'
if args.release_root and not EXE.is_relative_to(LAYOUT):
    parser.error('--exe must point inside --release-root')
for name in ('runtime','stores'): (LAYOUT/name).mkdir(parents=True,exist_ok=True)
SETTINGS = LAYOUT/'runtime'/'settings.json'
SETTINGS_BEFORE = SETTINGS.read_bytes() if SETTINGS.exists() else None
SETTINGS.write_text(json.dumps({'lang':args.lang})+'\n',encoding='utf-8')
EN = args.lang=='en'
PROJECT = RUN/'project'; PROJECT.mkdir()
(PROJECT/'Cargo.toml').write_text('# workspace marker\n',encoding='utf-8')
(PROJECT/'fixture.md').write_text('Public fixture evidence.\n',encoding='utf-8')
ENV = {k:v for k,v in os.environ.items() if not k.upper().startswith(('ANT_MEMORY','ANTIGRAVITY','ORT_')) and k not in ('CLAUDE_CODE_SESSION_ID','AGENT_STORE_PATH')}
if not args.release_root: ENV['ANT_MEMORY_ROOT']=str(LAYOUT)
FLAGS = subprocess.CREATE_NO_WINDOW if os.name=='nt' else 0
CHECKS, CALLS, CLIENTS = [], [], []
CJK = re.compile('[　-ヿ㐀-鿿＀-￯]')
TOOLS = {'show_board','search_context','read_context','list_context','write_context','correct_context','retract_context',
         'set_visibility','post_goal','close_goal','show_goals','shared_state'}

def L(ja, en): return en if EN else ja

def check(name, ok):
    CHECKS.append({'name':name,'pass':bool(ok)})
    print(('PASS ' if ok else 'FAIL ')+name,flush=True)
    assert ok,name

def estimate(t):
    """Same estimate as the server (render::estimate_tokens): ASCII 2.8 characters per token, other UTF-16 units 1.16 tokens."""
    units=len(t.encode('utf-16-le'))//2; ascii_=sum(1 for c in t if ord(c)<128)
    return ((units-ascii_)*1160+ascii_*357+999)//1000

def project_db():
    # A reused --release-root already holds earlier runs' rooms; this run's room is the registry entry for PROJECT.
    registry=json.loads((LAYOUT/'runtime'/'workspaces.json').read_text(encoding='utf-8'))
    names=[name for name,path in registry.items() if Path(path).resolve()==PROJECT.resolve()]
    return LAYOUT/'stores'/(names[0] if names else PROJECT.name)/'v4.db'

def command(argv, env=ENV, cwd=None):
    p=subprocess.run([str(a) for a in argv],cwd=cwd or PROJECT,env=env,creationflags=FLAGS,capture_output=True,text=True,encoding='utf-8',timeout=60)
    (RUN/(f'command-{len(CALLS)}-{uuid.uuid4().hex[:4]}.txt')).write_text(p.stdout+p.stderr,encoding='utf-8')
    assert p.returncode==0,p.stdout+p.stderr
    return p.stdout

class MCP:
    def __init__(self, label, argv=None, env=ENV):
        self.label,self.q,self.n=label,queue.Queue(),0
        self.err=(RUN/(label+'.stderr.log')).open('w',encoding='utf-8')
        self.p=subprocess.Popen([str(a) for a in (argv or [EXE,'serve'])],cwd=PROJECT,env=env,creationflags=FLAGS,
                                stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=self.err,text=True,encoding='utf-8')
        CLIENTS.append(self)
        def reader():
            for line in self.p.stdout:
                try:self.q.put(json.loads(line))
                except ValueError:self.q.put({'error':line})
            self.q.put(None)
        threading.Thread(target=reader,daemon=True).start()
        self.init=self.rpc('initialize',{'protocolVersion':'2025-06-18','capabilities':{},'clientInfo':{'name':'release-smoke','version':'1'}})
    def rpc(self, method, params):
        self.n+=1
        self.p.stdin.write(json.dumps({'jsonrpc':'2.0','id':self.n,'method':method,'params':params},ensure_ascii=False)+'\n');self.p.stdin.flush()
        while True:
            r=self.q.get(timeout=45)
            if r is None:raise RuntimeError('MCP EOF: '+self.label)
            assert not r.get('error'),r
            if r.get('id')==self.n:return r['result']
    def tool(self, name, **kw):
        r=self.rpc('tools/call',{'name':name,'arguments':kw})
        text='\n'.join(c.get('text','') for c in r.get('content',[]))
        assert not r.get('isError'),text
        file=f'{len(CALLS):02}-{self.label}-{name}.txt'
        (RUN/file).write_text(text,encoding='utf-8');CALLS.append({'tool':name,'args':kw,'file':file,'estimate':estimate(text)})
        return text
    def close(self):
        if self.p.poll() is not None:return
        self.p.stdin.close()
        try:self.p.wait(timeout=5)
        except subprocess.TimeoutExpired:self.p.terminate();self.p.wait(timeout=5)
        self.err.close()

def mid(t): return re.search(r'id=`([^`]+)`',t)[1]
def ref(t): return re.search(r'\*\*read:\*\* `([^`]+)`',t)[1]
def goal(t): return re.search(L(r'札を掲げた: (g\d+)',r'Posted card: (g\d+)'),t)[1]

try:
    old_raw=old_goal=None
    if args.upgrade_from:
        # An older release writes first; this build must then read the same store without a manual migration.
        old_exe=args.upgrade_from.resolve()
        o=MCP('older',[old_exe,'serve'])
        old_version=o.init['serverInfo']['version']
        # Record bodies are never translated, so the English run keeps this one ASCII to check only ANTmemory's own text.
        old_raw=L('Written by the older release: 旧版の原文🧠 upgradeprobe','Written by the older release: raw kept upgradeprobe')
        o.tool('write_context',content=old_raw,anchors=['fixture.md'])
        old_goal=re.search(r'(g\d+)',o.tool('post_goal',title='Card from the older release',parent='none'))[1]
        o.tool('set_state',key='work.upgrade',value={'from':old_version})
        o.close()
        command([old_exe,'drain'])
        time.sleep(1)
    a=MCP('first')
    check(f'MCP version is {VERSION}',a.init['serverInfo']['version']==VERSION)
    tools=a.rpc('tools/list',{})['tools'];check('12 normal tools',{t['name'] for t in tools}==TOOLS)
    instructions=a.init.get('instructions','')
    check('entry instructions name the room tools','show_board' in instructions and 'write_context' in instructions)
    if EN:
        check('English: instructions and tool descriptions have no Japanese',not CJK.search(instructions+json.dumps(tools,ensure_ascii=False)))
    board=a.tool('show_board')
    check('board answers in the selected language',bool(board) and (not EN or not CJK.search(board)))
    if old_raw:
        found_old=a.tool('search_context',query='upgradeprobe',search_mode='bm25')
        check('upgrade: record written by the older release is found',old_raw.split(':')[0] in found_old)
        check('upgrade: its Raw is unchanged',a.tool('read_context',id=ref(found_old)).endswith(old_raw))
        check('upgrade: its card is still posted',old_goal in a.tool('show_goals',id=old_goal))
        check('upgrade: its shared state is readable',json.loads(a.tool('shared_state',key='work.upgrade'))=={'from':old_version})
    raw='Release memory: 原文🧠はそのまま。value=1\nUnknown: real-world usefulness is not established by a smoke test.'
    original=mid(a.tool('write_context',content=raw,anchors=['fixture.md']))
    found=a.tool('search_context',query='Release memory quartzmemory',search_mode='bm25')
    check('bounded search reaches saved memory',original in found and estimate(found)<=1400)
    selected=ref(found)
    check('complete Raw',a.tool('read_context',id=selected).endswith(raw))
    check('partial Raw',L('部分Raw','partial Raw') in a.tool('read_context',id=selected,start=0,length=30))
    absent=a.tool('search_context',query='zebrafish aquarium',search_mode='bm25')
    check('a topic no record mentions is reported as absent',L('出てこない','No record in this room mentions') in absent and original not in absent)
    request=a.tool('post_goal',kind='overall',title='One request',quote='Please fix the parser today',parent='none')
    check('a request quoted as an overall goal becomes a work card',L('作業の札として掲げた','as a work card') in request and 'p1' not in a.tool('list_context',candidates=True))
    a.tool('close_goal',id=goal(request))
    a.close()
    # After compaction the hook hands the conversation its own card and note back, and later notes stay with the card.
    conversation=uuid.uuid4().hex
    c=MCP('conversation',env={**ENV,'ANT_MEMORY_CLIENT':'claude-code','CLAUDE_CODE_SESSION_ID':conversation})
    def hook(event,**kw):
        p=subprocess.run([str(EXE),'hook'],cwd=PROJECT,env=ENV,creationflags=FLAGS,capture_output=True,text=True,encoding='utf-8',timeout=30,
                         input=json.dumps({'session_id':conversation,'cwd':str(PROJECT),'hook_event_name':event,**kw}))
        assert p.returncode==0,p.stderr
        (RUN/f'hook-{event}-{kw.get("source","")}.txt').write_text(p.stdout,encoding='utf-8')
        return p.stdout
    hook('SessionStart',source='startup')
    card=goal(c.tool('post_goal',title='Long work',parent='none'))
    note=mid(c.tool('write_context',content='Halfway through the long work'))
    resumed=hook('SessionStart',source='compact')
    check('compaction hands back the card and the note',card in resumed and note in resumed and 'additionalContext' in resumed)
    if EN:check('English: the continuation has no Japanese',not CJK.search(json.loads(resumed)['hookSpecificOutput']['additionalContext'].replace(raw.split('\n')[0],'')))  # record text is never translated
    check('notes after compaction stay with the card',card in c.tool('write_context',content='Finished the long work'))
    c.tool('close_goal',id=card)
    c.close()
    b=MCP('reconnected')
    b.tool('read_context',id=selected)
    check('search reference learns across reconnection',original in b.tool('search_context',query='quartzmemory',search_mode='bm25'))
    b.tool('read_context',id=selected,verdict='not_relevant')
    check('later rejection suppresses recall and past reads',original not in b.tool('search_context',query='quartzmemory',search_mode='bm25'))
    updated_raw=raw.replace('value=1','value=2')
    updated=mid(b.tool('correct_context',id=original,content=updated_raw,reason='fixture correction'))
    check('correction retains original Raw',b.tool('read_context',id=original).endswith(raw))
    check('new Raw readable',b.tool('read_context',id=updated).endswith(updated_raw))
    b.tool('retract_context',id=updated,reason='fixture withdrawal')
    check('retraction retains Raw',b.tool('read_context',id=updated).endswith(updated_raw))
    b.tool('retract_context',id=updated,reason='fixture restoration',restore=True)
    history=b.tool('read_context',id=updated,history=True)
    check('history keeps withdrawal, restoration and the corrected original','[retracted]' in history and '[restored]' in history and original in history)
    b.tool('shared_state',key='work.smoke',value={'phase':'test','n':1})
    b.tool('shared_state',key='work.smoke',expected_value={'n':1,'phase':'test'},value={'phase':'verified'})
    check('state CAS and exact read',json.loads(b.tool('shared_state',key='work.smoke'))=={'phase':'verified'})
    check('an older tool name still answers',json.loads(b.tool('get_state',key='work.smoke'))=={'phase':'verified'})
    unknown=mid(b.tool('write_context',kind='unknown',content='Fixture unresolved issue'))
    check('UNKNOWN listed',unknown in b.tool('list_context',unknowns=True))
    b.tool('write_context',kind='observation',parent_id=unknown,resolves_unknown=True,content='Fixture issue observed and resolved')
    check('resolved UNKNOWN leaves default list',unknown not in b.tool('list_context',unknowns=True))
    previous=goal(b.tool('post_goal',title='Completed other work',parent='none'));b.tool('close_goal',id=previous)
    current=goal(b.tool('post_goal',title='Current work',parent='none'))
    trace=b.tool('show_goals',id=previous,trace=True,token_budget=300)
    check('goal trace budget',estimate(trace)<=300)
    goals=b.tool('show_goals')
    check('viewing other work does not switch focus',current in goals and L('焦点','focus') in goals)
    report=mid(b.tool('write_context',content='Current work report'))
    db=project_db()
    with sqlite3.connect(db) as c:linked=c.execute('SELECT goal_id FROM goal_links WHERE memory_id=?',[report]).fetchone()
    check('report remains linked to current work',linked==(current,))
    b.tool('close_goal',id=current)
    inventory=b.tool('list_context');check('inventory is bounded and counted',estimate(inventory)<=1700 and L('件中',' of ') in inventory)
    if args.semantic:
        status=json.loads(command([EXE,'status']))
        check('embedding runtime loaded',status.get('embedding') is True)
        check(f'daemon language is {args.lang}',status.get('lang')==args.lang)
        semantic=b.tool('search_context',query=L('記録した決定を思い出す','remember the recorded decision'),search_mode='semantic',verbose=True,token_budget=2000)
        check('real semantic inference','semantic=ok' in semantic)
        expected_model=L('cl-nagoya/ruri-v3-70m','Xenova/all-MiniLM-L6-v2')
        for _ in range(200):
            with sqlite3.connect(db) as c:models={r[0].split(':')[0] for r in c.execute('SELECT DISTINCT model_id FROM embeddings')}
            if expected_model in models:break
            time.sleep(.1)
        check(f'records are embedded with {expected_model}',expected_model in models)
    b.close()
    if args.compat:
        for label, path in (('bin-bridge','bin/ant-memory.mjs'),('server-bridge','server/native-server.mjs')):
            bridge=MCP(label,['node',LAYOUT/path])
            check(label+' reports native version',bridge.init['serverInfo']['version']==VERSION)
            check(label+' exposes 12 native tools',len(bridge.rpc('tools/list',{})['tools'])==12)
            bridge.close()
    # The Viewer gets a separate OS-selected port and never opens a browser.
    with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    log=(RUN/'viewer.log').open('w',encoding='utf-8')
    viewer=subprocess.Popen([str(EXE),'viewer','--port',str(port),'--no-open'],cwd=PROJECT,env=ENV,creationflags=FLAGS,stdout=log,stderr=log)
    try:
        url=f'http://127.0.0.1:{port}'
        for _ in range(100):
            try:html=urllib.request.urlopen(url,timeout=1).read().decode();break
            except (OSError,urllib.error.URLError):time.sleep(.05)
        else:raise RuntimeError('viewer did not start')
        check('Viewer serves UI','ANTmemory' in html)
        workspaces=json.load(urllib.request.urlopen(url+'/api/workspaces',timeout=5))
        check('Viewer lists workspaces',PROJECT.name in json.dumps(workspaces))
        try:urllib.request.urlopen(urllib.request.Request(url+'/api/workspaces',data=b'{}',method='POST'),timeout=5);denied=False
        except urllib.error.HTTPError as e:denied=e.code==405
        check('Viewer remains read only',denied)
    finally:viewer.terminate();viewer.wait(timeout=5);log.close()
    if args.migration:
        legacy=RUN/'v2-store';legacy.mkdir()
        legacy_env={**ENV,'AGENT_STORE_PATH':str(legacy)}
        command(['node',REPO/'scripts/v2_fixture.mjs'],legacy_env)
        source=legacy/'store.db';before=hashlib.sha256(source.read_bytes()).hexdigest()
        migrated=RUN/'migration'
        command([EXE,'migrate','--rehearse','--from',source,'--out-dir',migrated,'--workspace-root',PROJECT])
        check('public 2.x migration leaves source DB unchanged',hashlib.sha256(source.read_bytes()).hexdigest()==before)
        converted=migrated/'v4.db'
        with sqlite3.connect(converted) as c:
            body=c.execute('SELECT content FROM memories WHERE id=?',['legacykeep']).fetchone()[0]
            withdrawn=c.execute('SELECT status FROM memory_state WHERE id=?',['legacygone']).fetchone()[0]
            state=c.execute('SELECT value_json FROM state WHERE key=?',['work.fixture']).fetchone()[0]
            extra=c.execute('SELECT count(*) FROM legacy_rows WHERE table_name=?',['fixture_annotations']).fetchone()[0]
        check('public 2.x Raw preserved',body=='Public v2 Raw: 原文🧠を保持する。')
        check('public 2.x lifecycle preserved',withdrawn=='retracted')
        check('public 2.x state preserved',json.loads(state)=={'phase':'preserved','count':2})
        check('public 2.x extra tables retained',extra==1)
    doctor=command([EXE,'doctor','--all'])
    check('doctor reads every store',PROJECT.name in doctor)
    (RUN/'result.json').write_text(json.dumps({'version':VERSION,'lang':args.lang,'checks':CHECKS,'calls':CALLS,'exe_sha256':hashlib.sha256(EXE.read_bytes()).hexdigest()},ensure_ascii=False,indent=2),encoding='utf-8')
    print(f'PASS {len(CHECKS)} checks; evidence: {RUN}',flush=True)
finally:
    for client in CLIENTS:client.close()
    subprocess.run([str(EXE),'drain'],cwd=PROJECT,env=ENV,creationflags=FLAGS,capture_output=True,timeout=30)
    if args.release_root:
        # Leave an extracted release as it was: its language stays the user's choice.
        if SETTINGS_BEFORE is None:SETTINGS.unlink(missing_ok=True)
        else:SETTINGS.write_bytes(SETTINGS_BEFORE)
