# SPDX-License-Identifier: Apache-2.0

"""Development stage1 signing and updater packaging tests."""

import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import ecdsa

from scripts import bootloader_update, image_header


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]


def stage1_image(product_id: int = 1, flags: int = 1) -> bytes:
    payload = bytes(range(256)) * 32
    header = image_header.build_header(
        manifest={
            "magic": b"BBS1",
            "flags": flags,
            "product_id": product_id,
            "monotonic_version": 3,
            "marketing_version": "v1.2.4+dev",
        },
        code_size=len(payload),
    )
    return header + payload


class BootloaderUpdateTests(unittest.TestCase):
    """Keep signed development images compatible with the stage0 format."""

    # Signing preserves the image, is deterministic, and uses all three requested ASCII keys.
    def test_sign_development_stage1(self) -> None:
        for product_id in range(1, 5):
            with self.subTest(product_id=product_id):
                original = stage1_image(product_id)
                signed = bootloader_update._sign_development_stage1(original)
                self.assertEqual(signed, bootloader_update._sign_development_stage1(original))
                self.assertEqual(signed[:832], original[:832])
                self.assertEqual(signed[1024:], original[1024:])
                digest = hashlib.sha256(b"\x01" + original[:832] + original[1024:]).digest()
                for index, key in enumerate((b"a" * 32, b"b" * 32, b"c" * 32)):
                    public_key = ecdsa.SigningKey.from_string(
                        key, curve=ecdsa.NIST256p
                    ).verifying_key
                    signature = signed[832 + index * 64 : 896 + index * 64]
                    self.assertTrue(public_key.verify(signature, digest, hashfunc=hashlib.sha256))
                payload = bootloader_update._update_payload(signed, product_id, development=True)
                self.assertEqual(payload[: len(signed)], signed)
                self.assertEqual(payload[len(signed) :], b"\xff" * (0xC000 - len(signed)))

    # Public dummy keys must never be used by this command to sign production images.
    def test_reject_production_signing(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "only sign development"):
            bootloader_update._sign_development_stage1(stage1_image(flags=0))

    # Any two correct key slots suffice; zero or one signature must fail.
    def test_development_signature_threshold(self) -> None:
        signed = bootloader_update._sign_development_stage1(stage1_image())
        for mask in range(8):
            with self.subTest(mask=mask):
                image = bytearray(signed)
                for index in range(3):
                    if not mask & (1 << index):
                        image[832 + index * 64 : 896 + index * 64] = bytes(64)
                if mask.bit_count() >= 2:
                    bootloader_update._update_payload(bytes(image), 1, development=True)
                else:
                    with self.assertRaisesRegex(RuntimeError, "signatures do not verify"):
                        bootloader_update._update_payload(bytes(image), 1, development=True)

    # Signatures authenticate the metadata and the entire body, including a partial upload.
    def test_reject_changed_or_incomplete_images(self) -> None:
        signed = bootloader_update._sign_development_stage1(stage1_image())
        for offset in (4, 10, 24, 1024, len(signed) - 1):
            with self.subTest(offset=offset):
                changed_image = bytearray(signed)
                changed_image[offset] ^= 1
                with self.assertRaises(RuntimeError):
                    bootloader_update._update_payload(bytes(changed_image), 1, development=True)
        for image in (
            signed[:1023],
            signed[:-1],
            signed[:4096] + b"\xff" * (len(signed) - 4096),
            stage1_image(),
        ):
            with self.subTest(length=len(image)):
                with self.assertRaises(RuntimeError):
                    bootloader_update._update_payload(image, 1, development=True)

    # A valid image cannot be embedded for another product or the production mode.
    def test_reject_wrong_product_or_mode(self) -> None:
        signed = bootloader_update._sign_development_stage1(stage1_image())
        with self.assertRaisesRegex(RuntimeError, "product id mismatch"):
            bootloader_update._update_payload(signed, 2, development=True)
        with self.assertRaisesRegex(RuntimeError, "unexpected.*flags"):
            bootloader_update._update_payload(signed, 1, development=False)

    # Key slots are distinct: repeating one valid signature cannot satisfy the threshold.
    def test_reject_repeated_signature(self) -> None:
        signed = bootloader_update._sign_development_stage1(stage1_image())
        repeated = signed[:832] + signed[832:896] * 3 + signed[1024:]
        with self.assertRaisesRegex(RuntimeError, "signatures do not verify"):
            bootloader_update._update_payload(repeated, 1, development=True)

    # Exercise the in-place signing command and the header output used to update the ELF.
    def test_sign_command(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            binary = Path(temporary) / "stage1.bin"
            header = Path(temporary) / "header.bin"
            original = stage1_image()
            binary.write_bytes(original)
            subprocess.run(
                [
                    sys.executable,
                    str(REPOSITORY_ROOT / "scripts/bootloader_update.py"),
                    "sign-development-stage1",
                    "--input-bin",
                    str(binary),
                    "--out-bin",
                    str(binary),
                    "--out-header",
                    str(header),
                ],
                check=True,
            )
            signed = binary.read_bytes()
            self.assertEqual(signed, bootloader_update._sign_development_stage1(original))
            self.assertEqual(header.read_bytes(), signed[:1024])

    # Both production and development bundles must pass the same packaging validation.
    def test_bundled_stage1_images(self) -> None:
        images = sorted((REPOSITORY_ROOT / "src/bootloader_upgrade/bin").glob("*stage1*.bin"))
        self.assertEqual(len(images), 8)
        for path in images:
            with self.subTest(image=path.name):
                image = path.read_bytes()
                header = bootloader_update._unpack_header(image[:1024])
                development = "-development." in path.name
                bootloader_update._update_payload(image, header["product_id"], development)


if __name__ == "__main__":
    unittest.main()
