"""Verify the live download against GitHub release metadata without running it."""
import hashlib
import json
import re
import subprocess


def download(url):
    return subprocess.check_output([
        'curl', '--proto', '=https', '--proto-redir', '=https',
        '-fsSL', '--retry', '3', '--max-time', '90', url,
    ])


def verify():
    release = json.loads(download('https://api.github.com/repos/jakwinkler/phrust/releases/latest'))
    version = release['tag_name'].removeprefix('v')
    if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version):
        raise ValueError(f'Unexpected stable release tag {version!r}')
    pattern = rf'phrust-{re.escape(version)}-linux-x86_64-[a-f0-9]{{12}}\.tar\.gz'
    asset, = [a for a in release['assets'] if re.fullmatch(pattern, a['name'])]
    digest = asset['digest'].removeprefix('sha256:')
    if not re.fullmatch('[a-f0-9]{64}', digest):
        raise ValueError('Missing GitHub archive digest')

    script = download('https://phrust.dev/install.sh').decode()
    url = f'https://phrust.dev/releases/{version}/{asset["name"]}'
    for key, expected in [('version', version), ('digest', digest), ('url', url)]:
        assignment, = re.findall(rf"^[ \t]*{key}=([^\n]+)$", script, re.M)
        value = assignment.strip("'\"").replace('$version', version)
        if value != expected:
            raise ValueError(f'Published {key} mismatch, expected {expected}, got {value}')
    if hashlib.sha256(download(url)).hexdigest() != digest:
        raise ValueError('Published archive differs from the GitHub release')
    print(f'Published installer and Linux archive match {release["tag_name"]}')


if __name__ == '__main__':
    verify()
