# SPDX-License-Identifier: Apache-2.0

"""Interact with a BitBox02 bootloader."""

import struct
import typing
import io
import math
import hashlib
import enum
import warnings
from typing import TypedDict

import semver

from bitbox02.communication import TransportLayer

from bitbox02.communication.devices import (
    DeviceInfo,
    parse_device_version,
    BB02MULTI_BOOTLOADER,
    BB02BTC_BOOTLOADER,
    BITBOX02PLUS_MULTI_BOOTLOADER,
    BITBOX02PLUS_BTC_BOOTLOADER,
)

BOOTLOADER_CMD = 0x80 + 0x40 + 0x03
NUM_ROOT_KEYS = 3
NUM_SIGNING_KEYS = 3
BOOTLOADER_NEW_SIGHASH_VERSION = semver.VersionInfo(1, 2, 0)
BOOTLOADER_VERSIONED_SIGHASH_VERSION = semver.VersionInfo(1, 2, 3)

MAX_FIRMWARE_SIZE = 884736  # 928kB - 64kB
CHUNK_SIZE = 4096
# max number of chunks that can be written when flashing the firmware
assert MAX_FIRMWARE_SIZE % CHUNK_SIZE == 0
FIRMWARE_CHUNKS = MAX_FIRMWARE_SIZE // CHUNK_SIZE

SIGDATA_MAGIC_BITBOX02_MULTI = struct.pack(">I", 0x653F362B)
SIGDATA_MAGIC_BITBOX02_BTCONLY = struct.pack(">I", 0x11233B0B)
SIGDATA_MAGIC_BITBOX02PLUS_MULTI = struct.pack(">I", 0x5B648CEB)
SIGDATA_MAGIC_BITBOX02PLUS_BTCONLY = struct.pack(">I", 0x48714774)
SIGDATA_MAGICS = (
    SIGDATA_MAGIC_BITBOX02_MULTI,
    SIGDATA_MAGIC_BITBOX02_BTCONLY,
    SIGDATA_MAGIC_BITBOX02PLUS_MULTI,
    SIGDATA_MAGIC_BITBOX02PLUS_BTCONLY,
)

PRODUCT_ID_BITBOX02_MULTI = 1
PRODUCT_ID_BITBOX02_BTCONLY = 2
PRODUCT_ID_BITBOX02PLUS_MULTI = 3
PRODUCT_ID_BITBOX02PLUS_BTCONLY = 4

MAGIC_LEN = 4

VERSION_LEN = 4
SIGNING_PUBKEYS_DATA_LEN = VERSION_LEN + NUM_SIGNING_KEYS * 64 + NUM_ROOT_KEYS * 64
FIRMWARE_DATA_LEN = VERSION_LEN + NUM_SIGNING_KEYS * 64
SIGDATA_LEN = SIGNING_PUBKEYS_DATA_LEN + FIRMWARE_DATA_LEN


class SecureChipModel(enum.Enum):
    """Secure chip model variants for the BitBox02 platform."""

    ATECC = "ATECC"
    OPTIGA = "Optiga"


class Hardware(TypedDict):
    """Hardware configuration containing secure chip model information."""

    secure_chip_model: SecureChipModel


class VersionInfo(TypedDict):
    firmware_version: int
    signing_pubkeys_version: int
    stage0_version: typing.Optional[int]


class BootloaderError(Exception):
    """A nonzero status returned by the bootloader API."""

    def __init__(self, code: int) -> None:
        self.code = code
        super().__init__(f"bootloader API error: code={code}")


class InvalidFirmwareMagic(ValueError):
    """The input does not start with a signed-firmware magic."""


def parse_signed_firmware(firmware: bytes) -> typing.Tuple[bytes, bytes, bytes]:
    """Parse and validate signed firmware into magic, signature data, and payload."""

    if len(firmware) < MAGIC_LEN:
        raise InvalidFirmwareMagic("invalid magic")
    magic, firmware = firmware[:MAGIC_LEN], firmware[MAGIC_LEN:]
    if magic not in SIGDATA_MAGICS:
        raise InvalidFirmwareMagic("invalid magic")
    if len(firmware) <= SIGDATA_LEN:
        raise ValueError("firmware too small")

    sigdata, firmware = firmware[:SIGDATA_LEN], firmware[SIGDATA_LEN:]
    if len(firmware) > MAX_FIRMWARE_SIZE:
        raise ValueError("firmware too big")
    return magic, sigdata, firmware


