"""Request-cycle check for the stock WordPress fixture in testing-real-applications.md."""
import http.client
from pathlib import Path
import re
import subprocess
import sys
import time

HOST, PORT = "127.0.0.1", 8085


def get(path):
    conn = http.client.HTTPConnection(HOST, PORT, timeout=30)
    try:
        conn.request("GET", path)
        response = conn.getresponse()
        body = response.read()
        assert response.status == 200 and len(body) > 5000, (path, response.status, len(body))
        title = re.search(rb"<title>(.*?)</title>", body, re.S)
        assert title and b"Hello world!" in body, path
        styles = re.findall(rb"<(?:link|style)\b[^>]*\bid=['\"]([^'\"]+)", body)
        assert styles, path
        return title[1], styles
    finally:
        conn.close()


def run(binary):
    root = Path("apps/wordpress").resolve()
    assert (root / "wp-config.php").is_file(), "Install the local WordPress fixture first"
    proc = subprocess.Popen([binary, "serve", "--listen", f"{HOST}:{PORT}", "--docroot", root,
                             "--mode", "request-cycle", "--children", "2"])
    try:
        for _ in range(150):
            assert proc.poll() is None
            try:
                home = get("/")
                break
            except ConnectionRefusedError:
                time.sleep(.025)
        else:
            raise RuntimeError("WordPress did not start")
        post = get("/?p=1")
        assert home[0] != post[0] and b"Hello world!" in post[0], (home[0], post[0])
        for _ in range(5):
            assert get("/") == home
            assert get("/?p=1") == post
    finally:
        if proc.poll() is None:
            proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
    assert proc.returncode == 0
    print("WordPress request-cycle titles and styles passed")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    run(sys.argv[1])
