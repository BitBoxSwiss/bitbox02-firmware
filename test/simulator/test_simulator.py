#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0

import argparse
from concurrent.futures import ThreadPoolExecutor
import errno
import hashlib
import io
import json
import os
from pathlib import Path
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import tty
import unittest

import ecdsa

from driver import Driver, REJECT, SELECT, tap

from bitbox02.bitbox02 import bitbox02
from bitbox02.communication import PhysicalLayer, bitbox_api_protocol
from bitbox02.communication.generated import (
    antiklepto_pb2,
    btc_pb2,
    eth_pb2,
    hww_pb2,
    mnemonic_pb2,
)
from bitbox02.communication.u2fhid import u2fhid


TARGET = Path(__file__).parent / "target"
BINARY = (TARGET / "release/simulator").resolve()
LEGACY = False


class SocketDevice(PhysicalLayer):
    def __init__(self, connection):
        self.connection = connection
        self.connection.settimeout(30)

    def write(self, data):
        self.connection.sendall(data[1:])

    def read(self, size, timeout_ms):
        result = bytearray()
        while len(result) < size:
            chunk = self.connection.recv(size - len(result))
            if not chunk:
                raise OSError("Simulator disconnected")
            result.extend(chunk)
        return bytes(result)

    def close(self):
        self.connection.close()


class Simulator:
    def __init__(self, *args, terminal=False, rust_log=None, driver=Driver, tickless=True):
        with socket.socket() as listener, socket.socket() as controls:
            listener.bind(("127.0.0.1", 0))
            self.port = listener.getsockname()[1]
            controls.bind(("127.0.0.1", 0))
            self.input_port = controls.getsockname()[1]
        self.driver = driver() if driver else None
        self.input = None
        self.worker = None
        self.driver_error = None
        self.output = tempfile.TemporaryFile(buffering=0)
        self.errors = tempfile.TemporaryFile()
        self.reader = None
        stdout = self.output
        if terminal:
            master, slave = os.openpty()
            tty.setraw(slave)
            stdout = slave
        env = os.environ.copy()
        if rust_log is not None:
            env["RUST_LOG"] = rust_log
        for name in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(name, None)
        self.process = subprocess.Popen(
            [
                str(BINARY),
                *([] if LEGACY else ["--nogui", "--input-port", str(self.input_port)]),
                *(["--tickless"] if tickless and not LEGACY else []),
                "--port",
                str(self.port),
                *args,
            ],
            stdout=stdout,
            stderr=self.errors,
            env=env,
        )
        if terminal:
            os.close(slave)
            self.reader = threading.Thread(target=self.read_terminal, args=(master,))
            self.reader.start()
        if not LEGACY and self.driver:
            self.input = self.open_socket(self.input_port)
            self.worker = threading.Thread(target=self.drive)
            self.worker.start()

    def drive(self):
        offset = 0
        pending = b""
        try:
            while self.process.poll() is None:
                chunk = os.pread(self.output.fileno(), 8192, offset)
                if not chunk:
                    time.sleep(0.01)
                    continue
                offset += len(chunk)
                lines = (pending + chunk).split(b"\n")
                pending = lines.pop()
                for line in lines:
                    event = json.loads(line)
                    gestures = self.driver.gestures(event)
                    if gestures:
                        self.input.sendall(gestures)
        except Exception as error:
            if self.process.poll() is None:
                self.driver_error = error
                self.process.kill()

    def read_terminal(self, master):
        try:
            while True:
                try:
                    data = os.read(master, 4096)
                except OSError as error:
                    if error.errno == errno.EIO:
                        break
                    raise
                if not data:
                    break
                self.output.write(data)
        finally:
            os.close(master)

    def connect(self):
        return SocketDevice(self.open_socket(self.port))

    def open_socket(self, port):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                self.errors.seek(0)
                raise RuntimeError(self.errors.read().decode())
            try:
                return socket.create_connection(("127.0.0.1", port), 1)
            except ConnectionRefusedError:
                time.sleep(0.02)
        raise TimeoutError("Simulator did not listen")

    def api(self):
        return bitbox02.BitBox02(
            transport=u2fhid.U2FHid(self.connect()),
            device_info=None,
            noise_config=bitbox_api_protocol.BitBoxNoiseConfig(),
        )

    def stop(self, signum=signal.SIGTERM):
        self.process.send_signal(signum)
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise
        if self.reader:
            self.reader.join(timeout=5)
            if self.reader.is_alive():
                raise TimeoutError("Simulator terminal did not close")
        self.output.seek(0)
        output = self.output.read().decode()
        self.errors.seek(0)
        errors = self.errors.read().decode()
        if self.process.returncode != 0:
            raise AssertionError(f"Exit {self.process.returncode}: {errors}\n{output}")
        return output

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        if self.reader:
            self.reader.join(timeout=5)
        if self.worker:
            self.worker.join(timeout=5)
        if self.input:
            self.input.close()
        self.output.close()
        self.errors.close()
        if self.driver_error:
            raise self.driver_error


