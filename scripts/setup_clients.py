"""Set up ANTmemory for Claude Code, Codex, Antigravity and Hermes in one step (Python 3.9+, standard library only).

    python scripts/setup_clients.py --lang en            # preview: shows what would change, writes nothing
    python scripts/setup_clients.py --lang en --apply    # write
    python scripts/setup_clients.py --lang ja --apply --only codex   # one client (repeatable)

For each client found on this machine it:
  1. registers the MCP server "ant-memory": <this folder>/runtime/bin/antmemory(.exe) serve, env ANT_MEMORY_CLIENT=<client>
  2. writes the work-room section into the client's global instructions (scripts/global_instructions[.en].md)
  3. adds ANTmemory's hooks (Claude Code, Codex, Antigravity), which let it see conversation generations and the files
     an agent read or edited. Codex asks you to trust new hooks once (in Codex: Settings > Hooks).
and once for this installation:
  4. writes the language to <this folder>/runtime/settings.json (every client shares one daemon, so the language is per installation)

Only the ant-memory entry, the work-room section and ANTmemory's own hooks are touched. Every changed file is backed up
beside itself as <name>.bak-antmemory-<time>. Close running clients first: some (Claude Code) rewrite their settings while open.
Skip parts with --no-mcp / --no-instructions / --no-hooks. The manual steps are in README.md ("Set up clients by hand").
"""
import argparse
import datetime
import json
import os
import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / 'runtime' / 'bin' / ('antmemory.exe' if os.name == 'nt' else 'antmemory')
SOURCES = {'ja': ROOT / 'scripts' / 'global_instructions.md', 'en': ROOT / 'scripts' / 'global_instructions.en.md'}
# The work-room section starts at one of these headings (either language, and the older name) and runs to the next
# "## " heading or an "@file.md" import line.
HEADINGS = ('## 仕事部屋（ant-memory）', '## Work room (ant-memory)', '## 永続メモリ（ant-memory）')
CLIENTS = ('claude-code', 'codex', 'antigravity', 'hermes')
CLAUDE_HOOKS = {'SessionStart': None, 'UserPromptSubmit': None, 'PostToolUse': 'Read|Edit|Write|MultiEdit|NotebookEdit'}
# Codex and Antigravity: the groups used since 4.x; existing installations are updated in place.
CODEX_HOOKS = {
    'SessionStart': 'startup|resume|clear|fork',
    'PostCompact': '*',
    'PreToolUse': r'^mcp__ant[-_]memory__.*$',
    'PostToolUse': r'^(Bash|apply_patch|Read|Edit|Write|MultiEdit|NotebookEdit|view_image|mcp__filesystem__read_(file|text_file))$',
}
ANTIGRAVITY_HOOKS_KEY = 'ant-memory-native-v4'  # the name existing installations use; kept so they are updated, not doubled
ANTIGRAVITY_PRE = r'^(call_mcp_tool|mcp__ant[-_]memory__.*|mcp_ant[-_]memory_.*)$'
ANTIGRAVITY_POST = r'^(read_file|write_file|edit_file|view_file|write_to_file|replace_file_content|multi_replace_file_content)$'
ANTIGRAVITY_COMMAND = re.compile(r'^"?[^"]*antmemory(?:\.exe)?"? hook --client antigravity --event \w+$')  # as this script writes it
HOOK_COMMAND = re.compile(r'antmemory(?:\.exe)?"?\s+hook\b')


class Plan:
    """Collects (path, new text) pairs and the lines shown to the user; writes only with --apply."""

    def __init__(self, apply: bool):
        self.apply, self.writes, self.notes = apply, [], []
        self.stamp = datetime.datetime.now().strftime('%Y%m%d-%H%M%S')

    def change(self, client: str, what: str, path: Path, old: 'str | None', new: str, verb: str):
        if old == new:
            print(f'  {client:<12} {what:<13} already set     {path}')
            return
        print(f'  {client:<12} {what:<13} {verb:<15} {path}')
        self.writes.append((path, old, new))

    def note(self, text: str):
        self.notes.append(text)

    def write(self):
        for path, old, new in self.writes:
            current = path.read_text(encoding='utf-8-sig') if path.exists() else None
            if current != old:
                raise SystemExit(f'{path} changed while this script ran; nothing more written. Run it again.')
            if path.exists():
                backup = path.with_name(f'{path.name}.bak-antmemory-{self.stamp}')
                shutil.copy2(path, backup)
            path.parent.mkdir(parents=True, exist_ok=True)
            temp = path.with_name(f'.{path.name}.antmemory-{self.stamp}.tmp')
            temp.write_text(new, encoding='utf-8', newline='\n')
            os.replace(temp, path)


