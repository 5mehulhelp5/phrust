"""Render an installer for a locally built release without modifying the public installer."""
import hashlib
from pathlib import Path
import re
import sys
import tarfile
import tomllib


def render(archive: Path) -> str:
    root = Path(__file__).resolve().parents[2]
    version = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']['package']['version']
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    checksum = archive.with_name(archive.name + '.sha256')
    if checksum.read_text().split() != [digest, archive.name]:
        raise ValueError('Package checksum mismatch')
    with tarfile.open(archive, 'r:gz') as package:
        members = package.getmembers()
        if (sorted(m.name for m in members) != ['LICENSE', 'THIRD_PARTY_NOTICES.txt', 'phrust']
                or any(not m.isfile() or not m.size for m in members)
                or not package.getmember('phrust').mode & 0o111):
            raise ValueError('Expected an executable, license and dependency notices')
        build = hashlib.file_digest(package.extractfile('phrust'), 'sha256').hexdigest()[:12]
    if archive.name != f'phrust-{version}-linux-x86_64-{build}.tar.gz':
        raise ValueError('Package does not match the workspace version and binary hash')
    script = (root / 'website/public/install.sh').read_text()
    for key, value in [('version', version), ('digest', digest),
                       ('url', 'https://127.0.0.1:18443/' + archive.name)]:
        script, count = re.subn(rf'^    {key}=.*$', f"    {key}='{value}'", script, flags=re.M)
        if count != 1:
            raise ValueError(f'Expected exactly one {key} assignment in install.sh')
    return script


if __name__ == '__main__':
    print(render(Path(sys.argv[1])), end='')