def restore(api):
    request = hww_pb2.Request(
        restore_from_mnemonic=mnemonic_pb2.RestoreFromMnemonicRequest(
            timestamp=1700000000, timezone_offset=0
        )
    )
    api._msg_query(request)  # pylint: disable=protected-access


def payment_request(recipient_name="Test Merchant"):
    value = 10**18
    address = "0x" + "11" * 20
    output_hash = hashlib.sha256(
        value.to_bytes(32, "little") + bytes([len(address)]) + address.encode()
    ).digest()
    digest = hashlib.sha256(
        b"SL\x00\x24\x00"
        + bytes([len(recipient_name)])
        + recipient_name.encode()
        + b"\x00"
        + (60).to_bytes(4, "little")
        + output_hash
    ).digest()
    key = ecdsa.SigningKey.from_string(b"a" * 32, curve=ecdsa.SECP256k1)
    signature = key.sign_digest_deterministic(
        digest, sigencode=ecdsa.util.sigencode_string_canonize
    )
    return eth_pb2.ETHRequest(
        sign_eip1559=eth_pb2.ETHSignEIP1559Request(
            chain_id=1,
            keypath=[0x8000002C, 0x8000003C, 0x80000000, 0, 0],
            nonce=b"\x01",
            max_fee_per_gas=bytes.fromhex("0165a0bc00"),
            gas_limit=bytes.fromhex("5208"),
            recipient=bytes.fromhex("11" * 20),
            value=value.to_bytes(8, "big"),
            payment_request=btc_pb2.BTCPaymentRequestRequest(
                recipient_name=recipient_name, signature=signature
            ),
        )
    )


class SimulatorTestCase(unittest.TestCase):
    def check_actions(self, tickless):
        simulator = self.simulator("--preseed", "--unlock", tickless=tickless)
        api = simulator.api()
        self.addCleanup(api.close)
        simulator.driver.reject_next = REJECT
        with self.assertRaises(bitbox_api_protocol.UserAbortException):
            api.set_device_name("Rejected")
        self.assertNotEqual(api.device_info()["name"], "Rejected")
        simulator.driver.reject_next = REJECT
        with self.assertRaises(bitbox_api_protocol.UserAbortException):
            api.enable_mnemonic_passphrase()
        self.assertFalse(api.device_info()["mnemonic_passphrase_enabled"])
        api.enable_mnemonic_passphrase()
        self.assertTrue(api.device_info()["mnemonic_passphrase_enabled"])
        simulator.stop()

    def check_setup_actions(self):
        simulator = self.simulator()
        api = simulator.api()
        self.addCleanup(api.close)
        simulator.driver.reject_next = REJECT
        with self.assertRaises(bitbox_api_protocol.UserAbortException):
            api.set_password()
        self.assertTrue(api.set_password())
        simulator.stop()

    def simulator(self, *args, **kwargs):
        simulator = Simulator(*args, **kwargs)
        self.addCleanup(simulator.close)
        return simulator

    def reset_and_reconnect(self, simulator, api):
        request = hww_pb2.Request()
        request.reset.SetInParent()
        with self.assertRaisesRegex(OSError, "Simulator disconnected"):
            api._msg_query(request)
        with self.assertRaises(OSError):
            api.device_info()
        self.assertIsNone(simulator.process.poll())
        api.close()
        api = simulator.api()
        self.addCleanup(api.close)
        self.assertFalse(api.device_info()["initialized"])
        return api