def read(path: Path) -> 'str | None':
    return path.read_text(encoding='utf-8-sig') if path.exists() else None


def exe_text() -> str:
    return EXE.as_posix()


def same_command(old: 'str | None', new: str) -> bool:
    """Whether both run the same thing, whatever the spelling (backslashes, quotes that are not needed)."""
    def plain(c: str) -> str:
        c = c.replace('\\', '/') if os.name == 'nt' else c
        c = c if ' ' in exe_text() else c.replace('"', '')
        return c.lower() if os.name == 'nt' else c
    return bool(old) and plain(old) == plain(new)


def keep_spelling(old: 'str | None', new: str) -> str:
    """The existing command if it runs the same thing: Codex asks to trust a hook again when its text changes."""
    return old if same_command(old, new) else new


# ---- global instructions ---------------------------------------------------------------------------------------

def replace_section(text: str, block: str) -> str:
    lines = text.split('\n')
    start = next((i for i, l in enumerate(lines) if l.strip() in HEADINGS), None)
    block_lines = block.rstrip('\n').split('\n')
    if start is None:
        body = text.rstrip('\n')
        return (body + '\n\n' if body else '') + '\n'.join(block_lines) + '\n'
    end = len(lines)
    for i in range(start + 1, len(lines)):
        l = lines[i]
        if l.startswith('## ') or (l.startswith('@') and l.strip().endswith('.md')):
            end = i
            break
    tail = lines[end:]
    return '\n'.join(lines[:start] + block_lines + ([''] if tail else []) + tail).rstrip('\n') + '\n'


def instructions(plan: Plan, client: str, path: Path, block: str):
    old = read(path)
    new = replace_section(old or '', block)
    had = old is not None and any(h in old for h in HEADINGS)
    plan.change(client, 'instructions', path, old, new, 'replace section' if had else 'add section')


# ---- MCP: JSON files (Claude Code, Antigravity) ------------------------------------------------------------------

def merged_entry(old: 'dict | None', client: str, typed: bool) -> dict:
    entry = dict(old or {})
    if typed:
        entry.setdefault('type', 'stdio')
    entry['command'] = keep_spelling(entry.get('command'), exe_text())
    entry['args'] = ['serve']
    env = dict(entry.get('env') or {})
    env['ANT_MEMORY_CLIENT'] = env.get('ANT_MEMORY_CLIENT') or client
    # The language now lives in runtime/settings.json; a leftover variable here would override it for this client only.
    env.pop('ANT_MEMORY_LANG', None)
    entry['env'] = env
    return entry


def mcp_json(plan: Plan, client: str, path: Path, typed: bool):
    old = read(path)
    data = json.loads(old) if old and old.strip() else {}
    servers = data.setdefault('mcpServers', {})
    before = servers.get('ant-memory')
    servers['ant-memory'] = merged_entry(before, client, typed)
    new = json.dumps(data, ensure_ascii=False, indent=2) + '\n'
    if old is not None and before == servers['ant-memory']:
        new = old
    plan.change(client, 'MCP server', path, old, new, 'update entry' if before else 'add entry')


# ---- MCP: Codex config.toml ------------------------------------------------------------------------------------

TOML_HEADER = re.compile(r'''^\[mcp_servers\.(?:ant-memory|"ant-memory"|'ant-memory')\]\s*(?:#.*)?$''')
TOML_SUB = re.compile(r'''^\[mcp_servers\.(?:ant-memory|"ant-memory"|'ant-memory')\.''')


