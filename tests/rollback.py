"""Verify old → candidate → old ZTS workers with a disposable LMDB store."""
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

import in_process
from store import INI, WORKER, request


def check(previous, candidate):
    with tempfile.TemporaryDirectory() as directory:
        config = f'[store]\nbackend="lmdb"\npath="{directory}"\n'
        sid = ""
        for n, binary in enumerate((previous, candidate, previous), 1):
            with patch.object(in_process, "BINARY", Path(binary).resolve()):
                with in_process.server(2, source=WORKER, ini=INI, extra=config) as (_, port, status, _):
                    current, count, *_ = request(port, "count", sid)
                    assert current and (not sid or current == sid) and count == n
                    sid = current
                    assert in_process.fetch(status, "/ready")[0] == 200
                    assert int(request(port, "framework")) == n
                    print(f"{binary} passed step {n}", flush=True)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 3:
        raise SystemExit("Usage: python3 tests/rollback.py PREVIOUS_ZTS CANDIDATE_ZTS")
    check(*sys.argv[1:])
