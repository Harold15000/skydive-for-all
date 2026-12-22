#!/usr/bin/env python3
"""Check the files of a release without running the app: python3 tools/check_release.py FOLDER"""
import hashlib
import plistlib
import re
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PRIVATE = re.compile(r'(?i)token|\.env|\.dpapi|\.pyc|key\.txt|\.conf$|\.jsonl|\.log$|recipes\.json|lessons\.md|/\.git')
COMMON = {'README.md', 'LICENSE', 'NOTICE', 'THIRD-PARTY.txt'}
# The folder of whoever built it.
HOME = re.compile(rb'(/home/|/Users/|[A-Z]:\\Users\\)[\w.-]+[/\\][\w./\\-]{0,60}')


def check_names(names, required, archive):
    assert len(names) == len(set(names)), 'the same path twice'
    assert all('..' not in Path(n).parts and not n.startswith('/') and '\\' not in n for n in names), names
    assert not [n for n in names if PRIVATE.search(n)], names
    assert set(names) == required | COMMON, (archive, names)
    print(archive, len(names), 'files: OK')


def check_program(data, start):
    assert data.startswith(start), data[:16]
    assert not HOME.search(data), HOME.search(data).group()


def check_tar(path, version, required, programs):
    """Everything in the folder of its version, and only the programs can be run. Returns what is inside."""
    top = f'skydive-for-all-{version}/'
    with tarfile.open(path) as f:
        items = f.getmembers()
        assert all(i.name.startswith(top) for i in items), f.getnames()
        check_names([i.name[len(top):] for i in items], required, path.name)
        for i in items:
            assert i.isfile() and i.uid == i.gid == 0, i
            assert bool(i.mode & 0o100) == (i.name[len(top):] in programs), i
        return {i.name[len(top):]: f.extractfile(i).read() for i in items}


def check_mac(path, version):
    app = 'Skydive for All.app/Contents/'
    program = app + 'MacOS/skydive-for-all'
    resources = {'skydive.icns', 'es.lproj/InfoPlist.strings', *COMMON - {'README.md'}}
    files = check_tar(path, version, {'install.sh', program, app + 'Info.plist', app + 'PkgInfo', app + '_CodeSignature/CodeResources',
                                      *(f'{app}Resources/{name}' for name in resources)}, {'install.sh', program})
    # A 64-bit Mach-O for arm64.
    check_program(files[program], bytes.fromhex('cffaedfe0c000001'))
    info = plistlib.loads(files[app + 'Info.plist'])
    assert info['CFBundleShortVersionString'] == info['CFBundleVersion'] == version, info
    # The installer only accepts and replaces the app of this identifier.
    assert f"ID='{info['CFBundleIdentifier']}'" in files['install.sh'].decode()


def main():
    root = Path(sys.argv[1])
    version = re.search(r'^version = "(.+)"', (ROOT / 'Cargo.toml').read_text(), re.M).group(1)
    names = {p.name for p in root.iterdir()} - {'SHA256SUMS'}
    windows, linux, mac = (f'skydive-for-all-{name}' for name in ('windows-x64.zip', 'linux-x64.tar.gz', 'macos-arm64.tar.gz'))
    assert names - {mac} == {windows, linux, f'skydive_for_all-{version}-py3-none-any.whl'}, names

    with zipfile.ZipFile(root / windows) as f:
        check_names(f.namelist(), {'Install.cmd', 'Install.ps1', 'skydive-for-all.exe', 'skydive.ico'}, windows)
        assert f.testzip() is None
        program = f.read('skydive-for-all.exe')
        check_program(program, b'MZ')
        assert f'ProductVersion\0{version}\0'.encode('utf-16-le') in program, 'assets/skydive.rc has another version'

    files = check_tar(root / linux, version, {'install.sh', 'skydive-for-all', 'skydive.png'}, {'install.sh', 'skydive-for-all'})
    check_program(files['skydive-for-all'], b'\x7fELF')
    if mac in names:
        check_mac(root / mac, version)
    else:
        print('There is no package for macOS.')

    sums = {name: digest for digest, name in (line.split() for line in (root / 'SHA256SUMS').read_text().splitlines())}
    assert set(sums) == names, sums
    for name, digest in sums.items():
        assert hashlib.sha256((root / name).read_bytes()).hexdigest() == digest, name
    print('SHA256SUMS: OK')


if __name__ == '__main__':
    main()