def mcp_codex(plan: Plan, path: Path):
    old = read(path)
    text = old or ''
    lines = text.split('\n')
    start = next((i for i, l in enumerate(lines) if TOML_HEADER.match(l.strip())), None)
    command = f'command = {json.dumps(exe_text())}'
    if start is None:
        block = ['[mcp_servers.ant-memory]', command, 'args = ["serve"]', 'env = { ANT_MEMORY_CLIENT = "codex" }']
        body = text.rstrip('\n')
        new = (body + '\n\n' if body else '') + '\n'.join(block) + '\n'
        plan.change('codex', 'MCP server', path, old, new, 'add entry')
        return
    end = len(lines)
    for i in range(start + 1, len(lines)):
        s = lines[i].strip()
        if s.startswith('[') and not TOML_SUB.match(s):
            end = i
            break
    out, i, seen_command, seen_args = lines[:start + 1], start + 1, False, False
    in_main = True
    while i < end:
        l, s = lines[i], lines[i].strip()
        if s.startswith('['):
            in_main = False
        if in_main and re.match(r'command\s*=', s):
            out.append(command); seen_command = True
        elif in_main and re.match(r'args\s*=', s):
            # An array may span lines; replace it whole.
            while ']' not in lines[i].split('#')[0] and i + 1 < end:
                i += 1
            out.append('args = ["serve"]'); seen_args = True
        else:
            out.append(l)
        i += 1
    block_text = '\n'.join(lines[start:end])
    if not seen_command:
        out.insert(start + 1, command)
    if not seen_args:
        out.insert(start + 2, 'args = ["serve"]')
    if 'ANT_MEMORY_CLIENT' not in block_text:
        plan.note(f'Codex: add ANT_MEMORY_CLIENT = "codex" to the env of [mcp_servers.ant-memory] in {path} (left as it is).')
    if 'ANT_MEMORY_LANG' in block_text:
        plan.note(f'Codex: remove ANT_MEMORY_LANG from [mcp_servers.ant-memory] in {path}; the language is in runtime/settings.json now.')
    new = '\n'.join(out + lines[end:])
    plan.change('codex', 'MCP server', path, old, new, 'update entry')


# ---- MCP: Hermes config.yaml -----------------------------------------------------------------------------------

def indent_of(line: str) -> int:
    return len(line) - len(line.lstrip(' '))


def mcp_hermes(plan: Plan, path: Path):
    old = read(path)
    text = old or ''
    lines = text.split('\n')
    command = json.dumps(exe_text())  # a JSON string is a valid YAML double-quoted scalar

    def entry(ind: int) -> list:
        # Follow the file's own indentation step (the observed Hermes files use 2; some hand-written ones use 4).
        step = ' ' * ind
        sub = ' ' * ind + step
        return [' ' * ind + 'ant-memory:', f'{sub}command: {command}', f'{sub}args:', f'{sub}- serve',
                f'{sub}env:', f'{sub}{step}ANT_MEMORY_CLIENT: hermes', f'{sub}enabled: true']

    key = next((i for i, l in enumerate(lines) if re.match(r'^mcp_servers:', l)), None)
    if key is None:
        body = text.rstrip('\n')
        new = (body + '\n\n' if body else '') + '\n'.join(['mcp_servers:'] + entry(2)) + '\n'
        plan.change('hermes', 'MCP server', path, old, new, 'add entry')
        return
    if not re.match(r'^mcp_servers:\s*(#.*)?$', lines[key]):
        plan.note(f'Hermes: mcp_servers in {path} is written inline; add the ant-memory entry by hand (README.md).')
        return
    end = len(lines)
    for i in range(key + 1, len(lines)):
        if lines[i].strip() and not lines[i].lstrip().startswith('#') and indent_of(lines[i]) == 0:
            end = i
            break
    children = [indent_of(l) for l in lines[key + 1:end] if l.strip() and not l.lstrip().startswith('#')]
    ind = min(children) if children else 2
    at = next((i for i in range(key + 1, end) if indent_of(lines[i]) == ind and re.match(r'''^["']?ant-memory["']?:\s*$''', lines[i].strip())), None)
    if at is None:
        new = '\n'.join(lines[:key + 1] + entry(ind) + lines[key + 1:])
        plan.change('hermes', 'MCP server', path, old, new, 'add entry')
        return
    stop = end
    for i in range(at + 1, end):
        if lines[i].strip() and indent_of(lines[i]) <= ind:
            stop = i
            break
    inner = [indent_of(l) for l in lines[at + 1:stop] if l.strip() and not l.lstrip().startswith('#')]
    sub = min(inner) if inner else ind * 2
    out, replaced = list(lines), False
    for i in range(at + 1, stop):
        if re.match(r'^\s+command:', lines[i]) and indent_of(lines[i]) == sub:
            if not same_command(lines[i].split(':', 1)[1].strip().strip('"\''), exe_text()):
                out[i] = ' ' * sub + f'command: {command}'
            replaced = True
    block_text = '\n'.join(lines[at:stop])
    if not replaced:
        out.insert(at + 1, ' ' * sub + f'command: {command}')
    if 'serve' not in block_text:
        plan.note(f'Hermes: check that the ant-memory args in {path} are [serve].')
    if 'ANT_MEMORY_CLIENT' not in block_text:
        plan.note(f'Hermes: add ANT_MEMORY_CLIENT: hermes to the env of ant-memory in {path} (left as it is).')
    if 'ANT_MEMORY_LANG' in block_text:
        plan.note(f'Hermes: remove ANT_MEMORY_LANG from ant-memory in {path}; the language is in runtime/settings.json now.')
    plan.change('hermes', 'MCP server', path, old, '\n'.join(out), 'update entry')


