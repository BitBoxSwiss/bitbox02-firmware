# SPDX-License-Identifier: Apache-2.0

"""BitBox02"""

import os
import sys
import time
from datetime import datetime, timezone
from typing import Optional, List, Dict, Tuple, Any, Generator, Union, Sequence
from typing_extensions import TypedDict

import semver

from bitbox02.communication import (
    BitBoxCommonAPI,
    Bitbox02Exception,
    ERR_GENERIC,
    ERR_DUPLICATE_ENTRY,
)

from .secp256k1 import (
    antiklepto_host_commit,
    antiklepto_verify,
    antiklepto_verify_recoverable,
    validate_recoverable_ecdsa_signature,
)

try:
    from bitbox02.communication.generated import hww_pb2 as hww
    from bitbox02.communication.generated import eth_pb2 as eth
    from bitbox02.communication.generated import btc_pb2 as btc
    from bitbox02.communication.generated import cardano_pb2 as cardano
    from bitbox02.communication.generated import mnemonic_pb2 as mnemonic
    from bitbox02.communication.generated import bitbox02_system_pb2 as bitbox02_system
    from bitbox02.communication.generated import backup_commands_pb2 as backup
    from bitbox02.communication.generated import bitboxsync_pb2 as bitboxsync
    from bitbox02.communication.generated import common_pb2 as common
    from bitbox02.communication.generated import keystore_pb2 as keystore
    from bitbox02.communication.generated import antiklepto_pb2 as antiklepto
    from bitbox02.communication.generated import bluetooth_pb2 as bluetooth
    import google.protobuf.empty_pb2

    # pylint: disable=unused-import,ungrouped-imports
    # We export it in __init__.py
    from bitbox02.communication.generated import system_pb2 as system
except ModuleNotFoundError:
    print("Run `make py` to generate the protobuf messages")
    sys.exit()

try:
    # Optional rlp dependency only needed to sign ethereum transactions.
    # pylint: disable=import-error
    import rlp
except ModuleNotFoundError:
    pass

HARDENED = 0x80000000

STREAMING_THRESHOLD = 6144

Backup = Tuple[str, str, datetime]


class DuplicateEntryException(Exception):
    pass


def _is_taproot_simple(script_config: btc.BTCScriptConfigWithKeypath) -> bool:
    # pylint: disable=no-member
    return (
        script_config.script_config.WhichOneof("config") == "simple_type"
        and script_config.script_config.simple_type == btc.BTCScriptConfig.P2TR
    )


def _is_taproot_policy(script_config: btc.BTCScriptConfigWithKeypath) -> bool:
    return script_config.script_config.WhichOneof(
        "config"
    ) == "policy" and script_config.script_config.policy.policy.startswith("tr(")


def _is_schnorr(script_config: btc.BTCScriptConfigWithKeypath) -> bool:
    return _is_taproot_simple(script_config) or _is_taproot_policy(script_config)


def btc_sign_needs_prevtxs(script_configs: Sequence[btc.BTCScriptConfigWithKeypath]) -> bool:
    """Returns True if the prev_tx field in BTCInputType needs to be
    populated before calling btc_sign(). This is the case if there are
    any non-taproot inputs in the transaction to be signed.
    """
    return not all(map(_is_schnorr, script_configs))


class BTCPrevTxInputType(TypedDict):
    prev_out_hash: bytes
    prev_out_index: int
    signature_script: bytes
    sequence: int


class BTCPrevTxOutputType(TypedDict):
    value: int
    pubkey_script: bytes


class BTCPrevTxType(TypedDict):
    version: int
    locktime: int
    inputs: Sequence[BTCPrevTxInputType]
    outputs: Sequence[BTCPrevTxOutputType]


class BTCInputType(TypedDict):
    prev_out_hash: bytes
    prev_out_index: int
    prev_out_value: int
    sequence: int
    keypath: Sequence[int]
    script_config_index: int
    # Must be the transaction referenced by prev_out_hash. Can be None if `btc_sign_needs_prevtxs()` returns False.
    prev_tx: Optional[BTCPrevTxType]


class BTCOutputInternal:
    # TODO: Use NamedTuple, but not playing well with protobuf types.
    """
    Internal transaction output (output belongs to BitBox).
    """

    def __init__(
        self,
        keypath: Sequence[int],
        value: int,
        script_config_index: int,
        output_script_config_index: Optional[int] = None,
    ):
        """
        keypath: keypath to the change output.
        """
        self.keypath = keypath
        self.value = value
        self.script_config_index = script_config_index
        self.output_script_config_index = output_script_config_index


class BTCOutputExternal:
    # TODO: Use NamedTuple, but not playing well with protobuf types.
    """
    External transaction output.
    """

    def __init__(self, output_type: "btc.BTCOutputType.V", output_payload: bytes, value: int):
        self.type = output_type
        self.payload = output_payload
        self.value = value


BTCOutputType = Union[BTCOutputInternal, BTCOutputExternal]


class BitBoxSyncIdentity(TypedDict):
    auth_public_key: bytes
    wrap_public_key: bytes


