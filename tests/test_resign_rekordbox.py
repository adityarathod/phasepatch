"""Exercise the signing workflow in a temporary app with mocked privileged tools."""
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'resign_rekordbox.sh'
KEY = 'com.apple.security.get-task-allow'
DISPATCH = r'''
import os
from pathlib import Path
import shutil
import subprocess
import sys

command = Path(sys.argv[0]).name
args = sys.argv[1:]
mode = os.environ['TEST_MODE']
app = Path(os.environ['TEST_APP'])
with open(os.environ['TEST_LOG'], 'a') as log:
    log.write(command + ' ' + repr(args) + '\n')
if command == 'sudo':
    if args == ['-v']:
        sys.exit(0)
    assert args[0] in ('mktemp', 'ditto', 'codesign', 'test', 'mv', 'rm')
    sys.exit(subprocess.call(args))
if command == 'pgrep':
    sys.exit(0 if mode == 'running' else 2 if mode == 'process_error' else 1)
if command == 'ditto':
    if mode == 'copy_failure':
        sys.exit(1)
    shutil.copytree(*args)
elif command == 'codesign':
    target = Path(args[-1])
    if '-d' in args:
        assert '--xml' in args and ':-' not in args
        if mode == 'empty' and target == app:
            sys.exit(0)
        if mode == 'invalid' and target == app:
            print('not a plist')
        else:
            sys.stdout.buffer.write((target / 'entitlements.plist').read_bytes())
    elif '--sign' in args:
        assert '--deep' not in args and '--remove-signature' not in args
        (target / 'signed').touch()
        if mode == 'sign_failure':
            sys.exit(1)
        shutil.copyfile(args[args.index('--entitlements') + 1], target / 'entitlements.plist')
        if mode in ('wrong_entitlement', 'lost_entitlement'):
            import plistlib
            data = plistlib.loads((target / 'entitlements.plist').read_bytes())
            if mode == 'wrong_entitlement':
                data['com.apple.security.get-task-allow'] = False
            else:
                del data['nested']
            (target / 'entitlements.plist').write_bytes(plistlib.dumps(data))
    elif '--verify' in args:
        assert '--deep' in args and '--strict' in args
        if mode == 'stage_verify_failure' or (mode == 'installed_verify_failure' and target == app):
            sys.exit(1)
    else:
        raise AssertionError(args)
elif command == 'mv':
    if mode == 'install_failure' and Path(args[0]).name == 'rekordbox.app' and Path(args[1]) == app:
        sys.exit(1)
    sys.exit(subprocess.call(['/bin/mv', *args]))
elif command == 'spctl':
    sys.exit(1)
else:
    raise AssertionError(command)
'''


class ResignTests(unittest.TestCase):
    def run_case(self, mode='success', initial=False, reply='y\n'):
        with tempfile.TemporaryDirectory(prefix='rkbx-sign-test.') as directory:
            root = Path(directory)
            app = root / 'apps with spaces' / 'rekordbox.app'
            app.mkdir(parents=True)
            data = {'nested': {'keep': True}, 'audio': True}
            if initial is not None:
                data[KEY] = initial
            original = plistlib.dumps(data)
            (app / 'entitlements.plist').write_bytes(original)
            (app / 'original-marker').write_text('original')
            script = root / 'resign.sh'
            script.write_text(SCRIPT.read_text().replace(
                "APP='/Applications/rekordbox 7/rekordbox.app'", f"APP='{app}'"))
            commands = root / 'bin'
            commands.mkdir()
            dispatcher = commands / 'dispatcher'
            dispatcher.write_text(f'#!{sys.executable}\n' + DISPATCH)
            dispatcher.chmod(0o755)
            for name in ['sudo', 'pgrep', 'ditto', 'codesign', 'mv', 'spctl']:
                (commands / name).symlink_to(dispatcher)
            log = root / 'commands.log'
            env = dict(os.environ, PATH=f'{commands}:/usr/bin:/bin:/usr/sbin:/sbin',
                       TEST_MODE=mode, TEST_APP=str(app), TEST_LOG=str(log), TMPDIR=str(root))
            result = subprocess.run(['/bin/bash', str(script)], input=reply, text=True,
                                    capture_output=True, env=env)
            output = result.stdout + result.stderr
            calls = log.read_text()
            success = mode == 'success' and reply == 'y\n'
            self.assertEqual(result.returncode == 0, success or reply == 'n\n', output)
            self.assertTrue(app.is_dir(), output)
            self.assertEqual(list(root.glob('rekordbox-resign.*')), [], output)
            backups = list(app.parent.glob('.rekordbox-resign.*/original.app'))
            if success:
                self.assertTrue((app / 'signed').exists(), output)
                expected = dict(data, **{KEY: True})
                self.assertEqual(plistlib.loads((app / 'entitlements.plist').read_bytes()), expected)
                self.assertEqual(len(backups), 1, output)
                self.assertEqual((backups[0] / 'entitlements.plist').read_bytes(), original)
                self.assertFalse((backups[0] / 'signed').exists())
            else:
                self.assertEqual((app / 'entitlements.plist').read_bytes(), original, output)
                self.assertFalse((app / 'signed').exists(), output)
                self.assertEqual(list(app.parent.glob('.rekordbox-resign.*')), [], output)
            if mode in ('empty', 'invalid', 'running', 'process_error') or reply == 'n\n':
                self.assertNotIn('sudo ', calls)

    def test_success_sets_boolean_true_and_preserves_nested_entitlements(self):
        for initial in (None, False, True, 'false'):
            with self.subTest(initial=initial):
                self.run_case(initial=initial)

    def test_failures_preserve_or_restore_original(self):
        for mode in ('empty', 'invalid', 'running', 'process_error', 'copy_failure',
                     'sign_failure', 'stage_verify_failure', 'wrong_entitlement',
                     'lost_entitlement', 'install_failure', 'installed_verify_failure'):
            with self.subTest(mode=mode):
                self.run_case(mode)

    def test_cancel_does_not_request_privileges(self):
        self.run_case(reply='n\n')


if __name__ == '__main__':
    unittest.main()
