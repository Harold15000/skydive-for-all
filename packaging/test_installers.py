# SPDX-License-Identifier: MIT
"""Offline installer checks. No application, credentials, desktop or live install."""

from base64 import b64encode
import os
from pathlib import Path
import select
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

try:
    import grp
    import pty
    import pwd
    import termios
except ImportError:  # Windows, where only the tests of its own installer run.
    grp = pty = pwd = termios = None

HERE = Path(__file__).resolve().parent
APP = 'skydive-for-all'
DOCS = ('LICENSE', 'NOTICE', 'THIRD-PARTY.txt')


@unittest.skipUnless(sys.platform == 'linux', 'only on Linux')
class Linux(unittest.TestCase):
    def setUp(self):
        self.addCleanup(os.umask, os.umask(0o077))
        temp = tempfile.TemporaryDirectory(prefix='test install ', dir=HERE)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.home = self.root / "Someone's Home"
        self.home.mkdir(mode=0o700)
        self.base = self.home / '.local/share'
        self.data = self.base / APP
        self.exe = self.home / '.local/bin' / APP
        self.desktop = self.base / 'applications' / (APP + '.desktop')
        self.src = self.root / 'extracted package'
        self.src.mkdir(mode=0o700)
        for name in (*DOCS, 'skydive.png'):
            (self.src / name).write_bytes(name.encode())
        (self.src / APP).write_text('#!/bin/sh\ntouch "$HOME/was-run"\n')
        self.script = self.src / 'install.sh'
        installer = HERE / 'linux/install.sh'
        self.assertTrue(installer.is_file(), 'missing Linux distribution script')
        shutil.copy2(installer, self.script)
        self.env = {'HOME': str(self.home), 'PATH': '/usr/bin:/bin'}

    def install(self, *args, success=True):
        result = subprocess.run(['/bin/sh', str(self.script), *args], cwd=self.root,
                                env=self.env, input=b'', capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, success, result)
        self.assertFalse((self.home / 'was-run').exists())
        return result.stdout + result.stderr

    def test_per_user_install(self):
        self.assertTrue(os.access(self.script, os.X_OK))
        old = self.base / 'another-app'
        old.mkdir(parents=True)
        (old / 'keep').write_bytes(b'old')
        (self.src / 'unexpected').write_bytes(b'ignore')
        output = self.install('--no-key')
        self.assertIn(b'pw-record', output)
        self.assertEqual(self.exe.read_bytes(), (self.src / APP).read_bytes())
        self.assertEqual(stat.S_IMODE(self.exe.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(self.data.stat().st_mode), 0o700)
        self.assertEqual((old / 'keep').read_bytes(), b'old')
        self.assertFalse(old.is_symlink())
        lines = dict(line.split('=', 1) for line in self.desktop.read_text().splitlines() if '=' in line)
        self.assertEqual(lines['Name'], 'Skydive for All')
        self.assertEqual(lines['Type'], 'Application')
        self.assertEqual(lines['Terminal'], 'false')
        self.assertEqual(shlex.split(lines['Exec'])[-1], str(self.exe))
        icon = Path(lines['Icon'])
        self.assertEqual(icon.read_bytes(), (self.src / 'skydive.png').read_bytes())
        for name in DOCS:
            self.assertEqual((icon.parent / name).read_bytes(), (self.src / name).read_bytes())
        self.assertFalse((self.data / 'key.txt').exists())
        self.assertFalse((self.data / (APP + '.conf')).exists())
        self.assertFalse(list(self.home.rglob('unexpected')))
        self.assertFalse((self.home / '.config').exists())
        self.assertFalse((self.home / '.profile').exists())

    def test_xdg_update_preserves_data(self):
        custom = self.root / 'user data'
        self.env['XDG_DATA_HOME'] = str(custom)
        self.install()
        data = custom / APP
        self.assertTrue((custom / 'applications' / self.desktop.name).is_file())
        self.assertFalse(self.base.exists())
        for name in ('key.txt', APP + '.conf', 'token', 'recipes.json'):
            (data / name).write_bytes(b'preserve')
        self.install()
        (self.src / APP).write_bytes(b'update')
        (self.src / 'LICENSE').write_bytes(b'updated license')
        self.install()
        self.assertEqual(self.exe.read_bytes(), b'update')
        self.assertEqual((data / 'package/LICENSE').read_bytes(), b'updated license')
        for name in ('key.txt', APP + '.conf', 'token', 'recipes.json'):
            self.assertEqual((data / name).read_bytes(), b'preserve')

    def test_modified_launcher_blocks_entire_update(self):
        self.install()
        original = self.exe.read_bytes()
        self.desktop.write_bytes(b'other launcher')
        (self.src / APP).write_bytes(b'new release')
        self.install(success=False)
        self.assertEqual(self.exe.read_bytes(), original)
        self.assertEqual(self.desktop.read_bytes(), b'other launcher')

    def test_unmanaged_executable(self):
        self.exe.parent.mkdir(parents=True)
        self.exe.write_bytes(b'other program')
        self.install(success=False)
        self.assertEqual(self.exe.read_bytes(), b'other program')
        self.assertFalse(self.desktop.exists())

    def test_unmanaged_launcher(self):
        self.desktop.parent.mkdir(parents=True)
        self.desktop.write_bytes(b'other launcher')
        self.install(success=False)
        self.assertFalse(self.exe.exists())
        self.assertEqual(self.desktop.read_bytes(), b'other launcher')

    def test_dangling_executable(self):
        self.exe.parent.mkdir(parents=True)
        self.exe.symlink_to(self.root / 'absent')
        self.install(success=False)
        self.assertTrue(self.exe.is_symlink())
        self.assertFalse((self.root / 'absent').exists())

    def test_missing_and_linked_payload(self):
        notice = self.src / 'NOTICE'
        notice.unlink()
        self.install(success=False)
        notice.symlink_to(self.src / 'LICENSE')
        self.install(success=False)
        self.assertFalse(self.exe.exists())
        self.assertFalse(self.desktop.exists())

    def test_linked_directory_component(self):
        elsewhere = self.root / 'elsewhere'
        elsewhere.mkdir()
        (self.home / '.local').symlink_to(elsewhere)
        self.install(success=False)
        self.assertEqual(list(elsewhere.iterdir()), [])

    def test_no_unsafe_launcher_or_relative_xdg(self):
        for value in ('', 'relative', '../relative', str(self.home / '..' / 'escape'),
                      str(self.home / 'bad\nExec=oops'), str(self.home / 'a" %F')):
            with self.subTest(value=value):
                self.env['XDG_DATA_HOME'] = value
                self.install(success=False)
                self.assertFalse(self.exe.exists())

    def test_folders_of_a_user_with_a_group_of_their_own(self):
        # With umask 002, as in Ubuntu or Fedora, folders are writable by the group.
        group = grp.getgrgid(self.root.stat().st_gid)
        own = group.gr_name == pwd.getpwuid(os.geteuid()).pw_name and not set(group.gr_mem) - {group.gr_name}
        self.exe.parent.mkdir(parents=True)
        for folder in (self.src, self.home, self.home / '.local', self.exe.parent):
            folder.chmod(0o775)
        self.install(success=own)
        self.assertEqual(self.exe.exists(), own)

    def test_folders_that_anybody_can_write(self):
        for folder in (self.src, self.home):
            with self.subTest(folder=folder.name):
                folder.chmod(0o777)
                self.assertIn(b'other users can write', self.install(success=False))
                folder.chmod(0o700)
                self.assertFalse(self.exe.exists())

    def test_non_private_data(self):
        self.data.mkdir(parents=True)
        self.data.chmod(0o755)
        self.install(success=False)
        self.assertEqual(stat.S_IMODE(self.data.stat().st_mode), 0o755)
        self.assertFalse(self.exe.exists())

    def interact(self, text, *, success=True, race=False):
        # A local pseudo-terminal only; never the developer's controlling tty.
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        before = termios.tcgetattr(slave)
        with subprocess.Popen([str(self.script)], cwd=self.root, env=self.env,
                              stdin=slave, stdout=slave, stderr=slave, start_new_session=True) as proc:
            output = b''
            try:
                while b'Enter to skip' not in output:
                    if not select.select([master], [], [], 2)[0]:
                        self.fail('missing key prompt')
                    output += os.read(master, 4096)
                self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                if race:
                    (self.data / 'key.txt').write_bytes(b'preserve')
                os.write(master, text + b'\n')
                status = proc.wait(timeout=3)
                while select.select([master], [], [], 0)[0]:
                    output += os.read(master, 4096)
                self.assertEqual(status == 0, success)
                self.assertEqual(termios.tcgetattr(slave), before)
                if text:
                    self.assertNotIn(text, output)
            finally:
                if proc.poll() is None:
                    proc.kill()

    def test_interactive_key_later_without_echo(self):
        self.interact(b'')
        key = self.data / 'key.txt'
        self.assertFalse(key.exists())
        marker = b'test-only-not-a-real-credential'
        self.interact(marker)
        self.assertEqual(key.read_bytes().strip(), marker)
        self.assertEqual(stat.S_IMODE(key.stat().st_mode), 0o600)
        self.assertFalse(any(marker in p.read_bytes() for p in self.home.rglob('*')
                             if p.is_file() and p != key))
        self.install()
        self.assertEqual(key.read_bytes().strip(), marker)

    def test_invalid_key_not_stored(self):
        self.interact(b'invalid test value', success=False)
        self.assertFalse((self.data / 'key.txt').exists())

    def test_linked_key_is_not_followed(self):
        self.data.mkdir(parents=True)
        victim = self.root / 'victim'
        victim.write_bytes(b'preserve')
        key = self.data / 'key.txt'
        key.symlink_to(victim)
        self.install(success=False)
        self.assertTrue(key.is_symlink())
        self.assertEqual(victim.read_bytes(), b'preserve')
        self.assertFalse(self.exe.exists())
        key.unlink()
        os.link(victim, key)
        self.install(success=False)
        self.assertFalse(self.exe.exists())

    def test_new_key_cannot_replace_file_created_at_prompt(self):
        self.interact(b'dummy-value', success=False, race=True)
        self.assertEqual((self.data / 'key.txt').read_bytes(), b'preserve')


class Windows(unittest.TestCase):
    def setUp(self):
        folder = HERE / 'windows'
        script = folder / 'Install.ps1'
        wrapper = folder / 'Install.cmd'
        self.assertTrue(script.is_file() and wrapper.is_file(), 'missing Windows distribution files')
        self.ps = script.read_text('ascii')
        self.cmd = wrapper.read_text('ascii')

    def test_windows_install_contract(self):
        self.assertIn(r'"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"', self.cmd)
        self.assertIn(r'-File "%~dp0Install.ps1"', self.cmd)
        for flag in ('DisableDelayedExpansion', '-NoProfile', '-STA', 'pause'):
            self.assertIn(flag, self.cmd)
        self.assertNotIn('%*', self.cmd)
        for name in (*DOCS, APP + '.exe', 'skydive.ico', 'Skydive for All.lnk', 'key.dpapi',
                     '$PSScriptRoot', '::LocalApplicationData', '::Programs', 'WScript.Shell',
                     '::ReparsePoint', '::CreateNew', '::Move(', '::Replace(', 'AMD64'):
            self.assertIn(name, self.ps)
        self.assertNotRegex(self.ps.lower() + self.cmd.lower(),
                            r'invoke-webrequest|invoke-restmethod|webclient|httpclient|set-executionpolicy|'
                            r'start-process|schtasks|runas\b|start-service|remove-item')
        # It never connects to anything: the only address is the page that gives a key, as text.
        self.assertEqual(self.ps.count('://'), 1)
        self.assertIn('https://platform.openai.com/api-keys', self.ps)

    @unittest.skipUnless(shutil.which('powershell.exe'), 'Windows PowerShell not on PATH')
    def test_windows_powershell_parser_and_in_memory_preflight(self):
        # Send source over stdin. Only these pure functions are evaluated. No setup, UI,
        # COM activation, personal folders, execution-policy changes or DPAPI calls.
        check = r'''
        $ErrorActionPreference = 'Stop'
        $errors = $tokens = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseInput(
            [Console]::In.ReadToEnd(), [ref]$tokens, [ref]$errors)
        if ($errors.Count) { throw ($errors -join '; ') }
        foreach ($name in 'Get-Digest','New-Receipt','Assert-Snapshot') {
            $fn = $ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name}, $true)
            if (-not $fn) { throw "Not found: $name" }
            . ([scriptblock]::Create($fn.Extent.Text))
        }
        $d = Get-Digest ([byte[]](3,5,7))
        $hashes = @($d) * 6
        $stamp = New-Receipt $hashes
        Assert-Snapshot @() ''
        Assert-Snapshot $hashes $stamp
        function Expect-Rejection([scriptblock]$Test) {
            try { & $Test } catch { return }
            throw 'unsafe update allowed'
        }
        Expect-Rejection { Assert-Snapshot @($d) '' }
        Expect-Rejection { Assert-Snapshot @($d) $stamp }
        $hashes[0] = Get-Digest ([byte[]](2,4,6))
        Expect-Rejection { Assert-Snapshot $hashes $stamp }
        'Passed'
        '''
        result = subprocess.run(['powershell.exe', '-NoLogo', '-NoProfile', '-NonInteractive',
                                 '-Command', check], input=self.ps.encode('ascii'),
                                capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr.decode(errors='replace'))
        self.assertIn(b'Passed', result.stdout)


    @unittest.skipUnless(shutil.which('powershell.exe'), 'Windows PowerShell not on PATH')
    def test_windows_setup_for_real_in_a_temporary_profile(self):
        # The real script, files, shortcut, permissions and DPAPI, with the two folders of the user moved to a temporary
        # one. It does not touch an installed copy or the Start menu, and the key is a made-up one.
        check = r'''
        $ErrorActionPreference = 'Stop'
        $me = [Security.Principal.WindowsIdentity]::GetCurrent()
        if ([Security.Principal.WindowsPrincipal]::new($me).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            'Skipped: administrator'; exit 0
        }
        function Assert($Condition, [string]$Message) { if (-not $Condition) { throw "Failed: $Message" } }
        $source = [Console]::In.ReadToEnd()
        foreach ($pair in @(
            @('[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData, $option)', '$env:LOCALAPPDATA'),
            @('[Environment]::GetFolderPath([Environment+SpecialFolder]::Programs, $option)', '$env:SKYDIVE_TEST_MENU'))) {
            Assert ($source.Split([string[]]@($pair[0]), 'None').Count -eq 2) $pair[0]
            $source = $source.Replace($pair[0], $pair[1])
        }
        $base = [IO.Path]::Combine((Get-Item -LiteralPath $env:TEMP).FullName, 'skydive-setup-' + [guid]::NewGuid().ToString('N'))
        $package = "$base\the package"
        $env:LOCALAPPDATA = "$base\Local's folder"
        $env:SKYDIVE_TEST_MENU = "$base\Start Menu"
        [void][IO.Directory]::CreateDirectory($package)
        [void][IO.Directory]::CreateDirectory($env:LOCALAPPDATA)
        try {
            $names = 'skydive-for-all.exe', 'skydive.ico', 'LICENSE', 'NOTICE', 'THIRD-PARTY.txt'
            foreach ($name in $names) { [IO.File]::WriteAllText("$package\$name", "$name one") }
            [IO.File]::WriteAllText("$package\Install.ps1", $source)
            $shell = [IO.Path]::Combine($PSHOME, 'powershell.exe')
            function Setup { $out = & $shell -NoProfile -NonInteractive -STA -ExecutionPolicy Bypass -File "$package\Install.ps1" -NoKey 2>&1
                             [pscustomobject]@{ Code = $LASTEXITCODE; Text = "$out" } }
            $ErrorActionPreference = 'Continue'
            $root = "$env:LOCALAPPDATA\Programs\Skydive for All"
            $first = Setup
            Assert ($first.Code -eq 0) "install: $($first.Text)"
            foreach ($name in $names) { Assert ([IO.File]::ReadAllText("$root\$name") -ceq "$name one") $name }
            $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$env:SKYDIVE_TEST_MENU\Skydive for All.lnk")
            Assert ($link.TargetPath -eq "$root\skydive-for-all.exe") "target: $($link.TargetPath)"
            Assert ($link.IconLocation -eq "$root\skydive.ico,0") "icon: $($link.IconLocation)"
            $who = @((Get-Acl -LiteralPath "$root\data").Access | ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } | Sort-Object -Unique)
            Assert (($who -join ' ') -eq ((@($me.User.Value, 'S-1-5-18') | Sort-Object) -join ' ')) "who can read the data: $who"

            [IO.File]::WriteAllText("$root\data\token", 'keep')
            [IO.File]::WriteAllText("$package\skydive-for-all.exe", 'two')
            $update = Setup
            Assert ($update.Code -eq 0) "update: $($update.Text)"
            Assert ([IO.File]::ReadAllText("$root\skydive-for-all.exe") -ceq 'two') 'updated'
            Assert ([IO.File]::ReadAllText("$root\data\token") -ceq 'keep') 'data kept'

            [IO.File]::WriteAllText("$root\LICENSE", 'changed by hand')
            [IO.File]::WriteAllText("$package\skydive-for-all.exe", 'three')
            Assert ((Setup).Code -ne 0) 'a changed file stops the update'
            Assert ([IO.File]::ReadAllText("$root\skydive-for-all.exe") -ceq 'two') 'nothing replaced'
            $ErrorActionPreference = 'Stop'

            $errors = $tokens = $null
            $ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$errors)
            foreach ($name in 'Test-Entry', 'Get-Digest', 'Write-PackageFile', 'Add-Key') {
                $fn = $ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name}, $true)
                . ([scriptblock]::Create($fn.Extent.Text))
            }
            $script:answer = ''
            function Read-Host([string]$Prompt, [switch]$AsSecureString) {
                $s = [Security.SecureString]::new(); foreach ($c in $script:answer.ToCharArray()) { $s.AppendChar($c) }; return $s
            }
            Add-Key "$root\data" 6>$null
            Assert (-not (Test-Path "$root\data\key.dpapi")) 'Enter alone saves nothing'
            $script:answer = 'made up key'
            try { Add-Key "$root\data" 6>$null; $saved = $true } catch { $saved = $false }
            Assert (-not $saved) 'a key with spaces is refused'
            $script:answer = 'made-up-key'
            $said = (Add-Key "$root\data" 6>&1) -join ' '
            Assert (-not $said.Contains($script:answer)) 'the key is not printed'
            $sealed = [IO.File]::ReadAllBytes("$root\data\key.dpapi")
            Assert (-not [Text.Encoding]::ASCII.GetString($sealed).Contains($script:answer)) 'the key is encrypted'
            $open = [Security.Cryptography.ProtectedData]::Unprotect($sealed, $null, 'CurrentUser')
            Assert ([Text.Encoding]::ASCII.GetString($open) -ceq $script:answer) 'the key can be read back'
            $script:answer = 'another-key'
            Add-Key "$root\data" 6>$null
            Assert ((Get-Digest ([IO.File]::ReadAllBytes("$root\data\key.dpapi"))) -ceq (Get-Digest $sealed)) 'the old key stays'
            'Passed'
        } finally { [IO.Directory]::Delete($base, $true) }
        '''
        result = subprocess.run(['powershell.exe', '-NoLogo', '-NoProfile', '-NonInteractive', '-STA',
                                 '-EncodedCommand', b64encode(check.encode('utf-16-le')).decode()],
                                input=self.ps.encode('ascii'), capture_output=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stderr.decode(errors='replace'))
        if b'Skipped' in result.stdout:
            self.skipTest('setup refuses to run as administrator')
        self.assertIn(b'Passed', result.stdout, result.stderr.decode(errors='replace'))


if __name__ == '__main__':
    unittest.main(verbosity=2)
