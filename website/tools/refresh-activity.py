#!/usr/bin/env python3
"""Build a public, offline GitHub activity snapshot for the documentation site."""
import json
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path
from tempfile import NamedTemporaryFile
from urllib.parse import urlencode
from urllib.request import Request, urlopen

OUTPUT = Path(__file__).resolve().parents[1] / 'data' / 'activity.json'
PROJECTS = {'phrust': 'jakwinkler/phrust', 'frankenphp': 'php/frankenphp'}


def get(repo, path='', **params):
    url = f'https://api.github.com/repos/{repo}{path}'
    if params:
        url += '?' + urlencode(params)
    request = Request(url, headers={'User-Agent': 'phrust.dev-activity'})
    with urlopen(request, timeout=30) as response:
        return json.load(response)


def pages(repo, path, *, updated_since=None, **params):
    seen = set()
    page = 1
    while True:
        batch = get(repo, path, page=page, per_page=100, **params)
        for row in batch:
            if updated_since and row['updated_at'] < updated_since:
                return
            key = row.get('sha') or row['id']
            if key in seen:
                raise ValueError(f'{repo}{path} changed during pagination, retry later')
            seen.add(key)
            yield row
        if len(batch) < 100:
            return
        page += 1


def snapshot(repo, start, end):
    print('Reading', repo, flush=True)
    meta = get(repo)
    if meta['private'] or meta['full_name'] != repo:
        raise ValueError('Expected the public upstream repository')
    branch = meta['default_branch']
    tip = get(repo, '/branches/' + branch)['commit']['sha']
    counts = {name: Counter() for name in ('commits', 'merged', 'releases')}
    recent = []
    first = None
    # Pin pagination to one default-branch revision, including merge commits.
    for row in pages(repo, '/commits', sha=tip):
        commit = row['commit']
        date = commit['committer']['date']
        first = min(first or date, date)
        if date <= end and len(recent) < 3:
            recent.append({'sha': row['sha'], 'date': date[:10],
                           'title': commit['message'].partition('\n')[0][:160]})
        if start <= date <= end:
            counts['commits'][date[:10]] += 1
    if not first or not recent:
        raise ValueError(f'No commit history for {repo}')

    # Every merge also updates the PR. Newest updates first bounds this scan.
    for pr in pages(repo, '/pulls', state='closed', sort='updated', direction='desc',
                    updated_since=start):
        if pr['merged_at'] and start <= pr['merged_at'] <= end:
            counts['merged'][pr['merged_at'][:10]] += 1
    latest = None
    for release in pages(repo, '/releases'):
        date = release['published_at']
        if release['draft'] or not date or date > end:
            continue
        if not latest or date > latest['published']:
            latest = {'tag': release['tag_name'], 'published': date}
        if start <= date:
            counts['releases'][date[:10]] += 1

    pulls = sum(1 for _ in pages(repo, '/pulls', state='open'))
    issues = meta['open_issues_count'] - pulls  # Repository metadata includes PRs.
    if issues < 0:
        raise ValueError('Inconsistent issue count, retry later')
    return {
        'repo': repo, 'branch': branch, 'first_commit': first[:10],
        'stars': meta['stargazers_count'], 'forks': meta['forks_count'],
        'open_issues': issues, 'open_pulls': pulls, 'languages': get(repo, '/languages'),
        'recent': recent, 'latest_release': latest,
        'daily': {k: dict(sorted(v.items())) for k, v in counts.items()},
    }


def main():
    now = datetime.now(timezone.utc)
    # Include the entire first month so that the site can show 24 full months
    # and the in-progress month, even across a leap year.
    start = f'{now.year - 2}-{now.month:02}-01T00:00:00Z'
    end = now.strftime('%Y-%m-%dT%H:%M:%SZ')
    data = {'from': start, 'as_of': end, 'projects': {
        key: snapshot(repo, start, end) for key, repo in PROJECTS.items()
    }}
    # No partial updates if a request fails or the anonymous API quota runs out.
    with NamedTemporaryFile('w', dir=OUTPUT.parent, delete=False) as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
        f.write('\n')
    path = Path(f.name)
    path.chmod(0o644)
    path.replace(OUTPUT)
    print('Saved', OUTPUT)


if __name__ == '__main__':
    main()