class SimulatorTests(SimulatorTestCase):
    def initialized_wallet(self):
        simulator = self.simulator(*([] if LEGACY else ["--preseed", "--unlock"]))
        api = simulator.api()
        self.addCleanup(api.close)
        if LEGACY:
            restore(api)
        return simulator, api

    def test_version(self):
        result = subprocess.run([str(BINARY), "--version"], capture_output=True, check=True)
        self.assertRegex(
            result.stdout.decode(),
            r"\Abitbox02-multi-v\d+\.\d+\.\d+(?:[^\n]*)-simulator\d+\.\d+\.\d+-linux-amd64\n\Z",
        )
        self.assertEqual(result.stderr, b"")

    def test_client_log(self):
        self.check_client_log(terminal=False, rust_log="debug")

    def test_terminal_client_log(self):
        self.check_client_log(terminal=True, rust_log="warn")

    def check_client_log(self, terminal, rust_log):
        if LEGACY:
            self.skipTest("C simulator does not emit JSON Lines")
        simulator = self.simulator("--preseed", "--unlock", terminal=terminal, rust_log=rust_log)
        api = simulator.api()
        self.addCleanup(api.close)
        api._eth_msg_query(payment_request(), expected_response="sign")
        output = simulator.stop()
        self.assertTrue(output.endswith("\n"))
        events = [json.loads(line) for line in output.splitlines()]
        for event in events:
            self.assertEqual(event["level"], "INFO")
            self.assertIsInstance(event["screen"], str)
        self.assertIn(
            ("Test Merchant", "1 ETH", False),
            [
                (e["recipient"], e["amount"], e["self_transfer"])
                for e in events
                if e["screen"] == "recipient"
            ],
        )
        self.assertIn(
            ("1.000126 ETH", "0.000126 ETH"),
            [(e["total"], e["fee"]) for e in events if e["screen"] == "total_fee"],
        )
        status = next(e for e in events if e.get("id") == "transaction_confirmed")
        self.assertEqual(status["screen"], "status")
        self.assertIs(status["success"], True)
        self.assertTrue(status["body"])

    def test_self_transfer(self):
        if LEGACY:
            self.skipTest("C simulator does not emit JSON Lines")
        simulator, api = self.initialized_wallet()
        account = [0x80000056, 0x80000000, 0x80000000]
        config = btc_pb2.BTCScriptConfigWithKeypath(
            script_config=btc_pb2.BTCScriptConfig(simple_type=btc_pb2.BTCScriptConfig.P2TR),
            keypath=account,
        )
        api.btc_sign(
            btc_pb2.BTC,
            [config],
            [
                {
                    "prev_out_hash": b"\x11" * 32,
                    "prev_out_index": 0,
                    "prev_out_value": 100_000_000,
                    "sequence": 0xFFFFFFFE,
                    "keypath": account + [0, 0],
                    "script_config_index": 0,
                    "prev_tx": None,
                }
            ],
            [bitbox02.BTCOutputInternal(account + [0, 1], 80_000_000, 0)],
            locktime=10,
        )
        events = [json.loads(line) for line in simulator.stop().splitlines()]
        recipient = next(e for e in events if e["screen"] == "recipient")
        self.assertIs(recipient["self_transfer"], True)
        self.assertTrue(recipient["recipient"].startswith("bc1p"))
        confirms = {e["id"]: e for e in events if e["screen"] == "confirm" and "id" in e}
        self.assertEqual(confirms["locktime"]["value"], "10")
        self.assertEqual(confirms["high_fee"]["percent"], "25.0")
        self.assertEqual(confirms["high_fee"]["basis"], "send_amount")

    def test_quiet(self):
        if LEGACY:
            self.skipTest("Rust simulator option")
        simulator = self.simulator("--quiet", rust_log="trace", driver=None)
        device = simulator.connect()
        self.addCleanup(device.close)
        report = struct.pack(">IBH", 1, 0xC1, 1) + b"i" + bytes(56)
        device.write(b"\0" + report)
        with simulator.open_socket(simulator.input_port) as controls:
            deadline = time.monotonic() + 30
            while not select.select([device.connection], [], [], 0.25)[0]:
                self.assertLess(time.monotonic(), deadline)
                controls.sendall(SELECT)
        self.assertEqual(device.read(64, 1000)[:5], report[:5])
        self.assertEqual(simulator.stop(), "")
        simulator.errors.seek(0)
        self.assertNotIn(b"INFO", simulator.errors.read())

    def test_actions(self):
        if LEGACY:
            self.skipTest("C simulator has no input socket")
        self.check_actions(tickless=True)

    def test_setup_actions(self):
        if LEGACY:
            self.skipTest("C simulator has no input socket")
        self.check_setup_actions()

    def test_reject(self):
        if LEGACY:
            self.skipTest("C simulator has no input socket")
        simulator = self.simulator()
        api = simulator.api()
        self.addCleanup(api.close)
        simulator.driver.reject_next = tap("top", 10)
        with self.assertRaises(bitbox_api_protocol.UserAbortException):
            api.set_device_name("Rejected")
        self.assertNotEqual(api.device_info()["name"], "Rejected")
        simulator.stop()

    def test_screen_log_escaping(self):
        if LEGACY:
            self.skipTest("C simulator does not emit JSON Lines")
        simulator = self.simulator(rust_log="debug")
        api = simulator.api()
        self.addCleanup(api.close)
        name = 'Test "slash" \\'
        api.set_device_name(name)
        events = [json.loads(line) for line in simulator.stop().splitlines()]
        self.assertIn(name, [event.get("body") for event in events])

    def test_bip85_menu(self):
        if LEGACY:
            self.skipTest("C simulator does not emit JSON Lines")
        simulator = self.simulator("--preseed")
        api = simulator.api()
        self.addCleanup(api.close)
        api.bip85_bip39()
        simulator.stop()

    def test_hangup_reconnect(self):
        simulator = self.simulator()
        api = simulator.api()
        self.addCleanup(api.close)
        api.set_device_name("Before hangup")
        simulator.process.send_signal(signal.SIGHUP)
        time.sleep(0.1)
        api.close()
        self.assertIsNone(simulator.process.poll())
        api = simulator.api()
        self.addCleanup(api.close)
        self.assertEqual(api.device_info()["name"], "Before hangup")
        simulator.stop()

    def test_shutdown(self):
        for signum in (signal.SIGINT, signal.SIGTERM):
            for connected in (False, True):
                with self.subTest(signal=signum, connected=connected):
                    simulator = self.simulator()
                    connection = simulator.connect()
                    self.addCleanup(connection.close)
                    if not connected:
                        connection.close()
                        time.sleep(0.1)
                    else:
                        connection.connection.sendall(
                            struct.pack(">IBH", 1, 0xC1, 1) + b"i" + bytes(56)
                        )
                        connection.read(64, 1000)
                        time.sleep(0.02)
                    simulator.stop(signum)
                    with socket.socket() as listener:
                        listener.bind(("0.0.0.0", simulator.port))

    def test_sign_message_and_passphrase(self):
        simulator, api = self.initialized_wallet()
        api.enable_mnemonic_passphrase()
        api.close()
        time.sleep(0.1)
        api = simulator.api()
        self.addCleanup(api.close)
        config = btc_pb2.BTCScriptConfigWithKeypath(
            script_config=btc_pb2.BTCScriptConfig(simple_type=btc_pb2.BTCScriptConfig.P2WPKH),
            keypath=[0x80000054, 0x80000000, 0x80000000, 0, 0],
        )
        signature, _, _ = api.btc_sign_msg(btc_pb2.BTC, config, b"simulator compatibility")
        self.assertEqual(len(signature), 64)
        self.assertTrue(api.device_info()["mnemonic_passphrase_enabled"])
        simulator.stop()

    def test_preseed(self):
        if LEGACY:
            self.skipTest("Rust simulator option")
        simulator = self.simulator("--preseed")
        api = simulator.api()
        self.addCleanup(api.close)
        self.assertTrue(api.device_info()["initialized"])
        fingerprint = api.root_fingerprint()
        api.show_mnemonic()
        self.assertTrue(api.reset())
        api.close()
        api = simulator.api()
        self.addCleanup(api.close)
        self.assertFalse(api.device_info()["initialized"])
        restore(api)
        self.assertTrue(api.device_info()["initialized"])
        self.assertEqual(api.root_fingerprint(), fingerprint)
        api.show_mnemonic()
        simulator.stop()

    def test_reset_disconnect(self):
        if LEGACY:
            self.skipTest("C simulator keeps the reset connection open")
        for preseed in (False, True):
            with self.subTest(preseed=preseed):
                simulator = self.simulator(*(["--preseed"] if preseed else []))
                api = simulator.api()
                self.addCleanup(api.close)
                self.assertEqual(api.device_info()["initialized"], preseed)
                default_name = api.device_info()["name"]
                for _ in range(2):
                    if not api.device_info()["initialized"]:
                        restore(api)
                    api.set_device_name("Before reset")
                    api = self.reset_and_reconnect(simulator, api)
                    self.assertEqual(api.device_info()["name"], default_name)
                simulator.stop()

    def test_payment_request_identities(self):
        simulator, api = self.initialized_wallet()
        response = api._eth_msg_query(payment_request(), expected_response="sign")
        self.assertEqual(len(response.sign.signature), 65)
        invalid = payment_request()
        invalid.sign_eip1559.payment_request.signature = bytes(64)
        for request in [invalid, payment_request("Unknown Merchant")]:
            with self.assertRaises(bitbox_api_protocol.Bitbox02Exception):
                api._eth_msg_query(request, expected_response="sign")
        self.assertTrue(api.device_info()["initialized"])
        simulator.stop()

    def test_hangup_during_signing(self):
        simulator, api = self.initialized_wallet()
        config = btc_pb2.BTCScriptConfigWithKeypath(
            script_config=btc_pb2.BTCScriptConfig(simple_type=btc_pb2.BTCScriptConfig.P2WPKH),
            keypath=[0x80000054, 0x80000000, 0x80000000, 0, 0],
        )
        request = btc_pb2.BTCRequest(
            sign_message=btc_pb2.BTCSignMessageRequest(
                coin=btc_pb2.BTC,
                script_config=config,
                msg=b"Interrupted signing",
                host_nonce_commitment=antiklepto_pb2.AntiKleptoHostNonceCommitment(
                    commitment=bytes(32)
                ),
            )
        )
        api._btc_msg_query(request, expected_response="antiklepto_signer_commitment")
        simulator.process.send_signal(signal.SIGHUP)
        time.sleep(0.1)
        api.close()
        api = simulator.api()
        self.addCleanup(api.close)
        signature, _, _ = api.btc_sign_msg(btc_pb2.BTC, config, b"New session")
        self.assertEqual(len(signature), 64)
        simulator.stop()

    def test_port_in_use(self):
        simulator = self.simulator()
        device = simulator.connect()
        self.addCleanup(device.close)
        result = subprocess.run(
            [
                str(BINARY),
                *([] if LEGACY else ["--nogui", "--input-port", str(simulator.input_port)]),
                "--port",
                str(simulator.port),
            ],
            capture_output=True,
            timeout=10,
        )
        self.assertNotEqual(result.returncode, 0)
        simulator.stop()

    def test_startup_without_client(self):
        self.check_startup(tickless=True)

    def test_startup_timing(self):
        self.check_startup(tickless=False)

    def check_startup(self, tickless):
        if LEGACY:
            self.skipTest("C simulator does not emit JSON Lines")
        start = time.monotonic()
        simulator = self.simulator(driver=None, tickless=tickless)

        def wait_for_screen(screen, timeout):
            deadline = time.monotonic() + timeout
            while screen not in os.pread(simulator.output.fileno(), 4096, 0):
                self.assertIsNone(simulator.process.poll())
                self.assertLess(time.monotonic(), deadline, screen)
                time.sleep(0.02)

        with simulator.open_socket(simulator.input_port) as controls:
            wait_for_screen(b'"orientation_ready"', 1 if tickless else 10)
            if not tickless:
                self.assertGreaterEqual(time.monotonic() - start, 2.2)
            tap = time.monotonic()
            controls.sendall(SELECT)
            wait_for_screen(b'"lockscreen"', 1 if tickless else 5)
            if not tickless:
                self.assertGreaterEqual(time.monotonic() - tap, 1.3)
        simulator.stop()

    def test_timeout_during_partial_report(self):
        if LEGACY:
            self.skipTest("C simulator does not buffer partial TCP reports")
        simulator = self.simulator()
        device = simulator.connect()
        self.addCleanup(device.close)
        first = struct.pack(">IBH", 1, 0xC1, 60) + bytes(57)
        # Leave the continuation incomplete. The HID timeout must fire without another write.
        device.connection.sendall(first + bytes(3))
        response = device.read(64, 1000)
        self.assertEqual(response[:8], struct.pack(">IBHB", 1, 0xBF, 1, 0x05))
        simulator.stop()

    def test_fragmented_reports(self):
        if LEGACY:
            self.skipTest("C simulator does not buffer partial TCP reports")
        simulator = self.simulator()
        device = simulator.connect()
        self.addCleanup(device.close)
        report = struct.pack(">IBH", 1, 0xC1, 1) + b"i" + bytes(56)
        for start, end in [(0, 1), (1, 7), (7, 31), (31, 64)]:
            device.connection.sendall(report[start:end])
            time.sleep(0.02)
        response = device.read(64, 1000)
        self.assertEqual(response[:5], report[:5])
        self.assertRegex(response[8:24], rb"v\d+\.\d+\.\d+")
        # Two HID reports in one TCP write, carrying an invalid RESET with a body.
        first = struct.pack(">IBH", 1, 0xC1, 60) + b"\x03" + bytes(56)
        second = struct.pack(">IB", 1, 0) + bytes(59)
        device.connection.sendall(first + second)
        response = device.read(64, 1000)
        self.assertEqual(response[:8], struct.pack(">IBH", 1, 0xC1, 1) + b"\x03")
        simulator.stop()

    def test_partial_frame_hangup(self):
        if LEGACY:
            self.skipTest("C simulator does not buffer partial TCP reports")
        simulator = self.simulator()
        device = simulator.connect()
        self.addCleanup(device.close)
        device.connection.sendall(b"\x00\x00\x00")
        time.sleep(0.05)
        simulator.process.send_signal(signal.SIGHUP)
        self.assertEqual(device.connection.recv(1), b"")
        api = simulator.api()
        self.addCleanup(api.close)
        api.set_device_name("New connection")
        self.assertEqual(api.device_info()["name"], "New connection")
        simulator.stop()

    def test_hangup_without_client(self):
        if LEGACY:
            self.skipTest("C accept() exits on an idle SIGHUP")
        simulator = self.simulator()
        device = simulator.connect()
        device.close()
        time.sleep(0.1)
        simulator.process.send_signal(signal.SIGHUP)
        time.sleep(0.05)
        api = simulator.api()
        self.addCleanup(api.close)
        self.assertFalse(api.device_info()["initialized"])
        simulator.stop()

    def test_single_client(self):
        simulator = self.simulator()
        first = simulator.connect()
        self.addCleanup(first.close)
        second = simulator.connect()
        self.addCleanup(second.close)
        report = struct.pack(">IBH", 1, 0xC1, 1) + b"i" + bytes(56)
        first.connection.sendall(report)
        expected = first.read(64, 1000)
        second.connection.sendall(report)
        second.connection.settimeout(0.1)
        with self.assertRaises(socket.timeout):
            second.connection.recv(64)
        first.close()
        second.connection.settimeout(10)
        self.assertEqual(second.read(64, 1000), expected)
        simulator.stop()


