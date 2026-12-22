#!/usr/bin/env python3
"""Build the files of a release into a folder. First, on a Mac with Apple silicon, with Rust and the command line tools of Xcode:

    cargo fetch --locked
    python3 tools/release.py MAC

Then on Linux x64, with the package of the Mac at hand:

    cargo fetch --locked
    python3 tools/release.py OUT MAC/skydive-for-all-macos-arm64.tar.gz

That part needs Rust and its x86_64-pc-windows-gnu target, MinGW-w64 (gcc and windres), and Python with setuptools 77 or
newer. Without the package of the Mac, it makes the others. It downloads nothing. The same commit and tools give the same
files.
"""
import gzip
import hashlib
import io
import os
import plistlib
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
from check_release import check_mac  # noqa: E402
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
    # In the libraries too: nothing in the program says where it was built. The last one that fits counts.
    flags = '\x1f'.join(f'--remap-path-prefix={folder}={name}' for folder, name in ((Path.home(), '~'), (ROOT, '.')))
    run(*command, '--', *[f'-Clink-arg={a}' for a in link], env={**os.environ, 'CARGO_ENCODED_RUSTFLAGS': flags})
    folder = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target'))
    return (folder / target / 'release' / (APP + '.exe' if 'windows' in target else APP)).read_bytes()


def tar(path, files, programs, when):
    """A .tar.gz with everything in one folder, owned by nobody in particular."""
    with open(path, 'wb') as raw, gzip.GzipFile('', 'wb', 9, raw, mtime=when) as packed, \
            tarfile.open(fileobj=packed, mode='w') as archive:
        for name, content in sorted(files.items()):
            info = tarfile.TarInfo(f'{APP}-{VERSION}/{name}')
            info.size, info.mtime = len(content), when
            info.mode = 0o755 if name in programs else 0o644
            archive.addfile(info, io.BytesIO(content))


def mac(out, texts, when):
    """The app, signed without a certificate: the installer signs its copy with one of each Mac."""
    os.environ['MACOSX_DEPLOYMENT_TARGET'] = '14.0'
    folder, bundle = ROOT / 'packaging/macos', 'Skydive for All.app'
    program = f'Contents/MacOS/{APP}'
    info = plistlib.loads((folder / 'Info.plist').read_bytes())
    info['CFBundleShortVersionString'] = info['CFBundleVersion'] = VERSION
    spanish = 'es.lproj/InfoPlist.strings'
    files = {'Contents/Info.plist': plistlib.dumps(info), 'Contents/PkgInfo': b'APPL????', program: binary('aarch64-apple-darwin'),
             'Contents/Resources/skydive.icns': (ROOT / 'assets/skydive.icns').read_bytes(),
             f'Contents/Resources/{spanish}': (folder / spanish).read_bytes(),
             **{f'Contents/Resources/{name}': content for name, content in texts.items() if name != 'README.md'}}
    with tempfile.TemporaryDirectory() as temp:
        app = Path(temp) / bundle
        for name, content in files.items():
            (app / name).parent.mkdir(parents=True, exist_ok=True)
            (app / name).write_bytes(content)
        (app / program).chmod(0o755)
        run('codesign', '--force', '--sign', '-', '--timestamp=none', str(app))
        run('codesign', '--verify', '--strict', str(app))
        signed = {f'{bundle}/{p.relative_to(app)}': p.read_bytes() for p in app.rglob('*') if p.is_file()}
    path = out / f'{APP}-macos-arm64.tar.gz'
    tar(path, {**signed, 'install.sh': (folder / 'install.sh').read_bytes(), **texts}, {'install.sh', f'{bundle}/{program}'}, when)
    check_mac(path, VERSION)


def main():
    out = Path(sys.argv[1]).resolve()
    ready = [Path(path).resolve() for path in sys.argv[2:]]
    out.mkdir(parents=True)
    when = epoch()
    os.environ['SOURCE_DATE_EPOCH'] = str(when)
    texts = {name: (ROOT / path).read_bytes() for name, path in DOCS.items()}
    texts['THIRD-PARTY.txt'] = collect().encode()
    if sys.platform == 'darwin':
        return mac(out, texts, when)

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
        tar(out / f'{APP}-linux-x64.tar.gz', files, {APP, 'install.sh'}, when)

        sdk = Path(temp) / 'sdk'
        shutil.copytree(ROOT / 'sdk/python', sdk, ignore=shutil.ignore_patterns('__pycache__', 'build', 'dist', '*.egg-info'))
        build = 'import sys; from setuptools.build_meta import build_wheel; build_wheel(sys.argv[1])'
        run(sys.executable, '-c', build, str(out), cwd=sdk, stdout=subprocess.DEVNULL)

    for path in ready:
        shutil.copyfile(path, out / path.name)
    names = sorted(p.name for p in out.iterdir())
    sums = [f'{hashlib.sha256((out / name).read_bytes()).hexdigest()}  {name}\n' for name in names]
    (out / 'SHA256SUMS').write_text(''.join(sums))
    run(sys.executable, '-B', str(ROOT / 'tools/check_release.py'), str(out))


if __name__ == '__main__':
    main()
