#!/bin/sh
# SPDX-License-Identifier: MIT
# Skydive for All 0.1.0. Use the system Python, not modules in the archive or user site.
set -eu
umask 077
exec /usr/bin/python3 -IBS - "$0" "$@" 3<&0 <<'PY'
import grp
from hashlib import sha256
import os
from pathlib import Path
import pwd
import stat
import sys
import tempfile
import termios

APP = 'skydive-for-all'
FILES = (APP, 'skydive.png', 'LICENSE', 'NOTICE', 'THIRD-PARTY.txt')
UID = os.geteuid()


def require(condition, message):
    if not condition:
        raise SystemExit('Install stopped: ' + message)


def shared(info):
    # Whether somebody else can write here. Many systems give each user a group of their own
    # and make new folders writable by it: that is still only this user.
    try:
        own = grp.getgrgid(info.st_gid)
        alone = own.gr_name == pwd.getpwuid(UID).pw_name and not set(own.gr_mem) - {own.gr_name}
    except KeyError:
        alone = False
    return bool(info.st_mode & (0o002 if alone else 0o022))


def directory(path, *, create=False, private=False):
    # Walk from the root, never through an existing link, including a dangling one.
    require(path.is_absolute() and '..' not in path.parts, 'use absolute, direct paths')
    for item in (*reversed(path.parents), path):
        try:
            info = item.lstat()
        except FileNotFoundError:
            if not create:
                raise
            item.mkdir(mode=0o700)
            info = item.lstat()
        require(stat.S_ISDIR(info.st_mode), f'not a real directory: {item}')
    require(info.st_uid == UID, f'not your directory: {path}')
    require(not (info.st_mode & 0o077 if private else shared(info)),
            f'other users can {"read" if private else "write in"} this folder: {path}')
    return path


def regular(path, *, installed=False):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size,
            f'expected a nonempty regular file, not a link: {path}')
    require(not installed or (info.st_uid == UID and not shared(info)),
            f'check file ownership and permissions: {path}')
    return path.read_bytes()


def receipt(files):
    # Compare fixed destinations only. Never use a path read from the receipt.
    lines = [f'{sha256(content).hexdigest()}  {path.name}\n' for path, content in files.items()]
    return ('skydive-for-all package v1\n' + ''.join(lines)).encode()


def install_files(files, record, binary):
    previous = {}
    if record.is_symlink() or record.exists():
        stamp = regular(record, installed=True)
        previous = {path: regular(path, installed=True) for path in files}
        require(stamp == receipt(previous), 'installed files have changed; check them before updating')
        previous[record] = stamp
    else:
        for path in files:
            require(not path.is_symlink() and not path.exists(), f'already exists: {path}')

    files[record] = receipt(files)
    for path, content in files.items():
        if previous.get(path) == content:
            continue
        fd, tmp = tempfile.mkstemp(prefix='.skydive-', dir=path.parent)
        try:
            with os.fdopen(fd, 'wb') as f:
                f.write(content)
                os.fchmod(fd, 0o700 if path == binary else 0o600)
            if path in previous:
                require(regular(path, installed=True) == previous[path], f'changed during update: {path}')
                os.replace(tmp, path)
            else:
                os.link(tmp, path)  # Atomic create, never replace an unrelated file.
        finally:
            Path(tmp).unlink(missing_ok=True)


def key_exists(path):
    # Inspect metadata only. Never read or change an existing credential.
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and
            info.st_uid == UID and not info.st_mode & 0o077,
            'expected an unlinked, user-private key.txt (0600)')
    return True


def add_key(path):
    # fd 3 is the original stdin. Don't consume pipes or fall back to visible input.
    if not os.isatty(3) or not sys.stderr.isatty():
        print('No interactive terminal; rerun in a local terminal to add a key.')
        return
    saved = termios.tcgetattr(3)
    hidden = saved[:]
    hidden[3] = (saved[3] | termios.ICANON) & ~(termios.ECHO | termios.ECHONL)
    try:
        termios.tcsetattr(3, termios.TCSAFLUSH, hidden)
        print('Optional OpenAI API key (plain text, mode 0600; Enter to skip): ',
              end='', file=sys.stderr, flush=True)
        line = os.read(3, 4096)
    finally:
        termios.tcsetattr(3, termios.TCSAFLUSH, saved)
        print(file=sys.stderr)
    if line in (b'', b'\n'):
        return
    require(line.endswith(b'\n') and len(line) < 4096 and all(33 <= c <= 126 for c in line[:-1]),
            'key not saved; enter one printable ASCII token without spaces')
    # umask 077; exclusive creation also protects against a race at the prompt.
    with path.open('xb') as f:
        os.fchmod(f.fileno(), 0o600)
        f.write(line)
    print('Saved your key locally. It was not tested online.')


def install():
    require(sys.argv[2:] in ([], ['--no-key']), 'usage: ./install.sh [--no-key]')
    require(UID != 0 and UID == os.getuid(), 'run as your normal user')
    require(sys.platform == 'linux' and os.uname().machine == 'x86_64', 'Linux x64 required')
    script = Path(sys.argv[1]).absolute()
    source = directory(script.parent)
    regular(script)
    payload = {name: regular(source / name) for name in FILES}

    home = Path(os.environ.get('HOME', ''))
    base = Path(os.environ.get('XDG_DATA_HOME', home / '.local/share'))
    for path in (home, base):
        require(path.is_absolute() and path != Path('/') and '..' not in path.parts and
                str(path).isprintable() and not set(str(path)).intersection('"%$`\\='),
                'HOME and XDG_DATA_HOME must be absolute, safe launcher paths')
    directory(home)
    directory(home / '.local', create=True)
    binary = directory(home / '.local/bin', create=True) / APP
    directory(base, create=True)
    data = directory(base / APP, create=True, private=True)
    key = data / 'key.txt'
    has_key = key_exists(key)
    resources = directory(data / 'package', create=True, private=True)
    launcher = directory(base / 'applications', create=True) / (APP + '.desktop')
    desktop = ('[Desktop Entry]\nType=Application\nName=Skydive for All\n'
               'GenericName=Voice control\nComment=Say what you want to do\n'
               f'Exec="{binary}"\nIcon={resources}/skydive.png\n'
               'Terminal=false\nStartupNotify=false\nCategories=Utility;Accessibility;\n'
               'Keywords=voice;assistant;dictation;\n').encode()
    targets = {binary: payload.pop(APP), **{resources / k: v for k, v in payload.items()},
               launcher: desktop}
    install_files(targets, resources / '.receipt', binary)
    print(f'Installed {binary}. Start Skydive for All from your application menu.')
    print('Use a Hyprland Wayland session, a sans font and pw-record or parecord for voice.')
    if has_key:
        print('Kept your existing key file.')
    elif '--no-key' not in sys.argv[2:]:
        add_key(key)


try:
    install()
except KeyboardInterrupt:
    sys.exit('Cancelled.')
except (OSError, termios.error) as error:
    sys.exit(f'Install stopped: {error}')
PY
