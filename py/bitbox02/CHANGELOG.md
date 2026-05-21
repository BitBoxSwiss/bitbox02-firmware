# Changelog

## Unreleased
- Bitcoin: `btc_sign_msg()` signs messages with taproot (P2TR) keys, as BIP-322 simple signatures
- Bitcoin: add `bip322_message` to `btc_sign()` to sign BIP-322 messages and proofs of funds

## 8.0.0
- Bitcoin: require exactly one signature per input and return signatures in input order
- Breaking: `Bootloader.versions()` returns a `VersionInfo` dictionary instead of a tuple,
  with `firmware_version`, `signing_pubkeys_version` and `stage0_version` fields.
  `stage0_version` is `None` if the bootloader does not report it (before v1.2.4).
- `device_info()`: add the installed stage0 version, or `None` if absent
- Bitcoin: fix signing Taproot wallet policies and avoid requiring previous transactions
  when all inputs are Taproot
- Validate ECDSA signatures and recovery IDs in Anti-Klepto and direct signing flows
- Require firmware v9.4.0 or newer for BTC transaction signing and v9.5.0 or newer for
  BTC/ETH message and ETH transaction signing
- `device_info()`: add the installed bootloader version to the returned device info
- Add `btc_xpubs()` to fetch multiple xpubs at once
- Bitcoin: add support for OP_RETURN outputs
- Add `change_password()`
- Backups: return non-naive timestamps with UTC timezone
- Disabling anti-klepto for EIP-712 typed message signing requires firmware version v9.26.0 or newer
- Add support for BitBoxSync (subject to change)

# 7.0.0
- get_info: add optional device initialized boolean to returned tuple
- eth_sign: add address_case field, which should be initialized by the client
- SD card: Remove API to prompt removal of the microSD card from the device
- Add support for regtest (supported from firmware version v9.21.0)
- btc_sign: allow identifying outputs belonging to different accounts of the same keystore
- Detect BitBox02 Nova
- Add Bluetooth info to the device info response

# 6.3.0
- Allow infering product and version via API call instead of via USB descriptor
- Accept EIP1559 transactions in `eth_sign()` - requires BitBox02 firmware v9.16.0
- Add `bip85_bip39()` and `bip85_ln()`

## 6.2.0
- btc_sign: allow displaying BTC values in the 'sat' unit
- require hidapi 0.14.0 to fix a bug on macOS 13.3 which lists two BitBox02s instead of one

## 6.1.1
- Update protobuf dependency to >= 3.20, for better compatibility

## 6.1.0
- Add `eth_sign_typed_msg()`
- Update protobuf dependency to >= 3.21
- Regenerate protobuf files with protoc v3.21.2

## 6.0.0
- Offset the recoverable ID by 27 in the signature returned by `eth_sign_msg()`.
- Rename `BTCOutputExternal.hash` to `BTCOutputExternal.payload`.
- Support P2TR (taproot) receive addresses and transaction inputs
- `eth_pub()`, `eth_sign()` and `eth_sign_msg()` now take the network chain ID instead of a ETHCoin enum value for network identification
