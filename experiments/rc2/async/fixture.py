"""Loopback HTTP/1.1 fixture. One response per call, with connection reuse."""
import asyncio
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from lab import Backend


class HttpService(Backend):
    def __init__(self):
        super().__init__()
        self.failures = set()
        self.requests = 0

    async def handle(self, reader, writer):
        try:
            while True:
                head = await reader.readuntil(b'\r\n\r\n')
                match = re.match(rb'GET /lookup/([0-9a-f]{64}) HTTP/1\.1\r\n', head)
                if not match:
                    return
                key = match[1].decode()
                self.requests += 1
                status = b'503 Unavailable' if key in self.failures else b'200 OK'
                headers = b'HTTP/1.1 ' + status + b'\r\nContent-Length: 64\r\n\r\n'
                await self.respond(key, writer, headers + match[1])
        except (ConnectionError, asyncio.IncompleteReadError):
            pass
        finally:
            writer.close()