# ---- Claude Code hooks -----------------------------------------------------------------------------------------

def claude_hooks(plan: Plan, path: Path):
    old = read(path)
    data = json.loads(old) if old and old.strip() else {}
    hooks = data.setdefault('hooks', {})
    command = f'"{exe_text()}" hook'
    for event, matcher in CLAUDE_HOOKS.items():
        groups = hooks.setdefault(event, [])
        found = False
        for group in groups:
            for h in group.get('hooks', []):
                if HOOK_COMMAND.search(h.get('command', '')):
                    h['command'] = keep_spelling(h['command'], command)
                    found = True
        if not found:
            group = {'hooks': [{'type': 'command', 'command': command}]}
            if matcher:
                group = {'matcher': matcher, **group}
            groups.append(group)
    new = json.dumps(data, ensure_ascii=False, indent=2) + '\n'
    if old is not None and json.loads(old) == data:
        new = old
    plan.change('claude-code', 'hooks', path, old, new, 'add hooks' if old is None or 'antmemory' not in old else 'update hooks')


def codex_hooks(plan: Plan, path: Path):
    old = read(path)
    data = json.loads(old) if old and old.strip() else {}
    hooks = data.setdefault('hooks', {})
    command = f'"{exe_text()}" hook --client codex'
    if os.name == 'nt':
        command = '& ' + command  # Codex runs hooks through PowerShell on Windows; a quoted path alone is not a call
    for event, matcher in CODEX_HOOKS.items():
        groups = hooks.setdefault(event, [])
        found = False
        for group in groups:
            for h in group.get('hooks', []):
                if HOOK_COMMAND.search(h.get('command', '')):
                    h['command'] = keep_spelling(h['command'], command)
                    found = True
        if not found:
            groups.append({'matcher': matcher, 'hooks': [{'type': 'command', 'command': command, 'timeout': 10}]})
    new = json.dumps(data, ensure_ascii=False, indent=2) + '\n'
    if old is not None and json.loads(old) == data:
        new = old
    plan.change('codex', 'hooks', path, old, new, 'update hooks' if old and 'antmemory' in old else 'add hooks')
    if new != old:
        plan.note('Codex: trust the new ANTmemory hooks once in Codex (Settings > Hooks); until then Codex does not run them.')


def antigravity_hooks(plan: Plan, path: Path):
    old = read(path)
    data = json.loads(old) if old and old.strip() else {}

    def handler(event: str) -> dict:
        command = f'"{exe_text()}" hook --client antigravity --event {event}'
        return {'type': 'command', 'command': keep_spelling(written.get(event), command), 'timeout': 10}

    before = data.get(ANTIGRAVITY_HOOKS_KEY)
    written = {}
    for g in (before or {}).values():
        for x in g:
            for h in x.get('hooks', [x]):
                written[h.get('command', '').rsplit(' ', 1)[-1]] = h.get('command')
    if before and not all(ANTIGRAVITY_COMMAND.match(h.get('command', '')) for g in before.values() for x in g for h in x.get('hooks', [x])):
        plan.note(f'Antigravity: "{ANTIGRAVITY_HOOKS_KEY}" in {path} was changed by hand; left as it is.')
        return
    data[ANTIGRAVITY_HOOKS_KEY] = {
        'SessionStart': [handler('SessionStart')],
        'PreToolUse': [{'matcher': ANTIGRAVITY_PRE, 'hooks': [handler('PreToolUse')]}],
        'PostToolUse': [{'matcher': ANTIGRAVITY_POST, 'hooks': [handler('PostToolUse')]}],
    }
    new = json.dumps(data, ensure_ascii=False, indent=2) + '\n'
    if old is not None and json.loads(old) == data:
        new = old
    plan.change('antigravity', 'hooks', path, old, new, 'update hooks' if before else 'add hooks')


# ---- language --------------------------------------------------------------------------------------------------

def language(plan: Plan, lang: str):
    path = ROOT / 'runtime' / 'settings.json'
    old = read(path)
    data = json.loads(old) if old and old.strip() else {}
    data['lang'] = lang
    new = json.dumps(data, ensure_ascii=False, indent=2) + '\n'
    if old is not None and json.loads(old) == data:
        new = old
    plan.change('(all)', 'language', path, old, new, f'set "{lang}"')


