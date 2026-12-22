#!/usr/bin/env python3
"""Build the files of a release into a folder:

    cargo fetch --locked
    python3 tools/release.py OUT

It needs Linux x64 with Rust and its x86_64-pc-windows-gnu target, MinGW-w64 (gcc and windres), and Python with setuptools
77 or newer. It downloads nothing. The same commit and tools give the same files.
"""
import gzip
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
from pathlib import Path

sys.dont_write_bytecode = True
from notices import collect  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
APP = 'skydive-for-all'
VERSION = re.search(r'^version = "(.+)"', (ROOT / 'Cargo.toml').read_text(), re.M).group(1)
DOCS = {'README.md': 'packaging/README.md', 'LICENSE': 'LICENSE', 'NOTICE': 'NOTICE'}


def run(*command, **options):
    print('+', *command, flush=True)
    subprocess.run(command, cwd=options.pop('cwd', ROOT), check=True, **options)


def epoch():
    if 'SOURCE_DATE_EPOCH' in os.environ:
        return int(os.environ['SOURCE_DATE_EPOCH'])
    return int(subprocess.check_output(['git', 'log', '-1', '--format=%ct'], cwd=ROOT))


def binary(target, *link):
    command = ['cargo', 'rustc', '--release', '--frozen', '--bin', APP, '--target', target]
    run(*command, '--', *[f'-Clink-arg={a}' for a in link], f'--remap-path-prefix={ROOT}=.',
        f'--remap-path-prefix={Path.home()}=~')
    folder = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target'))
    return (folder / target / 'release' / (APP + '.exe' if 'windows' in target else APP)).read_bytes()


def main():
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True)
    when = epoch()
    os.environ['SOURCE_DATE_EPOCH'] = str(when)
    texts = {name: (ROOT / path).read_bytes() for name, path in DOCS.items()}
    texts['THIRD-PARTY.txt'] = collect().encode()

    with tempfile.TemporaryDirectory() as temp:
        resource = Path(temp) / 'resource.o'
        run('x86_64-w64-mingw32-windres', 'assets/skydive.rc', '-O', 'coff', '-o', str(resource))
        windows = binary('x86_64-pc-windows-gnu', str(resource), '-Wl,--no-insert-timestamp')
        linux = binary('x86_64-unknown-linux-gnu')

        files = {APP + '.exe': windows, 'skydive.ico': (ROOT / 'assets/skydive.ico').read_bytes(), **texts}
        for name in ('Install.cmd', 'Install.ps1'):
            files[name] = (ROOT / 'packaging/windows' / name).read_bytes()
        with zipfile.ZipFile(out / f'{APP}-windows-x64.zip', 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
            for name, content in sorted(files.items()):
                info = zipfile.ZipInfo(name, time.gmtime(when)[:6])
                info.compress_type = zipfile.ZIP_DEFLATED
                info.external_attr = 0o644 << 16
                archive.writestr(info, content)

        files = {APP: linux, 'install.sh': (ROOT / 'packaging/linux/install.sh').read_bytes(),
                 'skydive.png': (ROOT / 'assets/skydive.png').read_bytes(), **texts}
        with open(out / f'{APP}-linux-x64.tar.gz', 'wb') as raw, \
                gzip.GzipFile('', 'wb', 9, raw, mtime=when) as packed, tarfile.open(fileobj=packed, mode='w') as archive:
            for name, content in sorted(files.items()):
                info = tarfile.TarInfo(f'{APP}-{VERSION}/{name}')
                info.size, info.mtime = len(content), when
                info.mode = 0o755 if name in (APP, 'install.sh') else 0o644
                archive.addfile(info, io.BytesIO(content))

        sdk = Path(temp) / 'sdk'
        shutil.copytree(ROOT / 'sdk/python', sdk, ignore=shutil.ignore_patterns('__pycache__', 'build', 'dist', '*.egg-info'))
        build = 'import sys; from setuptools.build_meta import build_wheel; build_wheel(sys.argv[1])'
        run(sys.executable, '-c', build, str(out), cwd=sdk, stdout=subprocess.DEVNULL)

    names = sorted(p.name for p in out.iterdir())
    sums = [f'{hashlib.sha256((out / name).read_bytes()).hexdigest()}  {name}\n' for name in names]
    (out / 'SHA256SUMS').write_text(''.join(sums))
    run(sys.executable, '-B', str(ROOT / 'tools/check_release.py'), str(out))


if __name__ == '__main__':
    main()
