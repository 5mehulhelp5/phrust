"""Run one lifecycle fixture against both runtimes. See docs/shared-store.md."""
from pathlib import Path
import sys
import tempfile

from store import INI, MEMORY, WORKER, exercise_lifecycle, lifecycle

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bench"))
from store_bench import FRANKEN, frankenphp  # noqa: E402


def compare():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        ini = f"session.save_handler=files\nsession.save_path={root}\nsession.use_strict_mode=1\n"
        worker = WORKER.replace("phrust_handle_request", "frankenphp_handle_request")
        with frankenphp(root, ini, worker=worker, workers=1) as port:
            exercise_lifecycle(port, "files")
        print("FrankenPHP files passed", flush=True)
        lifecycle(ini, "", "files")
        print("Phrust files passed", flush=True)
        lifecycle(INI, MEMORY, "phrust")
        print("Phrust memory passed", flush=True)
        lifecycle(INI, f'[store]\nbackend="lmdb"\npath="{root}/lmdb"\n', "phrust")
        print("Phrust LMDB passed", flush=True)


if __name__ == "__main__":
    if not __debug__ or not FRANKEN:
        raise SystemExit("Set FRANKENPHP to a local binary and run Python without -O")
    compare()