class TouchDriver:
    slide = False

    def gestures(self, event):
        if event["screen"] != "confirm":
            return b""
        if not self.slide:
            return b'{"event":"tap","x":360,"y":720}\n'
        drag = [{"event": "touch", "x": x, "y": 725, "pressed": True} for x in range(60, 421, 60)]
        drag.append({"event": "touch", "x": 420, "y": 725, "pressed": False})
        return b"".join(json.dumps(sample).encode() + b"\n" for sample in drag)


class BitBox03Tests(SimulatorTestCase):
    def test_setup_actions(self):
        self.check_setup_actions()

    def test_actions(self):
        for tickless in (False, True):
            with self.subTest(tickless=tickless):
                self.check_actions(tickless)

    def test_reset_disconnect(self):
        for tickless in (False, True):
            with self.subTest(tickless=tickless):
                simulator = self.simulator(
                    "--preseed", "--unlock", "--passphrase", tickless=tickless
                )
                api = simulator.api()
                self.addCleanup(api.close)
                info = api.device_info()
                self.assertTrue(info["initialized"])
                self.assertTrue(info["mnemonic_passphrase_enabled"])
                api = self.reset_and_reconnect(simulator, api)
                self.assertFalse(api.device_info()["mnemonic_passphrase_enabled"])
                simulator.stop()

    def test_touch_input(self):
        for tickless in (False, True):
            with self.subTest(tickless=tickless):
                simulator = self.simulator(
                    "--preseed", "--unlock", tickless=tickless, driver=TouchDriver
                )
                api = simulator.api()
                self.addCleanup(api.close)
                simulator.driver.slide = True
                api.enable_mnemonic_passphrase()
                self.assertTrue(api.device_info()["mnemonic_passphrase_enabled"])
                simulator.stop()