# ---- main ------------------------------------------------------------------------------------------------------

def hermes_home(home: Path, given: 'Path | None') -> Path:
    if given:
        return given
    if os.environ.get('HERMES_HOME'):
        return Path(os.environ['HERMES_HOME'])
    local = os.environ.get('LOCALAPPDATA')
    if os.name == 'nt' and local and (Path(local) / 'hermes').is_dir() and home == Path.home():
        return Path(local) / 'hermes'
    return home / '.hermes'


def main(argv: 'list | None' = None) -> int:
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8')
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--lang', required=True, choices=sorted(SOURCES), help='language of ANTmemory and of the instructions')
    p.add_argument('--apply', action='store_true', help='write the changes (default: preview only)')
    p.add_argument('--only', action='append', choices=CLIENTS, help='only this client (repeatable)')
    p.add_argument('--no-mcp', action='store_true')
    p.add_argument('--no-instructions', action='store_true')
    p.add_argument('--no-hooks', action='store_true')
    p.add_argument('--home', type=Path, default=Path.home(), help='home folder to configure (for tests)')
    p.add_argument('--hermes-home', type=Path, help='Hermes folder (default: HERMES_HOME, %%LOCALAPPDATA%%/hermes or ~/.hermes)')
    a = p.parse_args(argv)
    if not EXE.is_file():
        print(f'{EXE} is missing. Extract the whole release ZIP, or build and run "antmemory install" first.')
        return 2
    home = a.home
    block = SOURCES[a.lang].read_text(encoding='utf-8').replace('{ROOT}', ROOT.as_posix())
    gemini_config = home / '.gemini' / 'config'
    hh = hermes_home(home, a.hermes_home)
    found = {
        'claude-code': (home / '.claude').is_dir() or (home / '.claude.json').is_file(),
        'codex': (home / '.codex').is_dir(),
        'antigravity': (home / '.gemini').is_dir(),
        'hermes': hh.is_dir(),
    }
    plan = Plan(a.apply)
    print(f'ANTmemory: {ROOT}')
    print(f'  executable: {EXE}')
    language(plan, a.lang)
    for client in CLIENTS:
        if a.only and client not in a.only:
            continue
        if not found[client]:
            print(f'  {client:<12} not found on this machine; skipped')
            continue
        if client == 'claude-code':
            if not a.no_mcp:
                mcp_json(plan, client, home / '.claude.json', typed=True)
            if not a.no_instructions:
                instructions(plan, client, home / '.claude' / 'CLAUDE.md', block)
            if not a.no_hooks:
                claude_hooks(plan, home / '.claude' / 'settings.json')
        elif client == 'codex':
            if not a.no_mcp:
                mcp_codex(plan, home / '.codex' / 'config.toml')
            if not a.no_instructions:
                instructions(plan, client, home / '.codex' / 'AGENTS.md', block)
            if not a.no_hooks:
                codex_hooks(plan, home / '.codex' / 'hooks.json')
        elif client == 'antigravity':
            if not a.no_mcp:
                config = gemini_config if gemini_config.is_dir() else home / '.gemini' / 'antigravity'
                mcp_json(plan, client, config / 'mcp_config.json', typed=False)
            if not a.no_instructions:
                instructions(plan, client, home / '.gemini' / 'GEMINI.md', block)
            if not a.no_hooks:
                if gemini_config.is_dir():
                    antigravity_hooks(plan, gemini_config / 'hooks.json')
                else:
                    plan.note('Antigravity: hooks are set up only where ~/.gemini/config exists (newer Antigravity); skipped.')
        elif client == 'hermes':
            if not a.no_mcp:
                mcp_hermes(plan, hh / 'config.yaml')
            if not a.no_instructions:
                instructions(plan, client, hh / 'SOUL.md', block)
    for n in plan.notes:
        print('  note: ' + n)
    if not plan.writes:
        print('Nothing to change.')
        return 0
    if not a.apply:
        print(f'Preview only: {len(plan.writes)} file(s) would change. Run again with --apply to write them.')
        return 0
    plan.write()
    print(f'Wrote {len(plan.writes)} file(s); each previous file is kept as <name>.bak-antmemory-{plan.stamp}.')
    print(f'Next: restart the clients (or reconnect MCP). If ANTmemory was already running, first run "{EXE}" drain so the daemon restarts with the new language.')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
