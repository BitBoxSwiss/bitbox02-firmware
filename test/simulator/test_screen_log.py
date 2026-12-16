# SPDX-License-Identifier: Apache-2.0

import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import unittest

from bitbox02.bitbox02 import bitbox02
from bitbox02.communication import BitBoxNoiseConfig, PhysicalLayer
from bitbox02.communication.u2fhid import u2fhid

BINARY = Path(__file__).resolve().parents[2] / "build-build-noasan/bin/simulator"


class SocketDevice(PhysicalLayer):
    def __init__(self, connection: socket.socket):
        self.connection = connection

    def write(self, data: bytes) -> None:
        self.connection.sendall(data[1:])

    def read(self, size: int, timeout_ms: int) -> bytes:
        result = bytearray()
        while len(result) < size:
            chunk = self.connection.recv(size - len(result))
            if not chunk:
                raise EOFError("Simulator disconnected")
            result.extend(chunk)
        return bytes(result)

    def close(self) -> None:
        self.connection.close()


class ScreenLogTests(unittest.TestCase):
    def run_session(self, workflow, *args):
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        with tempfile.TemporaryFile() as output, subprocess.Popen(
            [str(BINARY), "--port", str(port), *args], stdout=output
        ) as process:
            try:
                deadline = time.monotonic() + 5
                while True:
                    try:
                        connection = socket.create_connection(("127.0.0.1", port), timeout=5)
                        break
                    except ConnectionRefusedError:
                        if process.poll() is not None or time.monotonic() >= deadline:
                            raise
                        time.sleep(0.01)
                with connection:
                    api = bitbox02.BitBox02(
                        transport=u2fhid.U2FHid(SocketDevice(connection)),
                        device_info=None,
                        noise_config=BitBoxNoiseConfig(),
                    )
                    workflow(api)
                    process.terminate()
                    process.wait(timeout=5)
                    self.assertEqual(process.returncode, 0)
                    output.seek(0)
                    return output.read()
            finally:
                if process.poll() is None:
                    process.kill()

    def test_screen_log(self):
        name = 'Test "slash" \\'
        output = self.run_session(lambda api: api.set_device_name(name))
        self.assertTrue(output.endswith(b"\n"))
        events = [json.loads(line) for line in output.splitlines()]
        self.assertTrue(all(event["level"] == "INFO" for event in events))
        pairing, confirm, status = events
        self.assertEqual(pairing["title"], "Pairing code")
        self.assertIn("\n", pairing["body"])
        self.assertEqual(confirm["screen"], "confirm")
        self.assertEqual(confirm["body"], name)
        self.assertIs(confirm["scrollable"], True)
        self.assertEqual(
            status, {"level": "INFO", "screen": "status", "title": "Success", "success": True}
        )

    def test_mnemonic(self):
        def restore_and_show(api):
            api.restore_from_mnemonic()
            api.show_mnemonic()

        output = self.run_session(restore_and_show)
        events = [json.loads(line) for line in output.splitlines()]
        self.assertEqual(sum(event.get("wordlist", False) for event in events), 23)
        words = next(
            event["words"].split() for event in events if event["screen"] == "show_mnemonic"
        )
        expected = [
            line.split()[0]
            for line in Path(__file__).with_name("word-taps.txt").read_text().splitlines()
        ]
        self.assertEqual(words, expected + ["tide"])
        quiz = [event for event in events if event["screen"] == "quiz_mnemonic_word"]
        self.assertEqual([event["word_idx"] for event in quiz], list(range(24)))
        for word, event in zip(words, quiz):
            self.assertIn(word, event["choices"].split())

    def test_quiet(self):
        def create_and_show(api):
            self.assertTrue(api.set_password(entropy_size=16))
            api.show_mnemonic()

        self.assertEqual(self.run_session(create_and_show, "--quiet"), b"")


if __name__ == "__main__":
    unittest.main()