class Bootloader:
    """
    One instance of a BitBox02 Bootloader, exposing the bootloader API.
    """

    def __init__(self, transport: TransportLayer, device_info: DeviceInfo):
        self._transport = transport
        self.expected_magic = {
            BB02MULTI_BOOTLOADER: SIGDATA_MAGIC_BITBOX02_MULTI,
            BB02BTC_BOOTLOADER: SIGDATA_MAGIC_BITBOX02_BTCONLY,
            BITBOX02PLUS_MULTI_BOOTLOADER: SIGDATA_MAGIC_BITBOX02PLUS_MULTI,
            BITBOX02PLUS_BTC_BOOTLOADER: SIGDATA_MAGIC_BITBOX02PLUS_BTCONLY,
        }.get(device_info["product_string"])
        self.product_id = {
            BB02MULTI_BOOTLOADER: PRODUCT_ID_BITBOX02_MULTI,
            BB02BTC_BOOTLOADER: PRODUCT_ID_BITBOX02_BTCONLY,
            BITBOX02PLUS_MULTI_BOOTLOADER: PRODUCT_ID_BITBOX02PLUS_MULTI,
            BITBOX02PLUS_BTC_BOOTLOADER: PRODUCT_ID_BITBOX02PLUS_BTCONLY,
        }.get(device_info["product_string"])
        version = parse_device_version(device_info["serial_number"])
        version_identifiers = [
            identifier
            for metadata in (version.prerelease, version.build)
            if metadata is not None
            for identifier in metadata.split(".")
        ]
        self._is_development = "dev" in version_identifiers
        # Delete the prelease part, as it messes with the comparison (e.g. 3.0.0-pre < 3.0.0 is
        # True, but the 3.0.0-pre has already the same API breaking changes like 3.0.0...).
        self.version = version.replace(prerelease=None)
        assert self.expected_magic
        assert self.product_id

    def is_development(self) -> bool:
        """Returns whether this is a development bootloader."""
        return self._is_development

    def is_devdevice(self) -> bool:
        """Deprecated: use is_development()."""
        warnings.warn(
            "Bootloader.is_devdevice() is deprecated; use is_development() instead.",
            DeprecationWarning,
            stacklevel=2,
        )
        return self.is_development()

    def _query(self, msg: bytes) -> bytes:
        cid = self._transport.generate_cid()
        response = self._transport.query(msg, BOOTLOADER_CMD, cid)
        if response[0] != msg[0]:
            raise Exception("bootloader api error, expected {}, got {}".format(msg[0], response[0]))
        if response[1] != 0:
            raise BootloaderError(response[1])
        return response[2:]

    def versions(self) -> VersionInfo:
        """
        The stage0 version is None if the bootloader does not report it.
        """
        response = io.BytesIO(self._query(b"v"))
        try:
            firmware_v, signing_pubkeys_v = struct.unpack("<II", response.read(8))
            stage0_bytes = response.read(2)
            stage0_v = struct.unpack("<H", stage0_bytes)[0] if stage0_bytes else 0
        except struct.error as error:
            raise ValueError("invalid version response length") from error
        return {
            "firmware_version": firmware_v,
            "signing_pubkeys_version": signing_pubkeys_v,
            "stage0_version": stage0_v or None,
        }

    def hardware(self) -> Hardware:
        """
        Returns (hardware variant).
        """
        secure_chip: SecureChipModel = SecureChipModel.ATECC

        # Previous bootloader versions do not support the call and have ATECC SC.
        if self.version >= "1.1.0":
            response = self._query(b"W")
            response_code = response[:1]

            if response_code == b"\x00":
                secure_chip = SecureChipModel.ATECC
            elif response_code == b"\x01":
                secure_chip = SecureChipModel.OPTIGA
            else:
                raise ValueError(f"Unrecognized securechip model: {response_code!r}")
        return {"secure_chip_model": secure_chip}

    def get_hashes(
        self, display_firmware_hash: bool = False, display_signing_keydata_hash: bool = False
    ) -> typing.Tuple[bytes, bytes]:
        """
        Returns (firmare hash, signing keydata hash).
        If display is True, the hash is shown on the device screen.
        """
        response = self._query(
            b"h" + bytes([int(display_firmware_hash), int(display_signing_keydata_hash)])
        )
        firmware_hash, signing_keydata_hash = response[:32], response[32:64]
        return firmware_hash, signing_keydata_hash

    def show_firmware_hash_enabled(self) -> bool:
        """
        Returns whether the bootloader will automatically show the firmware hash on boot.
        """
        return bool(self._query(b"H\xff")[0])

    def set_show_firmware_hash(self, enable: bool) -> None:
        """
        Enables/disables whether the bootloader will automatically show the firmware hash on boot.
        """
        self._query(b"H" + bytes([int(enable)]))

    def _erase(self, firmware_num_chunks: int) -> None:
        self._query(b"e" + bytes([firmware_num_chunks]))

    def _write_chunk(self, chunk_num: int, chunk: bytes) -> None:
        if len(chunk) != CHUNK_SIZE:
            raise ValueError("chunk must be 4kB")
        self._query(b"w" + bytes([chunk_num]) + chunk)

    def flash_unsigned_firmware(
        self,
        firmware: bytes,
        progress_callback: typing.Optional[typing.Callable[[float], None]] = None,
    ) -> None:
        """
        Flashes a firmware image onto the bootloader by invoking the erase and write chunk api
        calls. Expects the raw firmware without signatures, and does not flash the signatures.
        """
        if len(firmware) > FIRMWARE_CHUNKS * CHUNK_SIZE:
            raise ValueError("firmware too big")
        if progress_callback is not None:
            progress_callback(0)
        num_chunks = math.ceil(len(firmware) / CHUNK_SIZE)
        self._erase(num_chunks)
        stream = io.BytesIO(firmware)
        chunk_num = 0
        while True:
            chunk = stream.read(CHUNK_SIZE)
            if not chunk:
                break
            if len(chunk) < CHUNK_SIZE:
                chunk += b"\xff" * (CHUNK_SIZE - len(chunk))
            self._write_chunk(chunk_num, chunk)
            chunk_num += 1
            if progress_callback is not None:
                progress_callback(chunk_num / num_chunks)

    def flash_signed_firmware(
        self,
        firmware: bytes,
        progress_callback: typing.Optional[typing.Callable[[float], None]] = None,
    ) -> None:
        """
        Flashes a signed firmware image. The firmware itself is extracted and flashed, then the
        signatures are extracted and flashed.
        """

        magic, sigdata, firmware = parse_signed_firmware(firmware)
        if magic != self.expected_magic:
            raise ValueError("wrong firmware edition")
        self.flash_unsigned_firmware(firmware, progress_callback=progress_callback)
        self.flash_sigdata(sigdata)

    def flash_sigdata(self, sigdata: bytes) -> None:
        """Flashes firmware signature data."""
        if len(sigdata) != SIGDATA_LEN:
            raise ValueError(f"signature data must be {SIGDATA_LEN} bytes")
        self._query(b"s" + sigdata)

    def erase(self) -> None:
        """
        Erases the firmware from the device.
        """
        self._erase(0)

    def _empty_firmware_hash(self, firmware_v: int) -> bytes:
        empty_firmware = struct.pack("<I", firmware_v) + b"\xff" * MAX_FIRMWARE_SIZE
        if self.version >= BOOTLOADER_VERSIONED_SIGHASH_VERSION:
            return hashlib.sha256(
                b"\x01" + struct.pack("<H", self.product_id) + empty_firmware
            ).digest()
        if self.version >= BOOTLOADER_NEW_SIGHASH_VERSION:
            return hashlib.sha256(struct.pack("<H", self.product_id) + empty_firmware).digest()
        return hashlib.sha256(hashlib.sha256(empty_firmware).digest()).digest()

    def erased(self) -> bool:
        """
        Returns True if the the device contains no firmware.
        """
        # We check by comparing the device reported firmware hash.
        # If erased, the firmware is all '\xFF'.
        firmware_v = self.versions()["firmware_version"]
        empty_firmware_hash = self._empty_firmware_hash(firmware_v)
        reported_firmware_hash, _ = self.get_hashes()
        return empty_firmware_hash == reported_firmware_hash

    def reboot(self) -> None:
        self._transport.write(b"r", BOOTLOADER_CMD, self._transport.generate_cid())
        self._transport.close()

    def screen_rotate(self) -> None:
        self._query(b"f")

    def close(self) -> None:
        self._transport.close()