def run_parallel(jobs):
    def run_test(name):
        output = io.StringIO()
        result = unittest.TextTestRunner(stream=output, verbosity=2).run(SimulatorTests(name))
        report = output.getvalue()
        if result.wasSuccessful():
            report = report.splitlines()[0]
        print(report, file=sys.stderr, flush=True)
        return result.wasSuccessful()

    start = time.monotonic()
    names = unittest.defaultTestLoader.getTestCaseNames(SimulatorTests)
    # Run the repeated wallet restores and real-time startup alongside shorter tests.
    names.sort(key=lambda name: name not in ("test_reset_disconnect", "test_startup_timing"))
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        results = list(pool.map(run_test, names))
    print(f"Ran {len(results)} tests in {time.monotonic() - start:.3f}s", file=sys.stderr)
    return all(results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path)
    profile = parser.add_mutually_exclusive_group()
    profile.add_argument("--debug", action="store_true", help="Use the debug simulator")
    profile.add_argument("--legacy", action="store_true")
    parser.add_argument("--jobs", type=int, default=1, help="Run the full suite in parallel")
    options, remaining = parser.parse_known_args()
    if options.binary:
        BINARY = options.binary.resolve()
    elif options.debug:
        BINARY = (TARGET / "debug/simulator").resolve()
    LEGACY = options.legacy
    if options.jobs < 1:
        parser.error("--jobs must be positive")
    if options.jobs > 1:
        if remaining:
            parser.error("Use --jobs 1 with unittest arguments")
        sys.exit(0 if run_parallel(options.jobs) else 1)
    unittest.main(argv=[__file__, *remaining], defaultTest="SimulatorTests")
