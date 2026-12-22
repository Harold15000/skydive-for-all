#!/usr/bin/env python3
"""Check the files of a release without running the app: python3 tools/check_release.py FOLDER"""
import hashlib
import re
import sys
import tarfile
import zipfile
from pathlib import Path

PRIVATE = re.compile(r'(?i)token|\.env|\.dpapi|\.pyc|key\.txt|\.conf$|\.jsonl|\.log$|recipes\.json|lessons\.md|/\.git')
COMMON = {'README.md', 'LICENSE', 'NOTICE', 'THIRD-PARTY.txt'}


def check_names(names, required, archive):
    assert len(names) == len(set(names)), 'the same path twice'
    assert all('..' not in Path(n).parts and not n.startswith('/') and '\\' not in n for n in names), names
    assert not [n for n in names if PRIVATE.search(n)], names
    assert {Path(n).name for n in names} == required | COMMON, (archive, names)
    print(archive, len(names), 'files: OK')


root = Path(sys.argv[1])
archive = 'skydive-for-all-windows-x64.zip'
with zipfile.ZipFile(root / archive) as f:
    check_names(f.namelist(), {'Install.cmd', 'Install.ps1', 'skydive-for-all.exe', 'skydive.ico'}, archive)
    assert f.testzip() is None
    assert f.read('skydive-for-all.exe').startswith(b'MZ')

archive = 'skydive-for-all-linux-x64.tar.gz'
with tarfile.open(root / archive) as f:
    check_names(f.getnames(), {'install.sh', 'skydive-for-all', 'skydive.png'}, archive)
    for item in f:
        name = Path(item.name).name
        assert item.isfile() and item.uid == item.gid == 0, item
        assert bool(item.mode & 0o100) == (name in ('skydive-for-all', 'install.sh')), item
        if name == 'skydive-for-all':
            assert f.extractfile(item).read(4) == b'\x7fELF'

sums = {name: digest for digest, name in (line.split() for line in (root / 'SHA256SUMS').read_text().splitlines())}
assert set(sums) == {p.name for p in root.iterdir()} - {'SHA256SUMS'} and len(sums) == 3, sums
for name, digest in sums.items():
    assert hashlib.sha256((root / name).read_bytes()).hexdigest() == digest, name
print('SHA256SUMS: OK')
