"""Line-delimited native simulator requests with bounded shutdown."""

from contextlib import suppress
import json
import os
import queue
import subprocess
import threading


class SimulatorWorker:
    def __init__(self, command, name, *, env=None, reply_timeout=45):
        self.name = name
        self._lock = threading.Lock()
        self._broken = False
        self._reply_timeout = reply_timeout
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0) if os.name == "nt" else 0
        self.proc = subprocess.Popen(
            command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8", bufsize=1, creationflags=flags,
        )
        self.replies = queue.Queue()
        self.reader = threading.Thread(target=self.read_replies, daemon=True)
        self.reader.start()

    def read_replies(self):
        try:
            for line in self.proc.stdout:
                self.replies.put(line)
        finally:
            self.replies.put(None)

    def _poison(self):
        self._broken = True
        with suppress(OSError):
            self.proc.kill()

    def call(self, request):
        with self._lock:
            if self._broken:
                raise RuntimeError(f"{self.name} is unusable after an earlier protocol or timeout failure")
            try:
                self.proc.stdin.write(request + "\n")
                self.proc.stdin.flush()
            except OSError as error:
                self._poison()
                raise RuntimeError(f"{self.name} pipe closed before {request.split()[0]}") from error
            try:
                reply = self.replies.get(timeout=self._reply_timeout)
            except queue.Empty as error:
                self._poison()
                raise RuntimeError(f"{self.name} stalled during {request.split()[0]}") from error
            if reply is None:
                self._poison()
                raise RuntimeError(f"{self.name} exited before replying")
            try:
                result = json.loads(reply)
            except json.JSONDecodeError as error:
                self._poison()
                raise RuntimeError(f"{self.name} returned malformed JSON") from error
            if "error" in result:
                raise RuntimeError(result["error"])
            return result

    def __enter__(self):
        return self

    def __exit__(self, *_):
        with self._lock:
            try:
                if not self._broken:
                    self.proc.stdin.write("QUIT\n")
                    self.proc.stdin.flush()
            except OSError:
                pass
            finally:
                with suppress(OSError):
                    self.proc.stdin.close()
                if self._broken:
                    with suppress(OSError):
                        self.proc.kill()
                    self.proc.wait()
                else:
                    try:
                        self.proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        self.proc.kill()
                        self.proc.wait()
                self.reader.join(timeout=3)
                self.proc.stdout.close()
