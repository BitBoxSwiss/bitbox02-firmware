// SPDX-License-Identifier: Apache-2.0

use super::Error;
use crate::hal::ui::ConfirmParams;
use crate::pb;

use alloc::vec::Vec;
#[cfg(feature = "app-ethereum")]
use num_bigint::BigUint;

use pb::btc_payment_request_request::{Memo, memo};

use crate::hal::Ui;
use crate::i18n::I18n as _;
use crate::secp256k1::SECP256K1;
use crate::workflow::verify_message;

use hex_lit::hex;
use sha2::{Digest, Sha256};

use bitcoin::consensus::encode::{VarInt, serialize};
use bitcoin::secp256k1;

// Arbitrary limit on number of memos that a payment request can show to the user.
const MAX_MEMOS_NUM: usize = 3;
// Coin purchase amounts are externally supplied display strings. Keep them within the documented
// UI text limit so every supported device can show them in full.
const MAX_COIN_PURCHASE_AMOUNT_LEN: usize = 200;

// Only providers whose source transactions are verified by the firmware may be trusted.
const ALLOWED_SWAPKIT_RECIPIENT_NAMES: &[&str] = &["SWAPKIT (NEAR)"];

struct Identity {
    name: &'static str,
    public_key: &'static [u8],
    requires_refund: bool,
}

const IDENTITIES: &[Identity] = &[
    Identity {
        name: "POCKET",
        public_key: &hex!("022902b4ede482a907ce16a1c634145e728f1de4f249043a8be47df27db9320c2c"),
        requires_refund: false,
    },
    Identity {
        name: "SWAPKIT",
        public_key: &hex!("02442ae21ca5da50d367a4b8bbd64ae71377ae2b4c1ceef8f8ebe43280aa158f17"),
        requires_refund: true,
    },
    #[cfg(any(feature = "testing", feature = "c-unit-testing", feature = "simulator"))]
    Identity {
        name: "Test Merchant",
        // private_key: b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        public_key: &hex!("02e5a018b3a2e155316109d9cdc5eab739759c0e07e0c00bf9fccb8237fe4d7f02"),
        requires_refund: false,
    },
    #[cfg(any(feature = "testing", feature = "c-unit-testing", feature = "simulator"))]
    Identity {
        name: "Test Swap",
        public_key: &hex!("02e5a018b3a2e155316109d9cdc5eab739759c0e07e0c00bf9fccb8237fe4d7f02"),
        requires_refund: true,
    },
];

/// Looks up the signing identity for a payment request recipient name.
///
/// SwapKit provider names must be explicitly allowed. The recipient name is
/// covered by the payment request signature, so the host cannot change it.
fn find_identity(name: &str) -> Option<&Identity> {
    if ALLOWED_SWAPKIT_RECIPIENT_NAMES.contains(&name) {
        return IDENTITIES
            .iter()
            .find(|identity| identity.name == "SWAPKIT");
    }
    IDENTITIES
        .iter()
        .find(|identity| identity.name == name && identity.name != "SWAPKIT")
}

pub(super) fn contains_coin_purchase_memo(payment_request: &pb::BtcPaymentRequestRequest) -> bool {
    payment_request.memos.iter().any(|memo| {
        matches!(
            memo,
            Memo {
                memo: Some(memo::Memo::CoinPurchaseMemo(_)),
            }
        )
    })
}

/// Parses a human-readable coin purchase amount of the form
/// "<positive-number> <unit>", where the number may be an integer or decimal,
/// and returns the amount/unit parts.
fn parse_coin_purchase_amount(amount: &str) -> Result<(&str, &str), Error> {
    if amount.len() > MAX_COIN_PURCHASE_AMOUNT_LEN {
        return Err(Error::InvalidInput);
    }
    let mut parts = amount.split_ascii_whitespace();
    let destination_amount = parts.next().ok_or(Error::InvalidInput)?;
    let destination_unit = parts.next().ok_or(Error::InvalidInput)?;
    if parts.next().is_some() {
        return Err(Error::InvalidInput);
    }
    if amount.len() != destination_amount.len() + 1 + destination_unit.len()
        || amount.as_bytes()[destination_amount.len()] != b' '
    {
        return Err(Error::InvalidInput);
    }

    let mut decimal_parts = destination_amount.split('.');
    let integer = match decimal_parts.next() {
        Some(integer) if !integer.is_empty() => integer,
        _ => return Err(Error::InvalidInput),
    };
    if !integer.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidInput);
    }

    let fractional = match decimal_parts.next() {
        Some(fractional) => {
            if fractional.is_empty() || !fractional.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::InvalidInput);
            }
            fractional
        }
        None => "",
    };
    if decimal_parts.next().is_some() {
        return Err(Error::InvalidInput);
    }
    if integer.bytes().chain(fractional.bytes()).all(|b| b == b'0') {
        return Err(Error::InvalidInput);
    }
    if !destination_unit.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::InvalidInput);
    }

    Ok((destination_amount, destination_unit))
}

/// Prompt the user to verify the payment request UI flow.
/// The caller is responsible for formatting `payment_request.total_amount`
/// into the final display string for the sent amount, e.g. `"0.1 BTC"`.
pub async fn user_verify(
    hal: &mut impl crate::hal::Hal,
    payment_request: &pb::BtcPaymentRequestRequest,
    displayed_source_amount: &str,
) -> Result<(), Error> {
    if find_identity(&payment_request.recipient_name).is_none()
        || !util::ascii::is_printable_ascii(
            &payment_request.recipient_name,
            util::ascii::Charset::All,
        )
    {
        return Err(Error::InvalidInput);
    }
    hal.ui()
        .verify_recipient(&payment_request.recipient_name, displayed_source_amount)
        .await?;
    for memo in payment_request.memos.iter() {
        match memo {
            Memo {
                memo: Some(memo::Memo::TextMemo(text_memo)),
            } => {
                let has_all_glyphs = {
                    let ui = hal.ui();
                    text_memo.note.chars().all(|c| c == '\n' || ui.has_glyph(c))
                };
                if !has_all_glyphs {
                    return Err(Error::InvalidInput);
                }
                let body =
                    crate::tr_format!(hal, "Memo from: {}", &[&payment_request.recipient_name]);
                hal.ui()
                    .confirm(&ConfirmParams {
                        id: bitbox_hal::screen_id!(
                            "memo_from",
                            value = payment_request.recipient_name
                        ),
                        title: "",
                        body: &body,
                        scrollable: true,
                        accept_is_nextarrow: true,
                        ..Default::default()
                    })
                    .await?;
                let title = crate::tr!(hal, "Memo");
                let accept = crate::tr!(hal, "Memo");
                verify_message::verify_with_id(
                    hal,
                    bitbox_hal::screen_id!("memo"),
                    &title,
                    &accept,
                    text_memo.note.as_bytes(),
                    false,
                )
                .await?;
            }
            Memo {
                memo: Some(memo::Memo::CoinPurchaseMemo(coin_purchase_memo)),
            } => {
                parse_coin_purchase_amount(&coin_purchase_memo.amount)?;
                let title = crate::tr!(hal, "Swap");
                hal.ui()
                    .confirm_swap(&title, displayed_source_amount, &coin_purchase_memo.amount)
                    .await?;
            }
            Memo {
                memo: Some(memo::Memo::RefundMemo(_)),
            } => {}
            _ => return Err(Error::InvalidInput),
        }
    }
    Ok(())
}

#[derive(Debug)]
pub enum ValidationError {
    UnknownRecipient,
    InvalidSignature,
    AddressMismatch,
    #[cfg(not(feature = "app-ethereum"))]
    Disabled,
    Other,
}

fn hash_data_lenprefixed<U: digest::Update>(hasher: &mut U, data: &[u8]) {
    hasher.update(&serialize(&VarInt(data.len() as u64)));
    hasher.update(data);
}