class BitBox02(BitBoxCommonAPI):
    """Class to communicate with a BitBox02"""

    # pylint: disable=too-many-public-methods

    def device_info(self) -> Dict[str, Any]:
        """
        Returns an object with device information, e.g. name, passphrase status, etc.
        """
        # pylint: disable=no-member
        request = hww.Request()
        device_info_request = bitbox02_system.DeviceInfoRequest()
        request.device_info.CopyFrom(device_info_request)
        response = self._msg_query(request, expected_response="device_info")
        result: Dict[str, Any] = {
            "name": response.device_info.name,
            "language": response.device_info.language,
            "supported_languages": list(response.device_info.supported_languages),
            "version": response.device_info.version,
            "bootloader_version": (
                response.device_info.bootloader_version
                if response.device_info.HasField("bootloader_version")
                else None
            ),
            "stage0_version": (
                response.device_info.stage0_version
                if response.device_info.HasField("stage0_version")
                else None
            ),
            "initialized": response.device_info.initialized,
            "mnemonic_passphrase_enabled": response.device_info.mnemonic_passphrase_enabled,
            "monotonic_increments_remaining": response.device_info.monotonic_increments_remaining,
        }
        if self.version >= semver.VersionInfo(9, 6, 0):
            result["securechip_model"] = response.device_info.securechip_model
        if response.device_info.bluetooth is not None:
            result["bluetooth"] = {
                "firmware_hash": response.device_info.bluetooth.firmware_hash,
                "firmware_version": response.device_info.bluetooth.firmware_version,
                "enabled": response.device_info.bluetooth.enabled,
            }
        else:
            result["bluetooth"] = None
        if self.version >= semver.VersionInfo(9, 25, 0):
            result["password_stretching_algo"] = response.device_info.password_stretching_algo

        return result

    def set_device_name(self, device_name: str) -> None:
        # pylint: disable=no-member
        request = hww.Request()
        request.device_name.name = device_name
        self._msg_query(request, expected_response="success")

    def set_device_language(self, language: str) -> None:
        # pylint: disable=no-member
        request = hww.Request()
        request.device_language.language = language
        self._msg_query(request, expected_response="success")

    def set_password(self, entropy_size: int = 32) -> bool:
        """
        Returns True if the user entered the password correctly (passwords match).
        Returns False otherwise. Entropy size determines the seed size in bytes; must be 16 or 32.
        """
        assert entropy_size in (16, 32)
        if entropy_size == 16:
            self._require_atleast(semver.VersionInfo(9, 6, 0))

        # pylint: disable=no-member
        request = hww.Request()
        request.set_password.entropy = os.urandom(entropy_size)
        try:
            self._msg_query(request, expected_response="success")
        except Bitbox02Exception as err:
            if err.code == ERR_GENERIC:
                return False
            raise
        return True

    def change_password(self) -> None:
        """
        Changes the device password. The user must unlock with the old password
        and enter and confirm the new password.
        Raises a Bitbox02Exception on failure.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.change_password.CopyFrom(bitbox02_system.ChangePasswordRequest())
        self._msg_query(request, expected_response="success")

    def create_backup(self) -> bool:
        """
        Returns True if the backup was created successfully.
        Returns False otherwise.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.create_backup.timestamp = int(time.time())
        request.create_backup.timezone_offset = time.localtime().tm_gmtoff
        try:
            self._msg_query(request, expected_response="success")
        except Bitbox02Exception as err:
            if err.code == ERR_GENERIC:
                return False
            raise
        return True

    def list_backups(self) -> Generator[Backup, None, None]:
        """
        Returns a pair of id and timestamp's strings that identify the backups.
        """
        # pylint: disable=no-member
        self.insert_sdcard()
        request = hww.Request()
        request.list_backups.CopyFrom(backup.ListBackupsRequest())
        response = self._msg_query(request, expected_response="list_backups")
        for info in response.list_backups.info:
            utcdate = datetime.fromtimestamp(info.timestamp, timezone.utc)
            yield (info.id, info.name, utcdate)

    def restore_backup(self, backup_id: str) -> None:
        """
        Sends a restore API call to the BitBox. Raises a Bitbox02Exception on failure.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.restore_backup.id = backup_id
        request.restore_backup.timestamp = int(time.time())
        request.restore_backup.timezone_offset = time.localtime().tm_gmtoff
        self._msg_query(request, expected_response="success")

    def check_backup(self, silent: bool = False) -> Optional[str]:
        """
        Sends a check backup API call to the BitBox.
        Returns the backup ID if the backup was found and can be restored.
        Otherwise, returns None. If silent is True, the result won't be shown on the device screen.
        """
        # pylint: disable=no-member
        self.insert_sdcard()
        request = hww.Request()
        request.check_backup.CopyFrom(backup.CheckBackupRequest(silent=silent))
        try:
            response = self._msg_query(request, expected_response="check_backup")
        except Bitbox02Exception as err:
            if err.code == ERR_GENERIC:
                return None
            raise
        return response.check_backup.id

    def show_mnemonic(self) -> None:
        """
        Returns True if mnemonic was successfully shown and confirmed.
        Raises a Bitbox02Exception on failure.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.show_mnemonic.CopyFrom(mnemonic.ShowMnemonicRequest())
        self._msg_query(request, expected_response="success")

    def _btc_msg_query(
        self, btc_request: btc.BTCRequest, expected_response: Optional[str] = None
    ) -> btc.BTCResponse:
        """
        Same as _msg_query, but one nesting deeper for bitcoin messages.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.btc.CopyFrom(btc_request)
        btc_response = self._msg_query(request, expected_response="btc").btc
        if (
            expected_response is not None
            and btc_response.WhichOneof("response") != expected_response
        ):
            raise Exception(
                "Unexpected response: {}, expected: {}".format(
                    btc_response.WhichOneof("response"), expected_response
                )
            )
        return btc_response

    def btc_xpub(
        self,
        keypath: Sequence[int],
        coin: "btc.BTCCoin.V" = btc.BTC,
        xpub_type: "btc.BTCPubRequest.XPubType.V" = btc.BTCPubRequest.XPUB,
        display: bool = True,
    ) -> str:
        """
        keypath is a list of child derivation numbers.
        e.g. m/44'/0'/1' corresponds to [44+HARDENED, 0+HARDENED, 1+HARDENED].
        """
        # pylint: disable=no-member,too-many-arguments
        request = hww.Request()
        request.btc_pub.CopyFrom(
            btc.BTCPubRequest(coin=coin, keypath=keypath, xpub_type=xpub_type, display=display)
        )
        return self._msg_query(request).pub.pub

    def btc_xpubs(
        self,
        keypaths: Sequence[Sequence[int]],
        coin: "btc.BTCCoin.V" = btc.BTC,
        xpub_type: "btc.BTCXpubsRequest.XPubType.V" = btc.BTCXpubsRequest.XPUB,
    ) -> List[str]:
        """
        Retrieve up to 20 xpubs.
        """
        self._require_atleast(semver.VersionInfo(9, 24, 0))
        btc_request = btc.BTCRequest()
        btc_request.xpubs.CopyFrom(
            btc.BTCXpubsRequest(
                coin=coin,
                keypaths=[common.Keypath(keypath=keypath) for keypath in keypaths],
                xpub_type=xpub_type,
            )
        )
        return list(self._btc_msg_query(btc_request, expected_response="pubs").pubs.pubs)

    def btc_address(
        self,
        keypath: Sequence[int],
        coin: "btc.BTCCoin.V" = btc.BTC,
        script_config: btc.BTCScriptConfig = btc.BTCScriptConfig(
            simple_type=btc.BTCScriptConfig.P2WPKH
        ),
        display: bool = True,
    ) -> str:
        """
        keypath is a list of child derivation numbers.
        e.g. m/44'/0'/1'/5/10 corresponds to [44+HARDENED, 0+HARDENED, 1+HARDENED, 5, 10].
        """
        # pylint: disable=no-member,too-many-arguments
        request = hww.Request()
        request.btc_pub.CopyFrom(
            btc.BTCPubRequest(
                coin=coin, keypath=keypath, script_config=script_config, display=display
            )
        )
        return self._msg_query(request).pub.pub

    def btc_is_script_config_registered(
        self, coin: "btc.BTCCoin.V", script_config: btc.BTCScriptConfig, keypath: Sequence[int]
    ) -> bool:
        """
        Returns True if the script config / account is already registered.
        """
        # pylint: disable=no-member
        request = btc.BTCRequest()
        request.is_script_config_registered.CopyFrom(
            btc.BTCIsScriptConfigRegisteredRequest(
                registration=btc.BTCScriptConfigRegistration(
                    coin=coin, script_config=script_config, keypath=keypath
                )
            )
        )
        return self._btc_msg_query(
            request, expected_response="is_script_config_registered"
        ).is_script_config_registered.is_registered

    def btc_register_script_config(
        self,
        coin: "btc.BTCCoin.V",
        script_config: btc.BTCScriptConfig,
        keypath: Sequence[int],
        name: str,
        xpub_type: "btc.BTCRegisterScriptConfigRequest.XPubType.V" = btc.BTCRegisterScriptConfigRequest.XPubType.AUTO_ELECTRUM,
    ) -> None:
        """
        Raises Bitbox02Exception with ERR_USER_ABORT on user abort.
        If name is the empty string, it will be prompted on the device.
        """
        # pylint: disable=no-member,too-many-arguments

        if name == "":
            # prompt on device only available since v9.3.0
            self._require_atleast(semver.VersionInfo(9, 3, 0))

        assert len(name) <= 30

        # pylint: disable=no-member
        request = btc.BTCRequest()
        request.register_script_config.CopyFrom(
            btc.BTCRegisterScriptConfigRequest(
                registration=btc.BTCScriptConfigRegistration(
                    coin=coin, script_config=script_config, keypath=keypath
                ),
                name=name,
                xpub_type=xpub_type,
            )
        )
        try:
            self._btc_msg_query(request, expected_response="success")
        except Bitbox02Exception as err:
            if err.code == ERR_DUPLICATE_ENTRY:
                raise DuplicateEntryException(
                    "A multisig account configuration with this name already exists.\n"
                    "Choose another name."
                )
            raise

    # pylint: disable=too-many-arguments
    def btc_sign(
        self,
        coin: "btc.BTCCoin.V",
        script_configs: Sequence[btc.BTCScriptConfigWithKeypath],
        inputs: Sequence[BTCInputType],
        outputs: Sequence[BTCOutputType],
        version: int = 1,
        locktime: int = 0,
        format_unit: "btc.BTCSignInitRequest.FormatUnit.V" = btc.BTCSignInitRequest.FormatUnit.DEFAULT,
        output_script_configs: Optional[Sequence[btc.BTCScriptConfigWithKeypath]] = None,
        bip322_message: Optional[bytes] = None,
    ) -> Sequence[Tuple[int, bytes]]:
        """
        coin: the first element of all provided keypaths must match the coin:
        - BTC: 0 + HARDENED
        - Testnets: 1 + HARDENED
        - LTC: 2 + HARDENED
        script_configs: types of all inputs and outputs belonging to the same account (change or non-change). The first element of all provided
        keypaths must match this type:
        - SCRIPT_P2PKH: 44 + HARDENED
        - SCRIPT_P2WPKH_P2SH: 49 + HARDENED
        - SCRIPT_P2WPKH: 84 + HARDENED
        - SCRIPT_P2TR: 86 + HARDENED
        inputs: transaction inputs. The previous transactions of the inputs need to be provided
          if `btc_sign_needs_prevtxs()` returns True.
        outputs: transaction outputs. Can be an external output
        (BTCOutputExternal) or an internal output for change (BTCOutputInternal).
        version: transaction version, 1 or 2. For BIP-322 message signing, 0 or 2.
        locktime: consensus nLockTime, interpreted as a block height or Unix timestamp.
        format_unit: defines in which unit amounts will be displayed
        output_script_configs: script types for outputs belonging to the same keystore
        bip322_message: if set, sign this BIP-322 message instead of a transaction. It is the
        value of the PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE field of the PSBT. The inputs and outputs
        must be the ones of the BIP-322 to_sign transaction: the first input spends the to_spend
        transaction of the message, additional inputs make it a proof of funds, and the only output
        is an OP_RETURN without data.
        Returns: list of (input index, signature) tuples in input order.
        Raises Bitbox02Exception with ERR_USER_ABORT on user abort.
        """
        # pylint: disable=no-member,too-many-branches,too-many-statements

        # Anti-klepto support for BTC transaction signing was added in v9.4.0.
        self._require_atleast(semver.VersionInfo(9, 4, 0))

        if bip322_message is not None:
            # BIP-322 message signing supported since v9.28.0.
            self._require_atleast(semver.VersionInfo(9, 28, 0))
            assert version in (0, 2)
        else:
            assert version in (1, 2)

        if locktime >= 500_000_000:
            # Timestamp-based nLockTime supported since v9.27.0.
            self._require_atleast(semver.VersionInfo(9, 27, 0))

        if any(map(_is_taproot_simple, script_configs)):
            self._require_atleast(semver.VersionInfo(9, 10, 0))

        if output_script_configs:
            # Attaching output info supported since v9.22.0.
            self._require_atleast(semver.VersionInfo(9, 22, 0))

        if any(
            map(
                lambda output: isinstance(output, BTCOutputExternal)
                and output.type == btc.BTCOutputType.OP_RETURN,
                outputs,
            )
        ):
            # OP_RETURN supported sice v9.24.0
            self._require_atleast(semver.VersionInfo(9, 24, 0))

        sigs: List[bytes] = [b""] * len(inputs)

        # Init request
        request = hww.Request()
        request.btc_sign_init.CopyFrom(
            btc.BTCSignInitRequest(
                coin=coin,
                script_configs=script_configs,
                version=version,
                num_inputs=len(inputs),
                num_outputs=len(outputs),
                locktime=locktime,
                format_unit=format_unit,
                output_script_configs=output_script_configs,
                bip322_message=bip322_message,
            )
        )
        next_response = self._msg_query(request, expected_response="btc_sign_next").btc_sign_next

        is_inputs_pass2 = False
        while True:
            if next_response.type == btc.BTCSignNextResponse.INPUT:
                input_index = next_response.index
                if not 0 <= input_index < len(inputs):
                    raise ValueError("Input index out of bounds")
                if sigs[input_index]:
                    raise ValueError("Input already signed")
                tx_input = inputs[input_index]

                request = hww.Request()
                request.btc_sign_input.CopyFrom(
                    btc.BTCSignInputRequest(
                        prevOutHash=tx_input["prev_out_hash"],
                        prevOutIndex=tx_input["prev_out_index"],
                        prevOutValue=tx_input["prev_out_value"],
                        sequence=tx_input["sequence"],
                        keypath=tx_input["keypath"],
                        script_config_index=tx_input["script_config_index"],
                    )
                )

                # Anti-Klepto protocol not supported yet for Schnorr signatures.
                input_is_schnorr = _is_schnorr(script_configs[tx_input["script_config_index"]])
                perform_antiklepto = is_inputs_pass2 and not input_is_schnorr

                if perform_antiklepto:
                    host_nonce = os.urandom(32)
                    request.btc_sign_input.host_nonce_commitment.commitment = (
                        antiklepto_host_commit(host_nonce)
                    )

                next_response = self._msg_query(
                    request, expected_response="btc_sign_next"
                ).btc_sign_next

                if perform_antiklepto:
                    assert next_response.type == btc.BTCSignNextResponse.HOST_NONCE
                    assert next_response.HasField("anti_klepto_signer_commitment")
                    signer_commitment = next_response.anti_klepto_signer_commitment.commitment

                    btc_request = btc.BTCRequest()
                    btc_request.antiklepto_signature.CopyFrom(
                        antiklepto.AntiKleptoSignatureRequest(host_nonce=host_nonce)
                    )
                    next_response = self._btc_msg_query(
                        btc_request, expected_response="sign_next"
                    ).sign_next

                    if self.debug:
                        print(
                            f"For input {input_index}, the host contributed the nonce {host_nonce.hex()}"
                        )

                if is_inputs_pass2:
                    if not next_response.has_signature:
                        raise ValueError("Missing input signature")
                    if len(next_response.signature) != 64:
                        raise ValueError("Input signature must be 64 bytes")
                    if perform_antiklepto:
                        antiklepto_verify(host_nonce, signer_commitment, next_response.signature)

                        if self.debug:
                            print(f"Antiklepto nonce verification PASSED for input {input_index}")
                    sigs[input_index] = next_response.signature

                if input_index == len(inputs) - 1:
                    is_inputs_pass2 = True

            elif next_response.type == btc.BTCSignNextResponse.PREVTX_INIT:
                prevtx = inputs[next_response.index]["prev_tx"]
                assert prevtx, "Previous transaction missing"
                btc_request = btc.BTCRequest()
                btc_request.prevtx_init.CopyFrom(
                    btc.BTCPrevTxInitRequest(
                        version=prevtx["version"],
                        num_inputs=len(prevtx["inputs"]),
                        num_outputs=len(prevtx["outputs"]),
                        locktime=prevtx["locktime"],
                    )
                )
                next_response = self._btc_msg_query(
                    btc_request, expected_response="sign_next"
                ).sign_next
            elif next_response.type == btc.BTCSignNextResponse.PREVTX_INPUT:
                prevtx = inputs[next_response.index]["prev_tx"]
                assert prevtx, "Previous transaction missing"
                prevtx_input = prevtx["inputs"][next_response.prev_index]
                btc_request = btc.BTCRequest()
                btc_request.prevtx_input.CopyFrom(
                    btc.BTCPrevTxInputRequest(
                        prev_out_hash=prevtx_input["prev_out_hash"],
                        prev_out_index=prevtx_input["prev_out_index"],
                        signature_script=prevtx_input["signature_script"],
                        sequence=prevtx_input["sequence"],
                    )
                )
                next_response = self._btc_msg_query(
                    btc_request, expected_response="sign_next"
                ).sign_next
            elif next_response.type == btc.BTCSignNextResponse.PREVTX_OUTPUT:
                prevtx = inputs[next_response.index]["prev_tx"]
                assert prevtx, "Previous transaction missing"
                prevtx_output = prevtx["outputs"][next_response.prev_index]
                btc_request = btc.BTCRequest()
                btc_request.prevtx_output.CopyFrom(
                    btc.BTCPrevTxOutputRequest(
                        value=prevtx_output["value"], pubkey_script=prevtx_output["pubkey_script"]
                    )
                )
                next_response = self._btc_msg_query(
                    btc_request, expected_response="sign_next"
                ).sign_next
            elif next_response.type == btc.BTCSignNextResponse.OUTPUT:
                output_index = next_response.index
                tx_output = outputs[output_index]

                request = hww.Request()
                if isinstance(tx_output, BTCOutputInternal):
                    if tx_output.output_script_config_index is not None:
                        # Attaching output info supported since v9.22.0.
                        self._require_atleast(semver.VersionInfo(9, 22, 0))
                    request.btc_sign_output.CopyFrom(
                        btc.BTCSignOutputRequest(
                            ours=True,
                            value=tx_output.value,
                            keypath=tx_output.keypath,
                            script_config_index=tx_output.script_config_index,
                            output_script_config_index=tx_output.output_script_config_index,
                        )
                    )
                elif isinstance(tx_output, BTCOutputExternal):
                    request.btc_sign_output.CopyFrom(
                        btc.BTCSignOutputRequest(
                            ours=False,
                            type=tx_output.type,
                            payload=tx_output.payload,
                            value=tx_output.value,
                        )
                    )
                next_response = self._msg_query(
                    request, expected_response="btc_sign_next"
                ).btc_sign_next
            elif next_response.type == btc.BTCSignNextResponse.DONE:
                if not all(sigs):
                    raise ValueError("Missing input signature")
                break
            else:
                raise Exception("unexpected response")
        return list(enumerate(sigs))

    def btc_sign_msg(
        self, coin: "btc.BTCCoin.V", script_config: btc.BTCScriptConfigWithKeypath, msg: bytes
    ) -> Tuple[bytes, int, bytes]:
        """
        Returns a 64 byte sig, the recoverable id, and a 65 byte signature containing
        the recid, compatible with Electrum.
        For P2TR, the first and third element are both the BIP-322 "simple" signature (the prefix
        "smp" followed by the base64-encoded witness stack), and the recoverable id is 0.
        """
        # pylint: disable=no-member

        # Anti-klepto support for BTC message signing was added in v9.5.0.
        self._require_atleast(semver.VersionInfo(9, 5, 0))
        if coin in (btc.TBTC, btc.RBTC):
            self._require_atleast(semver.VersionInfo(9, 23, 0))

        request = btc.BTCRequest()
        request.sign_message.CopyFrom(
            btc.BTCSignMessageRequest(coin=coin, script_config=script_config, msg=msg)
        )

        if _is_taproot_simple(script_config):
            # BIP-322 message signing for P2TR supported since v9.28.0. There is no anti-klepto
            # support for Schnorr signatures.
            self._require_atleast(semver.VersionInfo(9, 28, 0))
            signature = self._btc_msg_query(
                request, expected_response="sign_message"
            ).sign_message.signature
            return (signature, 0, signature)

        host_nonce = os.urandom(32)

        request.sign_message.host_nonce_commitment.commitment = antiklepto_host_commit(host_nonce)
        signer_commitment = self._btc_msg_query(
            request, expected_response="antiklepto_signer_commitment"
        ).antiklepto_signer_commitment.commitment

        request = btc.BTCRequest()
        request.antiklepto_signature.CopyFrom(
            antiklepto.AntiKleptoSignatureRequest(host_nonce=host_nonce)
        )

        signature = self._btc_msg_query(
            request, expected_response="sign_message"
        ).sign_message.signature
        antiklepto_verify_recoverable(host_nonce, signer_commitment, signature)

        if self.debug:
            print("Antiklepto nonce verification PASSED")

        sig, recid = signature[:64], signature[64]

        # See https://github.com/spesmilo/electrum/blob/84dc181b6e7bb20e88ef6b98fb8925c5f645a765/electrum/ecc.py#L521-L523
        compressed = 4  # BitBox02 uses only compressed pubkeys
        electrum_sig65 = bytes([27 + compressed + recid]) + sig

        return (sig, recid, electrum_sig65)

    def check_sdcard(self) -> bool:
        # pylint: disable=no-member
        request = hww.Request()
        request.check_sdcard.CopyFrom(bitbox02_system.CheckSDCardRequest())
        response = self._msg_query(request, expected_response="check_sdcard")
        return response.check_sdcard.inserted

    def insert_sdcard(self) -> None:
        # pylint: disable=no-member
        request = hww.Request()
        request.insert_remove_sdcard.CopyFrom(
            bitbox02_system.InsertRemoveSDCardRequest(
                action=bitbox02_system.InsertRemoveSDCardRequest.INSERT_CARD
            )
        )
        self._msg_query(request, expected_response="success")

    def root_fingerprint(self) -> bytes:
        """
        Get the root fingerprint from the bitbox02
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.fingerprint.CopyFrom(common.RootFingerprintRequest())
        response = self._msg_query(request, expected_response="fingerprint")
        return response.fingerprint.fingerprint

    def electrum_encryption_key(self, keypath: Sequence[int]) -> str:
        """
        This call fetches the xpub used for the electrum wallet encryption
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.electrum_encryption_key.CopyFrom(
            keystore.ElectrumEncryptionKeyRequest(keypath=keypath)
        )
        return self._msg_query(request).electrum_encryption_key.key

    def bip85_bip39(self) -> None:
        """Invokes the BIP85-BIP39 workflow on the device"""
        self._require_atleast(semver.VersionInfo(9, 18, 0))

        # pylint: disable=no-member
        request = hww.Request()
        request.bip85.CopyFrom(
            keystore.BIP85Request(
                bip39=google.protobuf.empty_pb2.Empty(),
            )
        )
        response = self._msg_query(request, expected_response="bip85").bip85
        assert response.WhichOneof("app") == "bip39"

    def bip85_ln(self) -> bytes:
        """
        Generates and returns a mnemonic for a hot Lightning wallet from the device using BIP-85.
        """
        self._require_atleast(semver.VersionInfo(9, 17, 0))

        # Only account_number=0 is allowed for now.
        account_number = 0

        # pylint: disable=no-member
        request = hww.Request()
        request.bip85.CopyFrom(
            keystore.BIP85Request(
                ln=keystore.BIP85Request.AppLn(account_number=account_number),
            )
        )
        response = self._msg_query(request, expected_response="bip85").bip85
        assert response.WhichOneof("app") == "ln"
        return response.ln

    def enable_mnemonic_passphrase(self) -> None:
        """
        Enable the bip39 passphrase.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.set_mnemonic_passphrase_enabled.enabled = True
        self._msg_query(request, expected_response="success")

    def disable_mnemonic_passphrase(self) -> None:
        """
        Disable the bip39 passphrase.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.set_mnemonic_passphrase_enabled.enabled = False
        self._msg_query(request, expected_response="success")

    def _eth_msg_query(
        self, eth_request: eth.ETHRequest, expected_response: Optional[str] = None
    ) -> eth.ETHResponse:
        """
        Same as _msg_query, but one nesting deeper for ethereum messages.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.eth.CopyFrom(eth_request)
        eth_response = self._msg_query(request, expected_response="eth").eth
        if (
            expected_response is not None
            and eth_response.WhichOneof("response") != expected_response
        ):
            raise Exception(
                "Unexpected response: {}, expected: {}".format(
                    eth_response.WhichOneof("response"), expected_response
                )
            )
        return eth_response

    def _handle_eth_chunking(
        self, initial_response: eth.ETHResponse, transaction_data: bytes
    ) -> eth.ETHResponse:
        """
        Handle chunk request/response loop for ETH transactions with large data.
        Returns the final response after all chunks have been sent.
        """
        # pylint: disable=no-member
        response = initial_response

        while response.WhichOneof("response") == "data_request_chunk":
            chunk_request = response.data_request_chunk
            offset = chunk_request.offset
            length = chunk_request.length

            if self.debug:
                print(f"Chunk request: offset={offset}, length={length}")

            if offset > len(transaction_data) or offset + length > len(transaction_data):
                raise Exception(
                    f"Invalid chunk request: offset={offset}, length={length}, data_len={len(transaction_data)}"
                )

            chunk = transaction_data[offset : offset + length]

            if self.debug:
                print(f"Sending chunk: {len(chunk)} bytes")

            request = eth.ETHRequest()
            request.data_response_chunk.CopyFrom(eth.ETHSignDataResponseChunkRequest(chunk=chunk))
            response = self._eth_msg_query(request)

        return response

    def _eth_coin(self, chain_id: int) -> "eth.ETHCoin.V":
        """Returns the deprecated `coin` enum value for a given chain_id. Only ETH, Ropsten and Rinkeby are converted, as these were the only supported networks up to v9.10.0. With v9.10.0, the chain ID is passed directly, and the `coin` field is ignored."""
        if self.version < semver.VersionInfo(9, 10, 0):
            return {
                1: eth.ETHCoin.ETH,
                3: eth.ETHCoin.RopstenETH,
                4: eth.ETHCoin.RinkebyETH,
            }[chain_id]
        return eth.ETHCoin.ETH

    def eth_pub(
        self,
        keypath: Sequence[int],
        chain_id: int = 1,
        output_type: "eth.ETHPubRequest.OutputType.V" = eth.ETHPubRequest.ADDRESS,
        display: bool = True,
        contract_address: bytes = b"",
    ) -> str:
        """
        keypath is a list of child derivation numbers.
        e.g. m/44'/60'/0'/0/5 corresponds to [44+HARDENED, 60+HARDENED, 0+HARDENED, 0, 5].
        """
        # pylint: disable=no-member
        request = eth.ETHRequest()
        request.pub.CopyFrom(
            eth.ETHPubRequest(
                coin=self._eth_coin(chain_id),
                chain_id=chain_id,
                keypath=keypath,
                output_type=output_type,
                display=display,
                contract_address=contract_address,
            )
        )
        return self._eth_msg_query(request, expected_response="pub").pub.pub

    def eth_sign(
        self,
        transaction: bytes,
        keypath: Sequence[int],
        address_case: eth.ETHAddressCase.ValueType = eth.ETH_ADDRESS_CASE_MIXED,
        chain_id: int = 1,
    ) -> bytes:
        """
        transaction should be given as a full rlp encoded eth transaction.
        """
        # pylint: disable=no-member

        # Anti-klepto support for ETH transaction signing was added in v9.5.0.
        self._require_atleast(semver.VersionInfo(9, 5, 0))

        is_eip1559 = transaction.startswith(b"\x02")

        def handle_antiklepto(request: eth.ETHRequest) -> bytes:
            host_nonce = os.urandom(32)
            if is_eip1559:
                request.sign_eip1559.host_nonce_commitment.commitment = antiklepto_host_commit(
                    host_nonce
                )
            else:
                request.sign.host_nonce_commitment.commitment = antiklepto_host_commit(host_nonce)

            response = self._eth_msg_query(request)

            # Handle chunk requests if streaming
            while response.WhichOneof("response") == "data_request_chunk":
                response = self._handle_eth_chunking(response, data)

            if response.WhichOneof("response") != "antiklepto_signer_commitment":
                raise Exception(
                    f"Unexpected response: {response.WhichOneof('response')}, expected: antiklepto_signer_commitment"
                )

            signer_commitment = response.antiklepto_signer_commitment.commitment

            request = eth.ETHRequest()
            request.antiklepto_signature.CopyFrom(
                antiklepto.AntiKleptoSignatureRequest(host_nonce=host_nonce)
            )

            signature = self._eth_msg_query(request, expected_response="sign").sign.signature
            antiklepto_verify_recoverable(host_nonce, signer_commitment, signature)

            if self.debug:
                print("Antiklepto nonce verification PASSED")

            return signature

        if is_eip1559:
            self._require_atleast(semver.VersionInfo(9, 16, 0))
            (
                decoded_chain_id,
                nonce,
                priority_fee,
                max_fee,
                gas_limit,
                recipient,
                value,
                data,
                _,
                _,
                _,
            ) = rlp.decode(transaction[1:])
            decoded_chain_id_int = int.from_bytes(decoded_chain_id, byteorder="big")
            if decoded_chain_id_int != chain_id:
                raise Exception(
                    f"chainID argument ({chain_id}) does not match chainID encoded in transaction ({decoded_chain_id_int})"
                )

            require_streaming = len(data) > STREAMING_THRESHOLD
            if require_streaming:
                self._require_atleast(semver.VersionInfo(9, 26, 0))

            request = eth.ETHRequest()
            # pylint: disable=no-member
            request.sign_eip1559.CopyFrom(
                eth.ETHSignEIP1559Request(
                    chain_id=chain_id,
                    keypath=keypath,
                    nonce=nonce,
                    max_priority_fee_per_gas=priority_fee,
                    max_fee_per_gas=max_fee,
                    gas_limit=gas_limit,
                    recipient=recipient,
                    value=value,
                    data=b"" if require_streaming else data,
                    address_case=address_case,
                    data_length=len(data) if require_streaming else 0,
                )
            )
            return handle_antiklepto(request)

        nonce, gas_price, gas_limit, recipient, value, data, _, _, _ = rlp.decode(transaction)

        require_streaming = len(data) > STREAMING_THRESHOLD
        if require_streaming:
            self._require_atleast(semver.VersionInfo(9, 26, 0))

        request = eth.ETHRequest()
        # pylint: disable=no-member
        request.sign.CopyFrom(
            eth.ETHSignRequest(
                coin=self._eth_coin(chain_id),
                chain_id=chain_id,
                keypath=keypath,
                nonce=nonce,
                gas_price=gas_price,
                gas_limit=gas_limit,
                recipient=recipient,
                value=value,
                data=b"" if require_streaming else data,
                address_case=address_case,
                data_length=len(data) if require_streaming else 0,
            )
        )

        return handle_antiklepto(request)

    def eth_sign_msg(self, msg: bytes, keypath: Sequence[int], chain_id: int = 1) -> bytes:
        """
        Signs message, the msg will be prefixed with "\x19Ethereum message\n" + len(msg) in the
        hardware. 27 is added to the recID to denote an uncompressed pubkey.
        """

        # Anti-klepto support for ETH message signing was added in v9.5.0.
        self._require_atleast(semver.VersionInfo(9, 5, 0))

        def format_as_uncompressed(sig: bytes) -> bytes:
            # 27 is the magic constant to add to the recoverable ID to denote an uncompressed
            # pubkey.
            modified_signature = list(sig)
            modified_signature[64] += 27
            return bytes(modified_signature)

        request = eth.ETHRequest()
        # pylint: disable=no-member
        request.sign_msg.CopyFrom(
            eth.ETHSignMessageRequest(
                coin=self._eth_coin(chain_id), chain_id=chain_id, keypath=keypath, msg=msg
            )
        )

        host_nonce = os.urandom(32)

        request.sign_msg.host_nonce_commitment.commitment = antiklepto_host_commit(host_nonce)
        signer_commitment = self._eth_msg_query(
            request, expected_response="antiklepto_signer_commitment"
        ).antiklepto_signer_commitment.commitment

        request = eth.ETHRequest()
        request.antiklepto_signature.CopyFrom(
            antiklepto.AntiKleptoSignatureRequest(host_nonce=host_nonce)
        )

        signature = self._eth_msg_query(request, expected_response="sign").sign.signature
        antiklepto_verify_recoverable(host_nonce, signer_commitment, signature)

        if self.debug:
            print("Antiklepto nonce verification PASSED")

        return format_as_uncompressed(signature)

    def eth_sign_typed_msg(
        self,
        keypath: Sequence[int],
        msg: Dict[str, Any],
        chain_id: int = 1,
        use_antiklepto: bool = True,
    ) -> bytes:
        """
        Sign a EIP-712 typed message.
        Set `use_antiklepto=False` to sign without the anti-klepto protocol.
        """
        # pylint: disable=too-many-statements

        self._require_atleast(semver.VersionInfo(9, 12, 0))
        if not use_antiklepto:
            self._require_atleast(semver.VersionInfo(9, 26, 0))

        def format_as_uncompressed(sig: bytes) -> bytes:
            # 27 is the magic constant to add to the recoverable ID to denote an uncompressed
            # pubkey.
            modified_signature = list(sig)
            modified_signature[64] += 27
            return bytes(modified_signature)

        request = eth.ETHRequest()

        host_nonce = os.urandom(32)

        def to_type(typ: str) -> eth.ETHSignTypedMessageRequest.MemberType:
            # pylint: disable=too-many-return-statements, no-member

            if typ.endswith("]"):
                rest, size = typ[:-1].rsplit("[", 1)
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.ARRAY,
                    size=int(size) if size else 0,
                    array_type=to_type(rest),
                )
            if typ.startswith("bytes"):
                size = typ[len("bytes") :]
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.BYTES,
                    size=int(size) if size else 0,
                )
            if typ.startswith("uint"):
                size = typ[len("uint") :]
                assert size and int(size) % 8 == 0
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.UINT,
                    size=int(size) // 8,
                )
            if typ.startswith("int"):
                size = typ[len("int") :]
                assert size and int(size) % 8 == 0
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.INT,
                    size=int(size) // 8,
                )
            if typ == "bool":
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.BOOL,
                )
            if typ == "address":
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.ADDRESS,
                )
            if typ == "string":
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.STRING,
                )
            if typ in msg["types"]:
                return eth.ETHSignTypedMessageRequest.MemberType(
                    type=eth.ETHSignTypedMessageRequest.DataType.STRUCT,
                    struct_name=typ,
                )
            raise ValueError("Unrecognized type: {}".format(typ))

        def get_value(
            root_object: "eth.ETHTypedMessageValueResponse.RootObject.V", path: Sequence[int]
        ) -> bytes:
            # pylint: disable=too-many-return-statements, too-many-branches, no-member

            if root_object == eth.ETHTypedMessageValueResponse.RootObject.DOMAIN:
                value = msg["domain"]
                typ = to_type("EIP712Domain")
            elif root_object == eth.ETHTypedMessageValueResponse.RootObject.MESSAGE:
                value = msg["message"]
                typ = to_type(msg["primaryType"])
            else:
                raise ValueError("Unknown root object: {}".format(root_object))

            for element in path:
                if typ.type == eth.ETHSignTypedMessageRequest.DataType.STRUCT:
                    struct_member = msg["types"][typ.struct_name][element]
                    value = value[struct_member["name"]]
                    typ = to_type(struct_member["type"])
                elif typ.type == eth.ETHSignTypedMessageRequest.DataType.ARRAY:
                    value = value[element]
                    typ = typ.array_type
                else:
                    raise ValueError("Path element does not point to struct or array")

            if typ.type == eth.ETHSignTypedMessageRequest.DataType.BYTES:
                if isinstance(value, str):
                    if value == "":
                        return b""
                    if value[:2].lower() == "0x":
                        return bytes.fromhex(value[2:])
                assert isinstance(value, bytes)
                return value
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.UINT:
                if isinstance(value, str):
                    if value[:2].lower() == "0x":
                        value = int(value[2:], 16)
                    else:
                        value = int(value)
                assert isinstance(value, int)
                return value.to_bytes(typ.size, "big")
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.INT:
                if isinstance(value, str):
                    value = int(value)
                assert isinstance(value, int)
                return value.to_bytes(typ.size, "big", signed=True)
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.BOOL:
                return bytes([value])
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.ADDRESS:
                assert isinstance(value, str)
                return value.encode("ascii")
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.STRING:
                assert isinstance(value, str)
                return value.encode("ascii")
            if typ.type == eth.ETHSignTypedMessageRequest.DataType.ARRAY:
                return len(value).to_bytes(4, "big")
            raise ValueError("Unexpected value query at path: {}. Type={}".format(path, typ))

        # pylint: disable=no-member
        request.sign_typed_msg.CopyFrom(
            eth.ETHSignTypedMessageRequest(
                chain_id=chain_id,
                keypath=keypath,
                types=[
                    eth.ETHSignTypedMessageRequest.StructType(
                        name=key,
                        members=[
                            eth.ETHSignTypedMessageRequest.Member(
                                name=member["name"],
                                type=to_type(member["type"]),
                            )
                            for member in val
                        ],
                    )
                    for key, val in msg["types"].items()
                ],
                primary_type=msg["primaryType"],
                host_nonce_commitment=(
                    antiklepto.AntiKleptoHostNonceCommitment(
                        commitment=antiklepto_host_commit(host_nonce),
                    )
                    if use_antiklepto
                    else None
                ),
            )
        )

        response = self._eth_msg_query(request)
        while response.WhichOneof("response") == "typed_msg_value":
            value = get_value(response.typed_msg_value.root_object, response.typed_msg_value.path)
            if len(value) > STREAMING_THRESHOLD:
                response = self._eth_msg_query(
                    eth.ETHRequest(
                        typed_msg_value=eth.ETHTypedMessageValueRequest(
                            value=b"",
                            data_length=len(value),
                        ),
                    )
                )
                response = self._handle_eth_chunking(response, value)
            else:
                response = self._eth_msg_query(
                    eth.ETHRequest(
                        typed_msg_value=eth.ETHTypedMessageValueRequest(
                            value=value,
                        ),
                    )
                )

        if use_antiklepto:
            assert response.WhichOneof("response") == "antiklepto_signer_commitment"
            signer_commitment = response.antiklepto_signer_commitment.commitment

            request = eth.ETHRequest()
            request.antiklepto_signature.CopyFrom(
                antiklepto.AntiKleptoSignatureRequest(host_nonce=host_nonce)
            )

            signature = self._eth_msg_query(request, expected_response="sign").sign.signature
            antiklepto_verify_recoverable(host_nonce, signer_commitment, signature)

            if self.debug:
                print("Antiklepto nonce verification PASSED")
        else:
            assert response.WhichOneof("response") == "sign"
            signature = response.sign.signature
            validate_recoverable_ecdsa_signature(signature)

        return format_as_uncompressed(signature)

    def reset(self) -> bool:
        """
        Factory reset the device. Returns True on success.
        """
        request = hww.Request()
        # pylint: disable=no-member
        request.reset.CopyFrom(bitbox02_system.ResetRequest())
        try:
            self._msg_query(request)
        except OSError:
            # In case of reboot we can't read the response.
            return True
        except Bitbox02Exception as err:
            if err.code == ERR_GENERIC:
                return False
            raise
        return True

    def restore_from_mnemonic(self) -> None:
        """
        Restore from mnemonic. Raises a Bitbox02Exception on failure.
        """
        request = hww.Request()
        # pylint: disable=no-member
        request.restore_from_mnemonic.CopyFrom(
            mnemonic.RestoreFromMnemonicRequest(
                timestamp=int(time.time()), timezone_offset=time.localtime().tm_gmtoff
            )
        )
        self._msg_query(request)

    def _cardano_msg_query(
        self, cardano_request: cardano.CardanoRequest, expected_response: Optional[str] = None
    ) -> cardano.CardanoResponse:
        """
        Same as _msg_query, but one nesting deeper for cardano messages.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.cardano.CopyFrom(cardano_request)
        cardano_response = self._msg_query(request, expected_response="cardano").cardano
        if (
            expected_response is not None
            and cardano_response.WhichOneof("response") != expected_response
        ):
            raise Exception(
                "Unexpected response: {}, expected: {}".format(
                    cardano_response.WhichOneof("response"), expected_response
                )
            )
        return cardano_response

    def cardano_xpubs(self, keypaths: Sequence[Sequence[int]]) -> Sequence[bytes]:
        request = cardano.CardanoRequest(
            xpubs=cardano.CardanoXpubsRequest(
                keypaths=[common.Keypath(keypath=keypath) for keypath in keypaths]
            )
        )
        return self._cardano_msg_query(request, expected_response="xpubs").xpubs.xpubs

    def cardano_address(self, address: cardano.CardanoAddressRequest) -> str:
        # pylint: disable=no-member

        request = cardano.CardanoRequest(address=address)
        return self._cardano_msg_query(request, expected_response="pub").pub.pub

    def cardano_sign_transaction(
        self, transaction: cardano.CardanoSignTransactionRequest
    ) -> cardano.CardanoSignTransactionResponse:
        if transaction.tag_cbor_sets:
            self._require_atleast(semver.VersionInfo(9, 22, 0))
        request = cardano.CardanoRequest(sign_transaction=transaction)
        return self._cardano_msg_query(
            request, expected_response="sign_transaction"
        ).sign_transaction

    def _bluetooth_msg_query(
        self, bluetooth_request: bluetooth.BluetoothRequest, expected_response: Optional[str] = None
    ) -> bluetooth.BluetoothResponse:
        """
        Same as _msg_query, but one nesting deeper for bluetooth messages.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.bluetooth.CopyFrom(bluetooth_request)
        bluetooth_response = self._msg_query(request, expected_response="bluetooth").bluetooth
        if (
            expected_response is not None
            and bluetooth_response.WhichOneof("response") != expected_response
        ):
            raise Exception(
                "Unexpected response: {}, expected: {}".format(
                    bluetooth_response.WhichOneof("response"), expected_response
                )
            )
        return bluetooth_response

    def bluetooth_upgrade(self, firmware: bytes) -> None:
        """
        Install the given Bluetooth firmware.
        """
        # pylint: disable=no-member
        request = bluetooth.BluetoothRequest()
        request.upgrade_init.CopyFrom(
            bluetooth.BluetoothUpgradeInitRequest(firmware_length=len(firmware))
        )

        response = self._bluetooth_msg_query(request)
        while True:
            response_type = response.WhichOneof("response")
            if response_type == "request_chunk":
                chunk_response = response.request_chunk
                request = bluetooth.BluetoothRequest()
                request.chunk.CopyFrom(
                    bluetooth.BluetoothChunkRequest(
                        data=firmware[
                            chunk_response.offset : chunk_response.offset + chunk_response.length
                        ]
                    ),
                )
                response = self._bluetooth_msg_query(request)
            elif response_type == "success":
                break
            else:
                raise Exception(f"Unexpected response: f{response_type}")

    def bluetooth_toggle_enabled(self) -> None:
        """
        Enable/disable Bluetooth in non-volatile storage
        """
        # pylint: disable=no-member
        request = bluetooth.BluetoothRequest()
        request.toggle_enabled.CopyFrom(bluetooth.BluetoothToggleEnabledRequest())

        self._bluetooth_msg_query(request, expected_response="success")

    def bitboxsync_msg_query(
        self,
        bitboxsync_request: bitboxsync.BitBoxSyncRequest,
        expected_response: Optional[str] = None,
    ) -> bitboxsync.BitBoxSyncResponse:
        """
        Same as _msg_query, but one nesting deeper for BitBoxSync messages.
        """
        # pylint: disable=no-member
        request = hww.Request()
        request.bitbox_sync.CopyFrom(bitboxsync_request)
        bitboxsync_response = self._msg_query(request, expected_response="bitbox_sync").bitbox_sync
        if (
            expected_response is not None
            and bitboxsync_response.WhichOneof("response") != expected_response
        ):
            raise Exception(
                "Unexpected response: {}, expected: {}".format(
                    bitboxsync_response.WhichOneof("response"), expected_response
                )
            )
        return bitboxsync_response

    def bitboxsync_identity(self) -> BitBoxSyncIdentity:
        """Return the device's BitBoxSync identity public keys."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.identity.CopyFrom(bitboxsync.BitBoxSyncIdentityRequest())
        identity = self.bitboxsync_msg_query(request, expected_response="identity").identity
        return {
            "auth_public_key": identity.auth_public_key,
            "wrap_public_key": identity.wrap_public_key,
        }

    def bitboxsync_sign_login_intent(self, challenge: bytes) -> bytes:
        """Sign a BitBoxSync login intent challenge."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.sign_login_intent.CopyFrom(
            bitboxsync.BitBoxSyncSignLoginIntentRequest(challenge=challenge)
        )
        return self.bitboxsync_msg_query(request, expected_response="signature").signature.signature

    def bitboxsync_sign_refresh_intent(self, challenge: bytes) -> bytes:
        """Sign a BitBoxSync refresh intent challenge."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.sign_refresh_intent.CopyFrom(
            bitboxsync.BitBoxSyncSignRefreshIntentRequest(challenge=challenge)
        )
        return self.bitboxsync_msg_query(request, expected_response="signature").signature.signature

    def bitboxsync_sign_revoke_all_tokens_intent(self, challenge: bytes) -> bytes:
        """Sign a BitBoxSync revoke-all-tokens intent challenge."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.sign_revoke_all_tokens_intent.CopyFrom(
            bitboxsync.BitBoxSyncSignRevokeAllTokensIntentRequest(challenge=challenge)
        )
        return self.bitboxsync_msg_query(request, expected_response="signature").signature.signature

    def bitboxsync_sign_create_namespace_invite_intent(
        self,
        challenge: bytes,
        namespace_id: bytes,
        invite_id: bytes,
        invite_server_secret_hash: bytes,
        expires_at: int,
        max_accepted: int,
    ) -> bytes:
        """Sign a BitBoxSync create-namespace-invite intent."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.sign_create_namespace_invite_intent.CopyFrom(
            bitboxsync.BitBoxSyncSignCreateNamespaceInviteIntentRequest(
                challenge=challenge,
                namespace_id=namespace_id,
                invite_id=invite_id,
                invite_server_secret_hash=invite_server_secret_hash,
                expires_at=expires_at,
                max_accepted=max_accepted,
            )
        )
        return self.bitboxsync_msg_query(request, expected_response="signature").signature.signature

    def bitboxsync_sign_join_request_intent(
        self,
        namespace_id: bytes,
        invite_id: bytes,
        server_origin: str,
        expires_at: int,
    ) -> bytes:
        """Sign a BitBoxSync join-request intent."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.sign_join_request_intent.CopyFrom(
            bitboxsync.BitBoxSyncSignJoinRequestIntentRequest(
                namespace_id=namespace_id,
                invite_id=invite_id,
                server_origin=server_origin,
                expires_at=expires_at,
            )
        )
        return self.bitboxsync_msg_query(request, expected_response="signature").signature.signature

    def bitboxsync_unwrap_namespace_dek(self, namespace_id: bytes, wrapped_dek: bytes) -> bytes:
        """Unwrap a BitBoxSync namespace data encryption key."""
        # pylint: disable=no-member
        request = bitboxsync.BitBoxSyncRequest()
        request.unwrap_namespace_dek.CopyFrom(
            bitboxsync.BitBoxSyncUnwrapNamespaceDEKRequest(
                namespace_id=namespace_id,
                wrapped_dek=wrapped_dek,
            )
        )
        return self.bitboxsync_msg_query(
            request, expected_response="unwrap_namespace_dek"
        ).unwrap_namespace_dek.namespace_dek
