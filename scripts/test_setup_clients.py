"""setup_clients.py against made-up home folders: python scripts/test_setup_clients.py (writes only to a temporary folder)."""
import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

import setup_clients as s

OLD_SECTION = '# Mine\n\nkeep this\n\n## 永続メモリ（ant-memory）\n\nold text\n\n## Other\n\nkeep that\n'


class Setup(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = Path(self.tmp.name)
        self.home, self.hermes = base / 'home', base / 'hermes'
        for d in ('.claude', '.codex', '.gemini/config'):
            (self.home / d).mkdir(parents=True)
        self.hermes.mkdir()
        # An installation of its own, so the language is not written to the real one.
        root = base / 'install'
        (root / 'runtime/bin').mkdir(parents=True)
        exe = root / 'runtime/bin' / s.EXE.name
        exe.write_bytes(b'x')
        self.addCleanup(setattr, s, 'ROOT', s.ROOT)
        self.addCleanup(setattr, s, 'EXE', s.EXE)
        s.ROOT, s.EXE = root, exe

    def run_setup(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = s.main(['--lang', 'en', '--home', str(self.home), '--hermes-home', str(self.hermes), *args])
        self.assertEqual(code, 0, out.getvalue())
        return out.getvalue()

    def files(self):
        return {p: p.read_bytes() for d in (self.home, self.hermes) for p in d.rglob('*') if p.is_file()}

    def test_preview_writes_nothing_and_a_second_run_changes_nothing(self):
        self.assertIn('Preview only', self.run_setup())
        self.assertEqual(self.files(), {})
        self.run_setup('--apply')
        first = self.files()
        self.assertEqual({p.name for p in first}, {'.claude.json', 'CLAUDE.md', 'settings.json', 'config.toml', 'AGENTS.md', 'hooks.json',
                                                   'mcp_config.json', 'GEMINI.md', 'config.yaml', 'SOUL.md'})
        self.assertIn('Nothing to change', self.run_setup('--apply'))
        self.assertEqual(self.files(), first)

    def test_only_the_work_room_section_is_replaced(self):
        path = self.home / '.codex/AGENTS.md'
        path.write_text(OLD_SECTION, encoding='utf-8')
        self.run_setup('--apply', '--only', 'codex')
        new = path.read_text(encoding='utf-8')
        self.assertTrue(new.startswith('# Mine\n\nkeep this\n\n## Work room (ant-memory)\n'))
        self.assertTrue(new.endswith('\n\n## Other\n\nkeep that\n'))
        self.assertNotIn('old text', new)
        backup = next(path.parent.glob('AGENTS.md.bak-antmemory-*'))
        self.assertEqual(backup.read_text(encoding='utf-8'), OLD_SECTION)

    def test_older_hooks_are_updated_and_other_hooks_stay(self):
        codex, agy = self.home / '.codex/hooks.json', self.home / '.gemini/config/hooks.json'
        other = {'matcher': 'Bash', 'hooks': [{'type': 'command', 'command': 'other hook'}]}
        old_codex = {'matcher': s.CODEX_HOOKS['PreToolUse'], 'hooks': [{'type': 'command', 'command': '"C:/old/antmemory.exe" hook --client codex'}]}
        codex.write_text(json.dumps({'hooks': {'PreToolUse': [other, old_codex]}}), encoding='utf-8')

        def handler(event):  # the two spellings earlier versions wrote: with and without quotes
            q = '"' if event == 'SessionStart' else ''
            return {'type': 'command', 'command': f'{q}C:/old/antmemory.exe{q} hook --client antigravity --event {event}', 'timeout': 10}

        agy.write_text(json.dumps({'mine': {'keep': 1}, s.ANTIGRAVITY_HOOKS_KEY: {
            'SessionStart': [handler('SessionStart')], 'PostToolUse': [{'matcher': '^(view_file)$', 'hooks': [handler('PostToolUse')]}]}}), encoding='utf-8')
        self.run_setup('--apply')
        pre = json.loads(codex.read_text(encoding='utf-8'))['hooks']['PreToolUse']
        self.assertEqual(pre[0], other)
        self.assertEqual(len(pre), 2)
        self.assertIn(s.exe_text(), pre[1]['hooks'][0]['command'])
        new = json.loads(agy.read_text(encoding='utf-8'))
        self.assertEqual(new['mine'], {'keep': 1})
        self.assertEqual(new[s.ANTIGRAVITY_HOOKS_KEY]['PostToolUse'][0]['matcher'], s.ANTIGRAVITY_POST)
        self.assertIn('PreToolUse', new[s.ANTIGRAVITY_HOOKS_KEY])

    @unittest.skipUnless(s.os.name == 'nt', 'backslashes separate folders only on Windows')
    def test_the_same_command_in_another_spelling_is_kept(self):
        # Codex asks to trust a hook again when its text changes, so a spelling difference alone changes nothing.
        self.run_setup('--apply')
        exe = s.exe_text()
        for path in (self.home / '.codex/hooks.json', self.home / '.gemini/config/hooks.json', self.home / '.claude.json'):
            path.write_text(path.read_text(encoding='utf-8').replace(exe, exe.replace('/', '\\\\')), encoding='utf-8')
        yaml = self.hermes / 'config.yaml'
        yaml.write_text(yaml.read_text(encoding='utf-8').replace(f'"{exe}"', exe), encoding='utf-8')
        before = self.files()
        self.assertIn('Nothing to change', self.run_setup('--apply'))
        self.assertEqual(self.files(), before)

    def test_antigravity_hooks_changed_by_hand_are_left(self):
        self.run_setup('--apply')
        agy = self.home / '.gemini/config/hooks.json'
        data = json.loads(agy.read_text(encoding='utf-8'))
        data[s.ANTIGRAVITY_HOOKS_KEY]['SessionStart'][0]['command'] += ' --custom'
        agy.write_text(json.dumps(data), encoding='utf-8')
        self.assertIn('changed by hand', self.run_setup('--apply'))
        self.assertEqual(json.loads(agy.read_text(encoding='utf-8')), data)


if __name__ == '__main__':
    unittest.main()