// Compute payment request sighash.  See
// https://github.com/satoshilabs/slips/blob/master/slip-0024.md#signature-generation For now, only
// one output for a payment request is supported - for multiple output support, the data must be
// streamed into the hasher.
fn compute_sighash(
    source_coin_type: u32,
    payment_request: &pb::BtcPaymentRequestRequest,
    output_value: &[u8],
    output_address: &str,
) -> Result<Vec<u8>, ValidationError> {
    let mut sighash = Sha256::new();
    // versionMagic
    sighash.update(b"SL\x00\x24");
    // nonce
    hash_data_lenprefixed(&mut sighash, &payment_request.nonce);
    // recipientName
    hash_data_lenprefixed(&mut sighash, payment_request.recipient_name.as_bytes());
    // memos
    sighash.update(serialize(&VarInt(payment_request.memos.len() as u64)));
    for memo in payment_request.memos.iter() {
        match memo {
            Memo {
                memo: Some(memo::Memo::TextMemo(text_memo)),
            } => {
                sighash.update(1u32.to_le_bytes());
                hash_data_lenprefixed(&mut sighash, text_memo.note.as_bytes());
            }
            Memo {
                memo: Some(memo::Memo::RefundMemo(refund_memo)),
            } => {
                sighash.update(2u32.to_le_bytes());
                hash_data_lenprefixed(&mut sighash, refund_memo.address.as_bytes());
            }
            #[cfg(feature = "app-ethereum")]
            Memo {
                memo: Some(memo::Memo::CoinPurchaseMemo(coin_purchase_memo)),
            } => {
                // Only hash SLIP-24 fields. address_derivation is BitBox-specific and not
                // part of the signed payload.
                sighash.update(3u32.to_le_bytes()); // CoinPurchaseMemo type, not Protobuf field.
                sighash.update(coin_purchase_memo.coin_type.to_le_bytes());
                hash_data_lenprefixed(&mut sighash, coin_purchase_memo.amount.as_bytes());
                hash_data_lenprefixed(&mut sighash, coin_purchase_memo.address.as_bytes());
            }
            _ => return Err(ValidationError::Other),
        }
    }
    // coinType
    sighash.update(source_coin_type.to_le_bytes());
    // outputsHash (only one output for now).
    sighash.update({
        let mut output_hasher = Sha256::new();
        output_hasher.update(output_value);
        hash_data_lenprefixed(&mut output_hasher, output_address.as_bytes());
        output_hasher.finalize()
    });
    Ok(sighash.finalize().to_vec())
}

#[cfg(any(test, feature = "testing"))]
#[allow(dead_code)]
pub fn tst_sign_payment_request_btc(
    coin: pb::BtcCoin,
    payment_request: &mut pb::BtcPaymentRequestRequest,
    total_value: u64,
    output_address: &str,
) {
    let total_value_bytes = total_value.to_le_bytes();
    tst_sign_payment_request(
        super::bitcoin::params::get(coin).slip44(),
        payment_request,
        &total_value_bytes,
        output_address,
    );
}

#[cfg(any(test, feature = "testing"))]
#[allow(dead_code)]
pub fn tst_sign_payment_request_eth(
    source_coin_type: u32,
    payment_request: &mut pb::BtcPaymentRequestRequest,
    total_value_le_bytes: &[u8; 32],
    output_address: &str,
) {
    tst_sign_payment_request(
        source_coin_type,
        payment_request,
        total_value_le_bytes,
        output_address,
    );
}

