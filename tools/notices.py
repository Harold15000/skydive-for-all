#!/usr/bin/env python3
"""The licenses of every crate in the binaries, from the dependency graph that Cargo.lock fixes.

    python3 tools/notices.py > THIRD-PARTY.txt
"""
import json
import re
import subprocess
import sys
from pathlib import Path

TARGETS = ('x86_64-pc-windows-gnu', 'x86_64-unknown-linux-gnu', 'aarch64-apple-darwin')
# Crates that are published without their license: here is the one of their repository.
MISSING = {'https://github.com/madsmtm/objc2': Path(__file__).resolve().parent / 'licenses/objc2-MIT.txt'}


def collect():
    packages = {}
    for target in TARGETS:
        command = ['cargo', 'metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', target]
        found = json.loads(subprocess.check_output(command))['packages']
        packages.update({p['id']: p for p in found if p.get('source')})
    lines = ['Skydive for All: licenses of the third-party crates in the Windows, macOS and Linux packages.',
             'The notices of the app itself and of the projects it is based on are in LICENSE and NOTICE.',
             'Build dependencies and alternative licenses are listed too. Identical texts appear once.', '']
    texts = {}
    for p in sorted(packages.values(), key=lambda p: (p['name'], p['version'])):
        root = Path(p['manifest_path']).parent
        sections = []
        own = [path for path in sorted(root.iterdir())
               if re.match('(license|licence|copying|notice)', path.name, re.I) and path.is_file()]
        for path in own or [MISSING[p['repository']]]:
            body = '\n'.join(line.rstrip() for line in path.read_text().replace('\r', '').strip().splitlines())
            assert body, path
            sections.append(f'[{texts.setdefault(body, len(texts) + 1)}] {path.name}')
        lines.append(f'{p["name"]} {p["version"]} | {p["license"]} | ' + '; '.join(sections))
    for body, number in texts.items():
        lines += ['', '=' * 64, f'[{number}]', body]
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    sys.stdout.write(collect())
