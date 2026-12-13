"""Package the offline builder's output, including runtime and dependency notices."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tomllib

out = Path(sys.argv[1]).resolve()
version = tomllib.loads(Path('Cargo.toml').read_text())['workspace']['package']['version']
assert subprocess.check_output([out / 'phrust', '--version'], text=True).strip() == 'phrust ' + version
metadata = json.loads(subprocess.check_output([
    'cargo', 'metadata', '--offline', '--locked', '--format-version', '1',
    '--filter-platform', 'x86_64-unknown-linux-gnu',
]))
notices = out / 'THIRD_PARTY_NOTICES.txt'
with notices.open('wb') as bundle:
    bundle.write((out / 'runtime-licenses.txt').read_bytes())
    for dep in metadata['packages']:
        if not dep['source']:
            continue
        root = Path(dep['manifest_path']).parent
        bundle.write(f"\n\n--- {dep['name']} {dep['version']} ({dep['license']}) ---\n".encode())
        for file in sorted(root.iterdir()):
            if file.is_file() and file.name.lower().startswith(('license', 'copying', 'notice', 'copyright')):
                bundle.write(file.read_bytes() + b'\n')
        if dep['name'] == 'lmdb-sys':
            for name in ['COPYRIGHT', 'LICENSE']:
                bundle.write((root / 'lmdb/libraries/liblmdb' / name).read_bytes() + b'\n')


def public_metadata(info):
    info.uid = info.gid = info.mtime = 0
    info.uname = info.gname = ''
    info.mode = 0o755 if info.name == 'phrust' else 0o644
    return info


release = out / version
release.mkdir(exist_ok=True)
# A corrected build of the same RC must have its own immutable download URL.
build = hashlib.sha256((out / 'phrust').read_bytes()).hexdigest()[:12]
name = f'phrust-{version}-linux-x86_64-{build}.tar.gz'
archive = release / name
with tarfile.open(archive, 'x:gz') as bundle:
    for source in [out / 'phrust', Path('LICENSE'), notices]:
        bundle.add(source, arcname=source.name, filter=public_metadata)
digest = hashlib.sha256(archive.read_bytes()).hexdigest()
(release / (name + '.sha256')).write_text(f'{digest}  {name}\n')
print(f'{archive}\nSHA-256 {digest}')