#[cfg(any(test, feature = "testing"))]
#[allow(dead_code)]
fn tst_sign_payment_request(
    source_coin_type: u32,
    payment_request: &mut pb::BtcPaymentRequestRequest,
    output_value: &[u8],
    output_address: &str,
) {
    let sighash = compute_sighash(
        source_coin_type,
        payment_request,
        output_value,
        output_address,
    )
    .unwrap();

    let privkey = secp256k1::SecretKey::from_slice(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let msg = secp256k1::Message::from_digest_slice(&sighash).unwrap();
    let sig = SECP256K1.sign_ecdsa(&msg, &privkey);
    payment_request.signature = sig.serialize_compact().to_vec();
}

fn ecdsa_verify(sig64: &[u8], msg32: &[u8], pubkey33: &[u8]) -> Result<(), ValidationError> {
    let pubkey = secp256k1::PublicKey::from_slice(pubkey33)
        .map_err(|_| ValidationError::InvalidSignature)?;
    let msg = secp256k1::Message::from_digest_slice(msg32).unwrap();
    let sig = secp256k1::ecdsa::Signature::from_compact(sig64)
        .map_err(|_| ValidationError::InvalidSignature)?;
    SECP256K1
        .verify_ecdsa(&msg, &sig, &pubkey)
        .map_err(|_| ValidationError::InvalidSignature)
}

/// Validate a BTC payment request against the parsed BTC output total.
pub async fn validate_btc(
    hal: &mut impl crate::hal::Hal,
    coin_params: &super::bitcoin::params::Params,
    source_account: Option<u32>,
    payment_request: &pb::BtcPaymentRequestRequest,
    total_value: u64,
    output_address: &str,
) -> Result<(), ValidationError> {
    let total_value_bytes = total_value.to_le_bytes();
    if total_value_bytes.as_slice() != payment_request.total_amount.to_le_bytes().as_slice() {
        return Err(ValidationError::Other);
    }
    validate_common(
        hal,
        coin_params.slip44(),
        payment_request,
        &total_value_bytes,
        output_address,
    )
    .await?;
    for refund in refund_memos(payment_request) {
        let Some(memo::refund_memo::AddressDerivation::Btc(derivation)) =
            &refund.address_derivation
        else {
            return Err(ValidationError::Other);
        };
        let script_config = derivation
            .script_config
            .as_ref()
            .ok_or(ValidationError::Other)?;
        let source_account = source_account.ok_or(ValidationError::Other)?;
        if script_config.keypath.get(2) != Some(&source_account) {
            return Err(ValidationError::Other);
        }
        let simple_type = match script_config.script_config.as_ref() {
            Some(pb::BtcScriptConfig {
                config: Some(pb::btc_script_config::Config::SimpleType(simple_type)),
            }) => pb::btc_script_config::SimpleType::try_from(*simple_type)
                .map_err(|_| ValidationError::Other)?,
            _ => return Err(ValidationError::Other),
        };
        let derived_address = super::bitcoin::derive_address_simple(
            hal,
            coin_params.coin,
            simple_type,
            &script_config.keypath,
            crate::keystore::Compute::Once,
        )
        .await
        .map_err(|_| ValidationError::Other)?;
        if derived_address != refund.address {
            return Err(ValidationError::AddressMismatch);
        }
    }
    Ok(())
}

/// Validate an ETH/EVM payment request against the parsed source-side transaction.
#[cfg(feature = "app-ethereum")]
pub async fn validate_eth(
    hal: &mut impl crate::hal::Hal,
    coin_params: &super::ethereum::params::Params,
    source_keypath: &[u32],
    payment_request: &pb::BtcPaymentRequestRequest,
    output_value: &BigUint,
    output_address: &str,
) -> Result<(), ValidationError> {
    let output_value_padded = serialize_eth_output_value(output_value)?;
    validate_common(
        hal,
        coin_params.slip44(),
        payment_request,
        &output_value_padded,
        output_address,
    )
    .await?;
    for refund in refund_memos(payment_request) {
        let Some(memo::refund_memo::AddressDerivation::Eth(derivation)) =
            &refund.address_derivation
        else {
            return Err(ValidationError::Other);
        };
        if !super::ethereum::keypath::is_valid_keypath_coin(
            &derivation.keypath,
            coin_params.slip44(),
        ) || derivation.keypath != source_keypath
        {
            return Err(ValidationError::Other);
        }
        let derived_address = super::ethereum::derive_address(
            hal,
            &derivation.keypath,
            crate::keystore::Compute::Once,
        )
        .await
        .map_err(|_| ValidationError::Other)?;
        if derived_address != refund.address {
            return Err(ValidationError::AddressMismatch);
        }
    }
    Ok(())
}

fn refund_memos(
    payment_request: &pb::BtcPaymentRequestRequest,
) -> impl Iterator<Item = &memo::RefundMemo> {
    payment_request
        .memos
        .iter()
        .filter_map(|memo| match &memo.memo {
            Some(memo::Memo::RefundMemo(refund)) => Some(refund),
            _ => None,
        })
}

#[cfg(feature = "app-ethereum")]
pub fn serialize_eth_output_value(output_value: &BigUint) -> Result<[u8; 32], ValidationError> {
    let output_value = output_value.to_bytes_le();
    if output_value.len() > 32 {
        return Err(ValidationError::Other);
    }
    let mut output_value_padded = [0u8; 32];
    output_value_padded[..output_value.len()].copy_from_slice(&output_value);
    Ok(output_value_padded)
}

/// Validate that the parsed source-side transaction matches the signed payment request.
///
/// The caller provides the normalized source-side facts that are actually being
/// signed: the SLIP-44 source coin type, the canonical source amount bytes, and
/// the deposit/vault address.
///
/// Destination ownership checks for `CoinPurchaseMemo.address` still happen
/// here, because they are derived from the memo's keypath metadata rather than
/// from the source transaction itself.
async fn validate_common(
    #[cfg_attr(not(feature = "app-ethereum"), allow(unused_variables))] hal: &mut impl crate::hal::Hal,
    source_coin_type: u32,
    payment_request: &pb::BtcPaymentRequestRequest,
    output_value: &[u8],
    output_address: &str,
) -> Result<(), ValidationError> {
    let identity =
        find_identity(&payment_request.recipient_name).ok_or(ValidationError::UnknownRecipient)?;
    if !payment_request.nonce.is_empty() {
        // No support for nonces yet.
        return Err(ValidationError::Other);
    }
    if payment_request.memos.len() > MAX_MEMOS_NUM {
        return Err(ValidationError::Other);
    }
    let num_refunds = refund_memos(payment_request).count();
    let num_purchases = payment_request
        .memos
        .iter()
        .filter(|memo| matches!(&memo.memo, Some(memo::Memo::CoinPurchaseMemo(_))))
        .count();
    if num_refunds > 1
        || num_purchases > 1
        || (identity.requires_refund && (num_refunds != 1 || num_purchases != 1))
        || (num_purchases == 1 && payment_request.memos.len() != 1 + num_refunds)
    {
        return Err(ValidationError::Other);
    }
    for memo in payment_request.memos.iter() {
        if let Memo {
            memo: Some(memo::Memo::CoinPurchaseMemo(coin_purchase_memo)),
        } = memo
        {
            match &coin_purchase_memo.address_derivation {
                Some(memo::coin_purchase_memo::AddressDerivation::Eth(_eth)) => {
                    #[cfg(feature = "app-ethereum")]
                    {
                        if !super::ethereum::params::is_valid_payment_request_coin_type(
                            coin_purchase_memo.coin_type,
                        ) {
                            return Err(ValidationError::Other);
                        }
                        if !super::ethereum::keypath::is_valid_keypath_coin(
                            &_eth.keypath,
                            coin_purchase_memo.coin_type,
                        ) {
                            return Err(ValidationError::Other);
                        }
                        let derived_address = super::ethereum::derive_address(
                            hal,
                            &_eth.keypath,
                            crate::keystore::Compute::Once,
                        )
                        .await
                        .map_err(|_| ValidationError::Other)?;
                        if derived_address != coin_purchase_memo.address {
                            return Err(ValidationError::AddressMismatch);
                        }
                    }
                    #[cfg(not(feature = "app-ethereum"))]
                    return Err(ValidationError::Disabled);
                }
                Some(memo::coin_purchase_memo::AddressDerivation::Btc(_btc)) => {
                    #[cfg(feature = "app-litecoin")]
                    {
                        let (_, destination_unit) =
                            parse_coin_purchase_amount(&coin_purchase_memo.amount)
                                .map_err(|_| ValidationError::Other)?;

                        let destination_coin =
                            match (coin_purchase_memo.coin_type, destination_unit) {
                                (0, "BTC") => pb::BtcCoin::Btc,
                                (2, "LTC") => pb::BtcCoin::Ltc,
                                _ => return Err(ValidationError::Other),
                            };

                        let script_config =
                            _btc.script_config.as_ref().ok_or(ValidationError::Other)?;

                        let simple_type = match script_config.script_config.as_ref() {
                            Some(pb::BtcScriptConfig {
                                config: Some(pb::btc_script_config::Config::SimpleType(simple_type)),
                            }) => pb::btc_script_config::SimpleType::try_from(*simple_type)
                                .map_err(|_| ValidationError::Other)?,
                            _ => return Err(ValidationError::Other),
                        };

                        let derived_address = super::bitcoin::derive_address_simple(
                            hal,
                            destination_coin,
                            simple_type,
                            &script_config.keypath,
                            crate::keystore::Compute::Once,
                        )
                        .await
                        .map_err(|_| ValidationError::Other)?;

                        if derived_address != coin_purchase_memo.address {
                            return Err(ValidationError::AddressMismatch);
                        }
                    }
                    #[cfg(not(feature = "app-litecoin"))]
                    return Err(ValidationError::Disabled);
                }
                None => return Err(ValidationError::Other),
            }
        }
    }
    let sighash = compute_sighash(
        source_coin_type,
        payment_request,
        output_value,
        output_address,
    )?;
    ecdsa_verify(&payment_request.signature, &sighash, identity.public_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;
    use crate::hww::api::bitcoin::params;
    #[cfg(feature = "app-ethereum")]
    use crate::hww::api::ethereum;
    #[cfg(feature = "app-ethereum")]
    use crate::hww::api::ethereum::params as eth_params;

    fn make_text_memo(note: &str) -> Memo {
        Memo {
            memo: Some(memo::Memo::TextMemo(memo::TextMemo { note: note.into() })),
        }
    }

    #[cfg(feature = "app-ethereum")]
    fn make_coin_purchase_memo(
        coin_type: u32,
        amount: &str,
        address: &str,
        address_derivation: Option<memo::coin_purchase_memo::AddressDerivation>,
    ) -> Memo {
        Memo {
            memo: Some(memo::Memo::CoinPurchaseMemo(memo::CoinPurchaseMemo {
                coin_type,
                amount: amount.into(),
                address: address.into(),
                address_derivation,
            })),
        }
    }

    #[cfg(feature = "app-litecoin")]
    fn dummy_eth_address_derivation(valid: bool) -> memo::coin_purchase_memo::AddressDerivation {
        let coin_type = if valid { 60 } else { 0 };
        memo::coin_purchase_memo::AddressDerivation::Eth(
            memo::coin_purchase_memo::EthAddressDerivation {
                keypath: vec![
                    44 + util::bip32::HARDENED,
                    coin_type + util::bip32::HARDENED,
                    0 + util::bip32::HARDENED,
                    0,
                    0,
                ],
            },
        )
    }

    #[cfg(feature = "app-ethereum")]
    fn dummy_btc_address_derivation(
        simple_type: pb::btc_script_config::SimpleType,
        keypath: &[u32],
    ) -> memo::coin_purchase_memo::AddressDerivation {
        memo::coin_purchase_memo::AddressDerivation::Btc(
            memo::coin_purchase_memo::BtcAddressDerivation {
                script_config: Some(pb::BtcScriptConfigWithKeypath {
                    script_config: Some(pb::BtcScriptConfig {
                        config: Some(pb::btc_script_config::Config::SimpleType(simple_type as _)),
                    }),
                    keypath: keypath.to_vec(),
                }),
            },
        )
    }

    #[test]
    fn test_find_identity() {
        // Other known recipients retain their own identity and refund policy.
        for (name, requires_refund) in [
            ("POCKET", false),
            ("Test Merchant", false),
            ("Test Swap", true),
        ] {
            let identity = find_identity(name).unwrap();
            assert_eq!(identity.name, name);
            assert_eq!(identity.requires_refund, requires_refund);
        }

        // Only explicitly approved SwapKit providers use the SwapKit signing key.
        let identity = find_identity("SWAPKIT (NEAR)").unwrap();
        assert_eq!(identity.name, "SWAPKIT");
        assert!(identity.requires_refund);
        assert_eq!(
            identity.public_key,
            hex!("02442ae21ca5da50d367a4b8bbd64ae71377ae2b4c1ceef8f8ebe43280aa158f17")
        );

        // Unsupported SwapKit providers must not resolve to a signing identity.
        for name in [
            "SWAPKIT (FLASHNET)",
            "SWAPKIT (THORCHAIN_STREAMING)",
            "SWAPKIT (MAYA)",
        ] {
            assert!(find_identity(name).is_none(), "{name}");
        }

        // Bare, altered, and unknown names must not resolve to an identity.
        for name in [
            "SWAPKIT",
            "SWAPKIT (NEAR) extra",
            "swapkit (NEAR)",
            "SwapKit (NEAR)",
            "Provider",
        ] {
            assert!(find_identity(name).is_none(), "{name}");
        }
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    fn make_swap_request(refund: memo::RefundMemo) -> pb::BtcPaymentRequestRequest {
        pb::BtcPaymentRequestRequest {
            recipient_name: "Test Swap".into(),
            memos: vec![
                make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0x773A77b9D32589be03f9132AF759e294f7851be9",
                    Some(dummy_eth_address_derivation(true)),
                ),
                Memo {
                    memo: Some(memo::Memo::RefundMemo(refund)),
                },
            ],
            nonce: vec![],
            total_amount: 100000,
            signature: vec![],
        }
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    fn make_eth_refund() -> memo::RefundMemo {
        memo::RefundMemo {
            address: "0x773A77b9D32589be03f9132AF759e294f7851be9".into(),
            address_derivation: Some(memo::refund_memo::AddressDerivation::Eth(
                memo::coin_purchase_memo::EthAddressDerivation {
                    keypath: vec![
                        44 + util::bip32::HARDENED,
                        60 + util::bip32::HARDENED,
                        util::bip32::HARDENED,
                        0,
                        0,
                    ],
                },
            )),
        }
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    #[test]
    fn test_sighash_refund() {
        let mut request = make_swap_request(memo::RefundMemo {
            address: "bc1qaff6ey7a8nztdl8ufluu5eagpwy6sntmaf53pf".into(),
            address_derivation: None,
        });
        let output_address = "bc1qkkweqa5vk942jgevs0x0h8hsmqgfr08n6l7tu9";
        let value = 100000u64.to_le_bytes();
        assert_eq!(
            compute_sighash(0, &request, &value, output_address).unwrap(),
            hex!("eda7a0a2a0f1e24227e58add144371008744d6fbc14aca0a415f0b1281e10863")
        );
        request.memos.swap(0, 1);
        assert_eq!(
            compute_sighash(0, &request, &value, output_address).unwrap(),
            hex!("f71781f2f7ac2a2557ea1b84f93c50291a4facc4d429ac1270923e44cd364754")
        );
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    #[async_test::test]
    async fn test_validate_swap_refund_required() {
        crate::keystore::testing::mock_unlocked();
        let mut hal = TestingHal::new();
        let request = make_swap_request(make_eth_refund());
        let purchase = request.memos[0].clone();
        let refund = request.memos[1].clone();
        for recipient in ["Test Swap", "SWAPKIT (NEAR)"] {
            for memos in [
                vec![],
                vec![purchase.clone()],
                vec![refund.clone()],
                vec![make_text_memo("Swap")],
                vec![purchase.clone(), make_text_memo("Refund to our wallet")],
                vec![purchase.clone(), refund.clone(), refund.clone()],
                vec![purchase.clone(), purchase.clone(), refund.clone()],
                vec![purchase.clone(), refund.clone(), make_text_memo("extra")],
            ] {
                let mut request = request.clone();
                request.recipient_name = recipient.into();
                request.memos = memos;
                tst_sign_payment_request_btc(pb::BtcCoin::Btc, &mut request, 100000, "deposit");
                assert!(matches!(
                    validate_btc(
                        &mut hal,
                        params::get(pb::BtcCoin::Btc),
                        Some(util::bip32::HARDENED),
                        &request,
                        100000,
                        "deposit"
                    )
                    .await,
                    Err(ValidationError::Other)
                ));
            }
        }
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    #[async_test::test]
    async fn test_validate_btc_refund() {
        use crate::keystore::testing::mock_unlocked;
        use pb::btc_script_config::SimpleType;
        use util::bip32::HARDENED;

        mock_unlocked();
        let mut hal = TestingHal::new();
        for (coin, simple_type, purpose, change) in [
            (pb::BtcCoin::Btc, SimpleType::P2wpkh, 84, 0),
            (pb::BtcCoin::Btc, SimpleType::P2wpkhP2sh, 49, 0),
            (pb::BtcCoin::Btc, SimpleType::P2tr, 86, 1),
            (pb::BtcCoin::Ltc, SimpleType::P2wpkh, 84, 1),
            (pb::BtcCoin::Ltc, SimpleType::P2wpkhP2sh, 49, 0),
        ] {
            let coin_params = params::get(coin);
            let source_account = 7 + HARDENED;
            let keypath = vec![
                purpose + HARDENED,
                coin_params.bip44_coin,
                source_account,
                change,
                0,
            ];
            let address = super::super::bitcoin::derive_address_simple(
                &mut hal,
                coin,
                simple_type,
                &keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();
            let refund = memo::RefundMemo {
                address: address.clone(),
                address_derivation: Some(memo::refund_memo::AddressDerivation::Btc(
                    memo::coin_purchase_memo::BtcAddressDerivation {
                        script_config: Some(pb::BtcScriptConfigWithKeypath {
                            script_config: Some(pb::BtcScriptConfig {
                                config: Some(pb::btc_script_config::Config::SimpleType(
                                    simple_type as _,
                                )),
                            }),
                            keypath,
                        }),
                    },
                )),
            };
            let mut request = make_swap_request(refund.clone());
            tst_sign_payment_request_btc(coin, &mut request, 100000, &address);
            assert!(
                validate_btc(
                    &mut hal,
                    coin_params,
                    Some(source_account),
                    &request,
                    100000,
                    &address
                )
                .await
                .is_ok()
            );

            for account in [None, Some(source_account + 1)] {
                assert!(matches!(
                    validate_btc(&mut hal, coin_params, account, &request, 100000, &address).await,
                    Err(ValidationError::Other)
                ));
            }

            request.memos.swap(0, 1);
            assert!(matches!(
                validate_btc(
                    &mut hal,
                    coin_params,
                    Some(source_account),
                    &request,
                    100000,
                    &address
                )
                .await,
                Err(ValidationError::InvalidSignature)
            ));
            tst_sign_payment_request_btc(coin, &mut request, 100000, &address);
            assert!(
                validate_btc(
                    &mut hal,
                    coin_params,
                    Some(source_account),
                    &request,
                    100000,
                    &address
                )
                .await
                .is_ok()
            );

            let mut attacker_refund = refund.clone();
            attacker_refund.address = "bc1qaff6ey7a8nztdl8ufluu5eagpwy6sntmaf53pf".into();
            let mut request = make_swap_request(attacker_refund);
            tst_sign_payment_request_btc(coin, &mut request, 100000, &address);
            assert!(matches!(
                validate_btc(
                    &mut hal,
                    coin_params,
                    Some(source_account),
                    &request,
                    100000,
                    &address
                )
                .await,
                Err(ValidationError::AddressMismatch)
            ));

            for modification in 0..6 {
                let mut invalid_refund = refund.clone();
                let Some(memo::refund_memo::AddressDerivation::Btc(derivation)) =
                    &mut invalid_refund.address_derivation
                else {
                    unreachable!()
                };
                let script = derivation.script_config.as_mut().unwrap();
                match modification {
                    0 => script.keypath[1] = 1 + HARDENED,
                    1 => {
                        script.keypath.pop();
                    }
                    2 => script.script_config = None,
                    3 => {
                        script.script_config.as_mut().unwrap().config =
                            Some(pb::btc_script_config::Config::SimpleType(999))
                    }
                    4 => invalid_refund.address_derivation = None,
                    5 => invalid_refund.address_derivation = make_eth_refund().address_derivation,
                    _ => unreachable!(),
                }
                let mut request = make_swap_request(invalid_refund);
                tst_sign_payment_request_btc(coin, &mut request, 100000, &address);
                assert!(matches!(
                    validate_btc(
                        &mut hal,
                        coin_params,
                        Some(source_account),
                        &request,
                        100000,
                        &address
                    )
                    .await,
                    Err(ValidationError::Other)
                ));
            }
        }
    }

    #[cfg(all(feature = "app-ethereum", feature = "app-litecoin"))]
    #[async_test::test]
    async fn test_validate_eth_refund() {
        use crate::keystore::testing::mock_unlocked;
        use util::bip32::HARDENED;
        mock_unlocked();
        let mut hal = TestingHal::new();
        let coin_params = &eth_params::Params {
            coin: Some(pb::EthCoin::Eth),
            bip44_coin: 60 + util::bip32::HARDENED,
            chain_id: 1,
            name: "Ethereum",
            unit: "ETH",
        };
        let source_keypath = [44 + HARDENED, 60 + HARDENED, HARDENED, 0, 0];
        let value = BigUint::from(100000u64);
        let value_bytes = serialize_eth_output_value(&value).unwrap();
        let deposit = "0x1111111111111111111111111111111111111111";
        let mut request = make_swap_request(make_eth_refund());
        tst_sign_payment_request_eth(60, &mut request, &value_bytes, deposit);
        assert!(
            validate_eth(
                &mut hal,
                coin_params,
                &source_keypath,
                &request,
                &value,
                deposit
            )
            .await
            .is_ok()
        );

        let mut other_keypath = source_keypath;
        other_keypath[4] += 1;
        assert!(matches!(
            validate_eth(
                &mut hal,
                coin_params,
                &other_keypath,
                &request,
                &value,
                deposit
            )
            .await,
            Err(ValidationError::Other)
        ));

        let mut changed = request.clone();
        if let Some(memo::Memo::RefundMemo(refund)) = &mut changed.memos[1].memo {
            refund.address = deposit.into();
        }
        assert!(matches!(
            validate_eth(
                &mut hal,
                coin_params,
                &source_keypath,
                &changed,
                &value,
                deposit
            )
            .await,
            Err(ValidationError::InvalidSignature)
        ));
        tst_sign_payment_request_eth(60, &mut changed, &value_bytes, deposit);
        assert!(matches!(
            validate_eth(
                &mut hal,
                coin_params,
                &source_keypath,
                &changed,
                &value,
                deposit
            )
            .await,
            Err(ValidationError::AddressMismatch)
        ));

        for modification in 0..3 {
            let mut changed = request.clone();
            let Some(memo::Memo::RefundMemo(refund)) = &mut changed.memos[1].memo else {
                unreachable!()
            };
            let Some(memo::refund_memo::AddressDerivation::Eth(derivation)) =
                &mut refund.address_derivation
            else {
                unreachable!()
            };
            match modification {
                0 => derivation.keypath[1] = 1 + util::bip32::HARDENED,
                1 => {
                    derivation.keypath.pop();
                }
                2 => refund.address_derivation = None,
                _ => unreachable!(),
            }
            assert!(matches!(
                validate_eth(
                    &mut hal,
                    coin_params,
                    &source_keypath,
                    &changed,
                    &value,
                    deposit
                )
                .await,
                Err(ValidationError::Other)
            ));
        }
        let mut hal = TestingHal::new();
        user_verify(&mut hal, &request, "0.1 ETH").await.unwrap();
        assert_eq!(hal.ui.screens.len(), 2);

        for (chain_id, coin, address) in [
            (1, 60, "0xB51950d0370e862c128c9A1cdF264a4e985Db203"),
            (11155111, 1, "0x0B7Da1c495b03BF966596c6a1c3E7929bacFEB87"),
        ] {
            let coin_params = eth_params::get_and_warn_unknown(&mut hal, None, chain_id)
                .await
                .unwrap();
            let keypath = [45 + HARDENED, coin, 0, 0, 0];
            request.memos[1].memo = Some(memo::Memo::RefundMemo(memo::RefundMemo {
                address: address.into(),
                address_derivation: Some(memo::refund_memo::AddressDerivation::Eth(
                    memo::coin_purchase_memo::EthAddressDerivation {
                        keypath: keypath.to_vec(),
                    },
                )),
            }));
            tst_sign_payment_request_eth(coin, &mut request, &value_bytes, deposit);
            assert!(
                validate_eth(&mut hal, &coin_params, &keypath, &request, &value, deposit)
                    .await
                    .is_ok()
            );
        }
    }

    #[test]
    fn test_parse_coin_purchase_amount() {
        assert_eq!(parse_coin_purchase_amount("0.25 ETH"), Ok(("0.25", "ETH")));
        assert_eq!(parse_coin_purchase_amount("1 ETH"), Ok(("1", "ETH")));
        assert_eq!(
            parse_coin_purchase_amount("14128 eth"),
            Ok(("14128", "eth"))
        );
        assert_eq!(
            parse_coin_purchase_amount("3481471947 SC"),
            Ok(("3481471947", "SC"))
        );

        for amount in [
            "",
            "ETH",
            "0 ETH",
            "0.0 ETH",
            "-1 ETH",
            ".25 ETH",
            "1. ETH",
            "1.2.3 ETH",
            "foo ETH",
            "foo bar baz",
            "1 ETH extra",
            " 1 ETH",
            "1  ETH",
            "1 ETH ",
            "1\tETH",
            "1\nETH",
            "\n\n\n\n\n1 ETH",
            "1\rETH",
            "1 ETH!",
            "1 Ξ",
        ] {
            assert_eq!(parse_coin_purchase_amount(amount), Err(Error::InvalidInput));
        }

        let max_amount = format!("{} ETH", "1".repeat(MAX_COIN_PURCHASE_AMOUNT_LEN - 4));
        assert!(parse_coin_purchase_amount(&max_amount).is_ok());
        let oversized_amount = format!("{} ETH", "1".repeat(MAX_COIN_PURCHASE_AMOUNT_LEN - 3));
        assert_eq!(
            parse_coin_purchase_amount(&oversized_amount),
            Err(Error::InvalidInput)
        );
    }

    #[test]
    fn test_sighash() {
        let source_coin_type = params::get(pb::BtcCoin::Tbtc).slip44();
        let output_value = 123456u64.to_le_bytes().to_vec();

        let sighash = compute_sighash(
            source_coin_type,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "Merchant".into(),
                memos: vec![],
                nonce: vec![],
                total_amount: 123456,
                signature: vec![],
            },
            &output_value,
            "tb1q2q0j6gmfxynj40p0kxsr9jkagcvgpuqvqynnup",
        )
        .unwrap();
        assert_eq!(
            hex::encode(sighash),
            "d6b996da9ea1129b601e4ec2edf54aa67cf917e1e3bca82be0f8302af9138fac"
        );

        let sighash = compute_sighash(
            source_coin_type,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "Merchant".into(),
                memos: vec![make_text_memo("TextMemo 1"), make_text_memo("TextMemo 2")],
                nonce: vec![],
                total_amount: 123456,
                signature: vec![],
            },
            &output_value,
            "tb1q2q0j6gmfxynj40p0kxsr9jkagcvgpuqvqynnup",
        )
        .unwrap();
        assert_eq!(
            hex::encode(sighash),
            "9303ef0189ab78e92b7518ebf9851bf567ca06ddce242fb33220c3b31a489251"
        );

        #[cfg(feature = "app-ethereum")]
        {
            // Verify that keypath does not influence the sighash.
            let payment_request_without = pb::BtcPaymentRequestRequest {
                recipient_name: "Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0xabc1234567890",
                    None,
                )],
                nonce: vec![],
                total_amount: 123456,
                signature: vec![],
            };
            let sighash_without = compute_sighash(
                source_coin_type,
                &payment_request_without,
                &output_value,
                "tb1q2q0j6gmfxynj40p0kxsr9jkagcvgpuqvqynnup",
            )
            .unwrap();

            let payment_request_with = pb::BtcPaymentRequestRequest {
                recipient_name: "Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0xabc1234567890",
                    Some(dummy_eth_address_derivation(/*valid=*/ true)),
                )],
                nonce: vec![],
                total_amount: 123456,
                signature: vec![],
            };
            let sighash_with = compute_sighash(
                source_coin_type,
                &payment_request_with,
                &output_value,
                "tb1q2q0j6gmfxynj40p0kxsr9jkagcvgpuqvqynnup",
            )
            .unwrap();

            assert_eq!(sighash_without, sighash_with);

            assert_eq!(
                hex::encode(sighash_without),
                "1806caf7c518aad69eb38f25fd418d507c6a3e01719a7d77be94cd50a2790872"
            );
        }
    }

    #[cfg(feature = "app-ethereum")]
    #[test]
    fn test_serialize_eth_output_value() {
        assert_eq!(
            serialize_eth_output_value(&BigUint::from_bytes_le(&hex!("00409c9e25f15c07"))).unwrap(),
            hex!("00409c9e25f15c07000000000000000000000000000000000000000000000000")
        );
    }

    #[async_test::test]
    async fn test_validate() {
        let source_coin_type = params::get(pb::BtcCoin::Tbtc).slip44();
        let mut mock_hal = TestingHal::new();

        let value = 123456u64;
        let value_bytes = value.to_le_bytes().to_vec();
        let address = "tb1q2q0j6gmfxynj40p0kxsr9jkagcvgpuqvqynnup";

        let mut payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![make_text_memo("TextMemo")],
            nonce: vec![],
            total_amount: value,
            signature: vec![],
        };
        tst_sign_payment_request(
            source_coin_type,
            &mut payment_request,
            &value_bytes,
            address,
        );

        assert!(
            validate_common(
                &mut mock_hal,
                source_coin_type,
                &payment_request,
                &value_bytes,
                address
            )
            .await
            .is_ok()
        );

        #[cfg(feature = "app-ethereum")]
        {
            // CoinPurchase memo with matching keypath and address. The
            // address results from the keypath which is used in dummy_eth_address_derivation().
            // See src/rust/bitbox02-rust/src/hww/api/ethereum/pubrequest.rs
            use crate::keystore::testing::mock_unlocked;
            mock_unlocked();
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0x773A77b9D32589be03f9132AF759e294f7851be9",
                    Some(dummy_eth_address_derivation(/*valid=*/ true)),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            mock_hal.securechip.event_counter_reset();
            assert!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await
                .is_ok()
            );
            assert_eq!(mock_hal.securechip.get_event_counter(), 1);
        }

        #[cfg(feature = "app-litecoin")]
        {
            // BTC -> LTC swap
            let source_keypath = [
                84 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                11 + util::bip32::HARDENED,
                0,
                0,
            ];
            let source_address = super::super::bitcoin::derive_address_simple(
                &mut mock_hal,
                pb::BtcCoin::Btc,
                pb::btc_script_config::SimpleType::P2wpkh,
                &source_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();

            let destination_keypath = [
                84 + util::bip32::HARDENED,
                2 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                0,
                0,
            ];
            let destination_address = super::super::bitcoin::derive_address_simple(
                &mut mock_hal,
                pb::BtcCoin::Ltc,
                pb::btc_script_config::SimpleType::P2wpkh,
                &destination_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();

            let source_coin_type = params::get(pb::BtcCoin::Btc).slip44();

            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    2,
                    "0.25 LTC",
                    &destination_address,
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &destination_keypath,
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };

            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                &source_address,
            );

            mock_hal.securechip.event_counter_reset();
            assert!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    &source_address,
                )
                .await
                .is_ok()
            );
            assert_eq!(mock_hal.securechip.get_event_counter(), 1);
        }

        #[cfg(feature = "app-litecoin")]
        {
            // LTC -> BTC swap
            let source_keypath = [
                84 + util::bip32::HARDENED,
                2 + util::bip32::HARDENED,
                11 + util::bip32::HARDENED,
                0,
                0,
            ];
            let source_address = super::super::bitcoin::derive_address_simple(
                &mut mock_hal,
                pb::BtcCoin::Ltc,
                pb::btc_script_config::SimpleType::P2wpkh,
                &source_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();

            let destination_keypath = [
                84 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                0,
                0,
            ];
            let destination_address = super::super::bitcoin::derive_address_simple(
                &mut mock_hal,
                pb::BtcCoin::Btc,
                pb::btc_script_config::SimpleType::P2wpkh,
                &destination_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();

            let source_coin_type = params::get(pb::BtcCoin::Ltc).slip44();

            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    0,
                    "0.25 BTC",
                    &destination_address,
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &destination_keypath,
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };

            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                &source_address,
            );

            mock_hal.securechip.event_counter_reset();
            assert!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    &source_address,
                )
                .await
                .is_ok()
            );
            assert_eq!(mock_hal.securechip.get_event_counter(), 1);
        }

        // Unhappy cases:

        #[cfg(feature = "app-ethereum")]
        {
            // ETH destinations must use a supported mainnet coin_type from ethereum::params.
            let destination_keypath = &[
                44 + util::bip32::HARDENED,
                1 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                0,
                0,
            ];
            let destination_address = ethereum::derive_address(
                &mut mock_hal,
                destination_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    1,
                    "0.25 ETH",
                    &destination_address,
                    Some(memo::coin_purchase_memo::AddressDerivation::Eth(
                        memo::coin_purchase_memo::EthAddressDerivation {
                            keypath: destination_keypath.to_vec(),
                        },
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // ETH destination keypath must match the memo coin_type.
            let destination_keypath = &[
                44 + util::bip32::HARDENED,
                1 + util::bip32::HARDENED,
                0 + util::bip32::HARDENED,
                0,
                0,
            ];
            let destination_address = ethereum::derive_address(
                &mut mock_hal,
                destination_keypath,
                crate::keystore::Compute::Once,
            )
            .await
            .unwrap();
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    &destination_address,
                    Some(memo::coin_purchase_memo::AddressDerivation::Eth(
                        memo::coin_purchase_memo::EthAddressDerivation {
                            keypath: destination_keypath.to_vec(),
                        },
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // Invalid ETH keypath in CoinPurchaseMemo
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0xabc1234567890",
                    Some(dummy_eth_address_derivation(/*valid=*/ false)),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            // Sign it so the only failure reason is the keypath validation.
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // Valid keypath but address mismatch
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0xWRONG_ADDRESS_THAT_DOESNT_MATCH",
                    Some(dummy_eth_address_derivation(/*valid=*/ true)),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut TestingHal::new(),
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::AddressMismatch)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // Missing address_derivation in CoinPurchaseMemo
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0xabc1234567890",
                    None,
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // CoinPurchaseMemo must be the only memo in a payment request.
            for mut payment_request in [
                pb::BtcPaymentRequestRequest {
                    recipient_name: "Test Merchant".into(),
                    memos: vec![
                        make_text_memo("memo"),
                        make_coin_purchase_memo(
                            60,
                            "0.25 ETH",
                            "0x773A77b9D32589be03f9132AF759e294f7851be9",
                            Some(dummy_eth_address_derivation(/*valid=*/ true)),
                        ),
                    ],
                    nonce: vec![],
                    total_amount: value,
                    signature: vec![],
                },
                pb::BtcPaymentRequestRequest {
                    recipient_name: "Test Merchant".into(),
                    memos: vec![
                        make_coin_purchase_memo(
                            60,
                            "0.25 ETH",
                            "0x773A77b9D32589be03f9132AF759e294f7851be9",
                            Some(dummy_eth_address_derivation(/*valid=*/ true)),
                        ),
                        make_coin_purchase_memo(
                            60,
                            "0.50 ETH",
                            "0x773A77b9D32589be03f9132AF759e294f7851be9",
                            Some(dummy_eth_address_derivation(/*valid=*/ true)),
                        ),
                    ],
                    nonce: vec![],
                    total_amount: value,
                    signature: vec![],
                },
            ] {
                tst_sign_payment_request(
                    source_coin_type,
                    &mut payment_request,
                    &value_bytes,
                    address,
                );
                assert!(matches!(
                    validate_common(
                        &mut mock_hal,
                        source_coin_type,
                        &payment_request,
                        &value_bytes,
                        address
                    )
                    .await,
                    Err(ValidationError::Other)
                ));
            }
        }

        #[cfg(feature = "app-litecoin")]
        {
            // BTC-like destination keypath is valid, but claimed address does not match.
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    2,
                    "0.25 LTC",
                    "ltc1qwrongdestinationaddressthatdoesnotmatch4w7g4j",
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &[
                            84 + util::bip32::HARDENED,
                            2 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0,
                            0,
                        ],
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::AddressMismatch)
            ));
        }

        #[cfg(feature = "app-ethereum")]
        {
            // BTC-like destinations only support BTC/LTC mainnet coin_type values.
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    1,
                    "0.25 BTC",
                    "bc1qanything",
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &[
                            84 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0,
                            0,
                        ],
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-litecoin")]
        {
            // BTC-like amount unit must agree with the destination coin_type.
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    2,
                    "0.25 BTC",
                    "bc1qanything",
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &[
                            84 + util::bip32::HARDENED,
                            2 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0,
                            0,
                        ],
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-litecoin")]
        {
            // Invalid BTC keypath in CoinPurchaseMemo
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    0,
                    "0.25 BTC",
                    "bc1qanything",
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &[
                            84 + util::bip32::HARDENED,
                            2 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0,
                            0,
                        ],
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        #[cfg(feature = "app-litecoin")]
        {
            // BTC-like destinations are simple singlesig only.
            let mut payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: "Test Merchant".into(),
                memos: vec![make_coin_purchase_memo(
                    0,
                    "0.25 BTC",
                    "bc1qanything",
                    Some(memo::coin_purchase_memo::AddressDerivation::Btc(
                        memo::coin_purchase_memo::BtcAddressDerivation {
                            script_config: Some(pb::BtcScriptConfigWithKeypath {
                                script_config: Some(pb::BtcScriptConfig {
                                    config: Some(pb::btc_script_config::Config::Multisig(
                                        pb::btc_script_config::Multisig {
                                            threshold: 1,
                                            xpubs: vec![],
                                            our_xpub_index: 0,
                                            script_type:
                                                pb::btc_script_config::multisig::ScriptType::P2wsh
                                                    as _,
                                        },
                                    )),
                                }),
                                keypath: vec![
                                    48 + util::bip32::HARDENED,
                                    0 + util::bip32::HARDENED,
                                    0 + util::bip32::HARDENED,
                                    2 + util::bip32::HARDENED,
                                    0,
                                    0,
                                ],
                            }),
                        },
                    )),
                )],
                nonce: vec![],
                total_amount: value,
                signature: vec![],
            };
            tst_sign_payment_request(
                source_coin_type,
                &mut payment_request,
                &value_bytes,
                address,
            );
            assert!(matches!(
                validate_common(
                    &mut mock_hal,
                    source_coin_type,
                    &payment_request,
                    &value_bytes,
                    address
                )
                .await,
                Err(ValidationError::Other)
            ));
        }

        // Unknown recipient
        let payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Unknown Merchant".into(),
            memos: vec![make_text_memo("TextMemo")],
            nonce: vec![],
            total_amount: value,
            signature: vec![],
        };
        assert!(matches!(
            validate_common(
                &mut mock_hal,
                source_coin_type,
                &payment_request,
                &value_bytes,
                address
            )
            .await,
            Err(ValidationError::UnknownRecipient)
        ));

        // Wrong output value
        let payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![make_text_memo("TextMemo")],
            nonce: vec![],
            total_amount: value,
            signature: vec![],
        };
        assert!(matches!(
            validate_btc(
                &mut mock_hal,
                params::get(pb::BtcCoin::Tbtc),
                None,
                &payment_request,
                value + 1,
                address
            )
            .await,
            Err(ValidationError::Other)
        ));

        // Nonzero nonce (not supported yet)
        let payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![make_text_memo("TextMemo")],
            nonce: vec![0xaa],
            total_amount: value,
            signature: vec![],
        };
        assert!(matches!(
            validate_common(
                &mut mock_hal,
                source_coin_type,
                &payment_request,
                &value_bytes,
                address
            )
            .await,
            Err(ValidationError::Other)
        ));

        // Invalid signature
        let payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![make_text_memo("TextMemo")],
            nonce: vec![],
            total_amount: value,
            signature: vec![],
        };
        assert!(matches!(
            validate_common(
                &mut mock_hal,
                source_coin_type,
                &payment_request,
                &value_bytes,
                address
            )
            .await,
            Err(ValidationError::InvalidSignature)
        ));
    }

    #[async_test::test]
    async fn test_user_verify_recipient_name() {
        for (recipient_name, valid) in [
            ("SWAPKIT (NEAR)", true),
            ("SWAPKIT (THORCHAIN_STREAMING)", false),
            ("SWAPKIT (FLASHNET)", false),
            ("swapkit (NEAR)", false),
            ("SWAPKIT\nProvider", false),
            ("SWAPKIT (Prövider)", false),
            ("SWAPKIT\tProvider", false),
            ("SWAPKIT\rProvider", false),
            ("SWAPKIT\0Provider", false),
            ("SWAPKIT\x7fProvider", false),
        ] {
            let mut mock_hal = TestingHal::new();
            let payment_request = pb::BtcPaymentRequestRequest {
                recipient_name: recipient_name.into(),
                ..Default::default()
            };
            let result = user_verify(&mut mock_hal, &payment_request, "0.25 BTC").await;
            if valid {
                result.unwrap();
                assert_eq!(
                    mock_hal.ui.screens,
                    vec![Screen::Recipient {
                        recipient: recipient_name.into(),
                        amount: "0.25 BTC".into(),
                    }]
                );
            } else {
                assert_eq!(result, Err(Error::InvalidInput));
                assert!(mock_hal.ui.screens.is_empty());
            }
        }
    }

    #[async_test::test]
    async fn test_user_verify_text_memos() {
        // Baseline Pocket flow: recipient screen, memo intro, memo contents.
        let mut mock_hal = TestingHal::new();
        user_verify(
            &mut mock_hal,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "POCKET".into(),
                memos: vec![make_text_memo("Pöcket memo")],
                nonce: vec![],
                total_amount: 1234567890,
                signature: vec![],
            },
            "12.34567890 BTC",
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Recipient {
                    recipient: "POCKET".into(),
                    amount: "12.34567890 BTC".into(),
                },
                Screen::Confirm {
                    title: "".into(),
                    body: "Memo from: POCKET".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Memo".into(),
                    body: "Pöcket memo".into(),
                    longtouch: false,
                },
            ]
        );
        assert_eq!(mock_hal.ui.confirm_scrollable, vec![true, true]);
    }

    #[async_test::test]
    async fn test_user_verify_text_memo_glyphs() {
        for (note, valid) in [("Pöcket memo", false), ("東京\nµ", true)] {
            let mut mock_hal = TestingHal::new();
            mock_hal
                .ui
                .set_has_glyph(alloc::boxed::Box::new(|c| c != 'ö' && !c.is_control()));
            let result = user_verify(
                &mut mock_hal,
                &pb::BtcPaymentRequestRequest {
                    recipient_name: "POCKET".into(),
                    memos: vec![make_text_memo(note)],
                    ..Default::default()
                },
                "0.25 BTC",
            )
            .await;
            if valid {
                result.unwrap();
                assert_eq!(mock_hal.ui.screens.len(), 4);
                assert!(matches!(
                    &mock_hal.ui.screens[2],
                    Screen::Confirm { title, body, .. } if title == "Memo 1/2" && body == "東京"
                ));
            } else {
                assert_eq!(result, Err(Error::InvalidInput));
                assert_eq!(mock_hal.ui.screens.len(), 1);
            }
        }
    }

    #[cfg(feature = "app-ethereum")]
    #[async_test::test]
    async fn test_user_verify_swap() {
        // Happy-path swap flow: recipient screen plus two swap-specific confirms.
        let mut mock_hal = TestingHal::new();
        user_verify(
            &mut mock_hal,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "SWAPKIT (NEAR)".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "0.25 ETH",
                    "0x123",
                    Some(dummy_eth_address_derivation(/*valid=*/ true)),
                )],
                nonce: vec![],
                total_amount: 25000000,
                signature: vec![],
            },
            "0.25000000 BTC",
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Recipient {
                    recipient: "SWAPKIT (NEAR)".into(),
                    amount: "0.25000000 BTC".into(),
                },
                Screen::Swap {
                    title: "Swap".into(),
                    from: "0.25000000 BTC".into(),
                    to: "0.25 ETH".into(),
                },
            ]
        );
    }

    #[cfg(feature = "app-ethereum")]
    #[async_test::test]
    async fn test_user_verify_swap_long_destination_amount() {
        let mut mock_hal = TestingHal::new();
        user_verify(
            &mut mock_hal,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "SWAPKIT (NEAR)".into(),
                memos: vec![make_coin_purchase_memo(
                    60,
                    "12.45678901234 ETH",
                    "0x123",
                    Some(dummy_eth_address_derivation(/*valid=*/ true)),
                )],
                nonce: vec![],
                total_amount: 25000000,
                signature: vec![],
            },
            "0.25000000 BTC",
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Recipient {
                    recipient: "SWAPKIT (NEAR)".into(),
                    amount: "0.25000000 BTC".into(),
                },
                Screen::Swap {
                    title: "Swap".into(),
                    from: "0.25000000 BTC".into(),
                    to: "12.45678901234 ETH".into(),
                },
            ]
        );
    }

    #[cfg(feature = "app-litecoin")]
    #[async_test::test]
    async fn test_user_verify_swap_btc_destination() {
        // BTC -> LTC swap
        let mut mock_hal = TestingHal::new();
        user_verify(
            &mut mock_hal,
            &pb::BtcPaymentRequestRequest {
                recipient_name: "SWAPKIT (NEAR)".into(),
                memos: vec![make_coin_purchase_memo(
                    2,
                    "0.25 LTC",
                    "ltc1qdestination",
                    Some(dummy_btc_address_derivation(
                        pb::btc_script_config::SimpleType::P2wpkh,
                        &[
                            84 + util::bip32::HARDENED,
                            2 + util::bip32::HARDENED,
                            0 + util::bip32::HARDENED,
                            0,
                            0,
                        ],
                    )),
                )],
                nonce: vec![],
                total_amount: 25000000,
                signature: vec![],
            },
            "0.25000000 BTC",
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Recipient {
                    recipient: "SWAPKIT (NEAR)".into(),
                    amount: "0.25000000 BTC".into(),
                },
                Screen::Swap {
                    title: "Swap".into(),
                    from: "0.25000000 BTC".into(),
                    to: "0.25 LTC".into(),
                },
            ]
        );
    }

    #[cfg(feature = "app-ethereum")]
    #[async_test::test]
    async fn test_validate_eth() {
        crate::keystore::testing::mock_unlocked();
        let mut mock_hal = TestingHal::new();
        let source_keypath = [
            44 + util::bip32::HARDENED,
            60 + util::bip32::HARDENED,
            util::bip32::HARDENED,
            0,
            0,
        ];
        let params = eth_params::Params {
            coin: Some(pb::EthCoin::Eth),
            bip44_coin: 60 + util::bip32::HARDENED,
            chain_id: 1,
            name: "Ethereum",
            unit: "ETH",
        };
        let output_value = hex!("00409c9e25f15c07000000000000000000000000000000000000000000000000");
        let output_address = "0x04F264Cf34440313B4A0192A352814FBe927b885";
        let mut payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![make_coin_purchase_memo(
                60,
                "0.25 ETH",
                "0x773A77b9D32589be03f9132AF759e294f7851be9",
                Some(dummy_eth_address_derivation(/*valid=*/ true)),
            )],
            nonce: vec![],
            total_amount: 0,
            signature: vec![],
        };
        tst_sign_payment_request_eth(
            params.slip44(),
            &mut payment_request,
            &output_value,
            output_address,
        );

        // Fully normalized 32-byte EVM amount bytes validate as-is.
        assert!(
            validate_eth(
                &mut mock_hal,
                &params,
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&output_value),
                output_address,
            )
            .await
            .is_ok()
        );

        // Native ETH values may be shorter than 32 bytes.
        assert!(matches!(
            validate_eth(
                &mut TestingHal::new(),
                &params,
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&output_value[..8]),
                output_address,
            )
            .await,
            Ok(())
        ));

        let wrong_output_value =
            hex!("01409c9e25f15c07000000000000000000000000000000000000000000000000");
        // Wrong source amount must produce wrong signature.
        assert!(matches!(
            validate_eth(
                &mut TestingHal::new(),
                &params,
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&wrong_output_value),
                output_address,
            )
            .await,
            Err(ValidationError::InvalidSignature)
        ));

        //Wrong source-side deposit address must produce wrong signature.
        assert!(matches!(
            validate_eth(
                &mut TestingHal::new(),
                &params,
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&output_value),
                "0x1111111111111111111111111111111111111111",
            )
            .await,
            Err(ValidationError::InvalidSignature)
        ));

        // Wrong source coin type must produce wrong signature.
        assert!(matches!(
            validate_eth(
                &mut TestingHal::new(),
                &eth_params::Params {
                    coin: Some(pb::EthCoin::Eth),
                    bip44_coin: 1 + util::bip32::HARDENED,
                    chain_id: 1,
                    name: "Ethereum",
                    unit: "ETH",
                },
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&output_value),
                output_address,
            )
            .await,
            Err(ValidationError::InvalidSignature)
        ));

        payment_request.memos[0] = make_coin_purchase_memo(
            60,
            "0.25 ETH",
            "0xB51950d0370e862c128c9A1cdF264a4e985Db203",
            Some(memo::coin_purchase_memo::AddressDerivation::Eth(
                memo::coin_purchase_memo::EthAddressDerivation {
                    keypath: vec![45 + util::bip32::HARDENED, 60, 0, 0, 0],
                },
            )),
        );
        tst_sign_payment_request_eth(
            params.slip44(),
            &mut payment_request,
            &output_value,
            output_address,
        );
        assert!(
            validate_eth(
                &mut mock_hal,
                &params,
                &source_keypath,
                &payment_request,
                &BigUint::from_bytes_le(&output_value),
                output_address,
            )
            .await
            .is_ok()
        );
    }

    #[cfg(all(feature = "app-litecoin", feature = "app-ethereum"))]
    #[async_test::test]
    async fn test_user_verify_swap_invalid() {
        // Display amount must be exactly "<positive-decimal> <unit>".
        let payment_request = pb::BtcPaymentRequestRequest {
            recipient_name: "SWAPKIT (NEAR)".into(),
            memos: vec![make_coin_purchase_memo(
                60,
                "foo bar baz",
                "0x123",
                Some(dummy_eth_address_derivation(/*valid=*/ true)),
            )],
            nonce: vec![],
            total_amount: 25000000,
            signature: vec![],
        };
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            user_verify(&mut mock_hal, &payment_request, "0.25000000 BTC",).await,
            Err(Error::InvalidInput),
        );
    }
}
