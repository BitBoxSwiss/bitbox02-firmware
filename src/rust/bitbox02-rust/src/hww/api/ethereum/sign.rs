// SPDX-License-Identifier: Apache-2.0

use super::super::payment_request;
use super::Error;
use super::amount::{Amount, calculate_percentage};
use super::params::Params;
use super::pb;
use super::sighash::DataProducer;
use super::truncating_hex_preview_byte_cap;
use crate::hal::ui::{ConfirmKind, ConfirmParams};

use crate::hal::Ui;
use crate::i18n::I18n as _;
use crate::keystore;
use crate::workflow::confirm;
use crate::workflow::transaction;

use alloc::string::String;
use alloc::vec::Vec;
use hex_lit::hex;
use pb::eth_response::Response;

use core::ops::Add;
use num_bigint::BigUint;

// 1 ETH = 1e18 wei.
const WEI_DECIMALS: usize = 18;

// Streaming data size limits
const MAX_STREAMING_DATA_LENGTH: u32 = 1024 * 1024;
const MAX_NONSTREAMING_DATA_LENGTH: usize = 6144;

pub enum Transaction<'a> {
    Legacy(&'a pb::EthSignRequest),
    Eip1559(&'a pb::EthSignEip1559Request),
}

impl Transaction<'_> {
    fn nonce(&self) -> &[u8] {
        match self {
            Transaction::Legacy(legacy) => &legacy.nonce,
            Transaction::Eip1559(eip1559) => &eip1559.nonce,
        }
    }
    fn gas_limit(&self) -> &[u8] {
        match self {
            Transaction::Legacy(legacy) => &legacy.gas_limit,
            Transaction::Eip1559(eip1559) => &eip1559.gas_limit,
        }
    }
    fn recipient(&self) -> &[u8] {
        match self {
            Transaction::Legacy(legacy) => &legacy.recipient,
            Transaction::Eip1559(eip1559) => &eip1559.recipient,
        }
    }
    fn value(&self) -> &[u8] {
        match self {
            Transaction::Legacy(legacy) => &legacy.value,
            Transaction::Eip1559(eip1559) => &eip1559.value,
        }
    }
    fn data(&self) -> &[u8] {
        match self {
            Transaction::Legacy(legacy) => &legacy.data,
            Transaction::Eip1559(eip1559) => &eip1559.data,
        }
    }
    fn chain_id(&self) -> u64 {
        match self {
            Transaction::Legacy(legacy) => legacy.chain_id,
            Transaction::Eip1559(eip1559) => eip1559.chain_id,
        }
    }
    fn keypath(&self) -> &[u32] {
        match self {
            Transaction::Legacy(legacy) => &legacy.keypath,
            Transaction::Eip1559(eip1559) => &eip1559.keypath,
        }
    }
    fn host_nonce_commitment(&self) -> Option<&pb::AntiKleptoHostNonceCommitment> {
        match self {
            Transaction::Legacy(legacy) => legacy.host_nonce_commitment.as_ref(),
            Transaction::Eip1559(eip1559) => eip1559.host_nonce_commitment.as_ref(),
        }
    }
    fn coin(&self) -> Result<Option<pb::EthCoin>, Error> {
        match self {
            Transaction::Legacy(legacy) => Ok(Some(pb::EthCoin::try_from(legacy.coin)?)),
            Transaction::Eip1559(_) => Ok(None),
        }
    }
    fn case(&self) -> Result<pb::EthAddressCase, Error> {
        match self {
            Transaction::Legacy(legacy) => Ok(pb::EthAddressCase::try_from(legacy.address_case)?),
            Transaction::Eip1559(eip1559) => {
                Ok(pb::EthAddressCase::try_from(eip1559.address_case)?)
            }
        }
    }
    fn data_length(&self) -> u32 {
        match self {
            Transaction::Legacy(legacy) => legacy.data_length,
            Transaction::Eip1559(eip1559) => eip1559.data_length,
        }
    }
}

/// Converts `recipient` to an array of 20 chars. If `recipient` is
/// not exactly 20 elements, `InvalidInput` is returned.
fn parse_recipient(recipient: &[u8]) -> Result<[u8; 20], Error> {
    recipient.try_into().or(Err(Error::InvalidInput))
}

/// Checks if the transaction is an ERC20 transaction.
/// An ERC20 transaction transacts 0 ETH, but contains an ERC20 transfer method call in the data.
/// The data field must look like:
/// `<0xa9059cbb><32 bytes recipient><32 bytes value>`
/// where recipient 20 bytes (zero padded to 32 bytes), and value is zero padded big endian number.
/// On success, the 20 byte recipient and transaction value are returned.
fn parse_erc20(request: &Transaction<'_>) -> Option<([u8; 20], BigUint)> {
    if !request.value().is_empty() || request.data().len() != 68 {
        return None;
    }
    let (method, recipient, value) = (
        &request.data()[..4],
        &request.data()[4..36],
        &request.data()[36..68],
    );
    if method != hex!("a9059cbb") {
        return None;
    }
    // Recipient must be zero padded.
    if recipient[..12] != [0u8; 12] {
        return None;
    }
    // Transacted value can't be zero.
    if value == [0u8; 32] {
        return None;
    }
    Some((
        recipient[12..].try_into().unwrap(),
        BigUint::from_bytes_be(value),
    ))
}

async fn verify_erc20_total_fee(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
    params: &Params,
    formatted_total: &str,
) -> Result<(), Error> {
    let formatted_fee = parse_fee(request, params).format();
    transaction::verify_total_fee_maybe_warn(hal, formatted_total, &formatted_fee, None).await?;
    Ok(())
}

async fn verify_standard_total_fee(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
    params: &Params,
    amount_value: &BigUint,
) -> Result<(), Error> {
    let fee = parse_fee(request, params);
    let total = Amount {
        unit: params.unit,
        decimals: WEI_DECIMALS,
        value: amount_value.add(&fee.value),
    };
    let percentage = calculate_percentage(&fee.value, amount_value);
    transaction::verify_total_fee_maybe_warn(hal, &total.format(), &fee.format(), percentage)
        .await?;
    Ok(())
}

/// Show the shared payment-request recipient UI and validate it against the
/// source-side facts parsed from the ETH-like transaction.
async fn verify_payment_request_recipient(
    hal: &mut impl crate::hal::Hal,
    params: &Params,
    source_keypath: &[u32],
    payment_request: &pb::BtcPaymentRequestRequest,
    displayed_source_amount: &str,
    output_value: &BigUint,
    output_address: &str,
) -> Result<(), Error> {
    payment_request::user_verify(hal, payment_request, displayed_source_amount).await?;
    match payment_request::validate_eth(
        hal,
        params,
        source_keypath,
        payment_request,
        output_value,
        output_address,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(_) => {
            let status = crate::tr!(hal, "Invalid\npayment request");
            hal.ui().status(&status, false).await;
            Err(Error::InvalidInput)
        }
    }
}

// For legacy transactions: `fee = gas limit * gas price`
// For 1559 transactions: `fee = gas limit * max fee per gas` where max fee per gas is composed of the base fee + priority fee
// In both instances we show the user the max possible fee, but the actual fee paid at execution might be lower
// That is because:
// 1) actual gas used will often be lower than gas limit (in the case of contract interactions, not simple ETH transfers)
// 2) in the case of 1559 base fee at execution time might also be lower so that `base fee + priority fee < max fee per gas`
fn parse_fee<'a>(request: &Transaction<'_>, params: &'a Params) -> Amount<'a> {
    let gas_limit = request.gas_limit();
    fn multiply_by_be_bytes(value: &BigUint, bytes: &[u8]) -> BigUint {
        // Scalar products avoid pulling in num-bigint's large-number multiplication routines.
        let mut result = BigUint::ZERO;
        for &byte in bytes {
            result <<= 8;
            result += value * u32::from(byte);
        }
        result
    }
    match request {
        Transaction::Legacy(legacy) => {
            let gas_price = BigUint::from_bytes_be(&legacy.gas_price);
            Amount {
                unit: params.unit,
                decimals: WEI_DECIMALS,
                value: multiply_by_be_bytes(&gas_price, gas_limit),
            }
        }
        Transaction::Eip1559(eip1559) => {
            let max_fee_per_gas = BigUint::from_bytes_be(&eip1559.max_fee_per_gas);
            Amount {
                unit: params.unit,
                decimals: WEI_DECIMALS,
                value: multiply_by_be_bytes(&max_fee_per_gas, gas_limit),
            }
        }
    }
}

async fn hash_legacy(chain_id: u64, request: &pb::EthSignRequest) -> Result<[u8; 32], Error> {
    let mut producer = if request.data_length > 0 {
        super::sighash::ChunkingProducer::from_host(request.data_length)
    } else {
        super::sighash::ChunkingProducer::from_data(&request.data)
    };
    hash_legacy_with_producer(chain_id, request, &mut producer).await
}

async fn hash_legacy_with_producer(
    chain_id: u64,
    request: &pb::EthSignRequest,
    producer: &mut dyn DataProducer,
) -> Result<[u8; 32], Error> {
    let mut params = super::sighash::ParamsLegacy {
        nonce: &request.nonce,
        gas_price: &request.gas_price,
        gas_limit: &request.gas_limit,
        recipient: &request.recipient,
        value: &request.value,
        data: producer,
        chain_id,
    };
    super::sighash::compute_legacy(&mut params)
        .await
        .map_err(|_| Error::InvalidInput)
}

async fn hash_eip1559(request: &pb::EthSignEip1559Request) -> Result<[u8; 32], Error> {
    let mut producer = if request.data_length > 0 {
        super::sighash::ChunkingProducer::from_host(request.data_length)
    } else {
        super::sighash::ChunkingProducer::from_data(&request.data)
    };
    hash_eip1559_with_producer(request, &mut producer).await
}

async fn hash_eip1559_with_producer(
    request: &pb::EthSignEip1559Request,
    producer: &mut dyn DataProducer,
) -> Result<[u8; 32], Error> {
    let mut params = super::sighash::ParamsEIP1559 {
        chain_id: request.chain_id,
        nonce: &request.nonce,
        max_priority_fee_per_gas: &request.max_priority_fee_per_gas,
        max_fee_per_gas: &request.max_fee_per_gas,
        gas_limit: &request.gas_limit,
        recipient: &request.recipient,
        value: &request.value,
        data: producer,
    };
    super::sighash::compute_eip1559(&mut params)
        .await
        .map_err(|_| Error::InvalidInput)
}

struct PreparedStreamingStandardData {
    body: String,
    display_size: usize,
    hash: [u8; 32],
}

async fn prepare_streaming_standard_data(
    hal: &mut impl crate::hal::Hal,
    chain_id: u64,
    request: &Transaction<'_>,
) -> Result<PreparedStreamingStandardData, Error> {
    let display_size = request.data_length() as usize;
    let display_cap = truncating_hex_preview_byte_cap(0, display_size);
    let mut producer = super::sighash::ChunkingProducer::from_host(request.data_length())
        .with_preview(display_cap);
    let hash = {
        let title = crate::tr!(hal, "Loading data...");
        let mut progress = hal.ui().progress_create(&title);
        let mut producer = super::sighash::ProgressProducer::new(&mut producer, &mut progress);
        match request {
            Transaction::Legacy(legacy) => {
                hash_legacy_with_producer(chain_id, legacy, &mut producer).await?
            }
            Transaction::Eip1559(eip1559) => {
                hash_eip1559_with_producer(eip1559, &mut producer).await?
            }
        }
    };
    Ok(PreparedStreamingStandardData {
        body: hex::encode(producer.preview()),
        display_size,
        hash,
    })
}

/// Verifies an ERC20 transfer.
///
/// If the ERC20 contract is known (stored in our list of supported ERC20 tokens), the token name,
/// amount, recipient, total and fee are shown. The contract is also shown if its symbol is ambiguous.
///
/// If the ERC20 token is unknown, only the contract, recipient and fee can be shown. The token name
/// and amount are displayed as "unknown". The amount is not known because we don't know the number
/// of decimal places (specified in the ERC20 contract).
async fn verify_erc20_transaction(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
    params: &Params,
    erc20_recipient: [u8; 20],
    erc20_value: BigUint,
    payment_request: Option<&pb::BtcPaymentRequestRequest>,
) -> Result<(), Error> {
    let contract = parse_recipient(request.recipient())?;
    let erc20_params = erc20_params::get(params.chain_id, contract);
    let recipient_address = super::address::from_pubkey_hash(&erc20_recipient, request.case()?);

    // Payment requests only support tokens whose metadata is stored locally.
    if payment_request.is_some() && erc20_params.is_none() {
        return Err(Error::InvalidInput);
    }

    // Only the firmware registry can establish an unambiguous token identity.
    // Unknown tokens and colliding symbols require the full contract address.
    if erc20_params
        .as_ref()
        .is_none_or(erc20_params::Params::unit_is_ambiguous)
    {
        let contract_address = super::address::from_pubkey_hash(&contract, request.case()?);
        let contract_address_display = super::address::format_display_address(&contract_address);
        let title = crate::tr!(hal, "Token\ncontract");
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &contract_address_display,
                scrollable: true,
                kind: ConfirmKind::Address,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;
    }

    if let Some(payment_request) = payment_request {
        let token_params = erc20_params.ok_or(Error::InvalidInput)?;
        let displayed_source_amount = Amount {
            unit: &token_params.unit,
            decimals: token_params.decimals as _,
            value: erc20_value.clone(),
        }
        .format();

        // For ERC20 transfers, the tx recipient is the token contract. The
        // actual swap deposit address is the decoded `transfer(...)` recipient.
        verify_payment_request_recipient(
            hal,
            params,
            request.keypath(),
            payment_request,
            &displayed_source_amount,
            &erc20_value,
            &recipient_address,
        )
        .await?;
        verify_erc20_total_fee(hal, request, params, &displayed_source_amount).await?;
        return Ok(());
    }

    let recipient_address_display = super::address::format_display_address(&recipient_address);
    let (formatted_value, formatted_total) = match erc20_params {
        Some(erc20_params) => {
            let value = Amount {
                unit: &erc20_params.unit,
                decimals: erc20_params.decimals as _,
                value: erc20_value,
            }
            .format();

            // ERC20 token: fee has a different unit (ETH), so the total is just the value again.
            (value.clone(), value.clone())
        }
        None => (
            crate::tr!(hal, "Unknown token").into_owned(),
            crate::tr!(hal, "Unknown amount").into_owned(),
        ),
    };
    hal.ui()
        .verify_recipient_address(None, &recipient_address_display, &formatted_value)
        .await?;
    verify_erc20_total_fee(hal, request, params, &formatted_total).await?;
    Ok(())
}

/// Verifies a standard ETH transaction, meaning that the data field is empty or has unknown
/// contents.
///
/// If the data field is not empty, it will be shown for confirmation as a hex string. This is for
/// experts that know the expected encoding of a smart contract invocation.
///
/// The transacted value, recipient address, total and fee are confirmed.
async fn verify_standard_transaction(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
    params: &Params,
    payment_request: Option<&pb::BtcPaymentRequestRequest>,
) -> Result<Option<[u8; 32]>, Error> {
    let recipient = parse_recipient(request.recipient())?;

    let data_length = request.data_length();

    if let Some(payment_request) = payment_request {
        if !request.data().is_empty() || data_length > 0 {
            return Err(Error::InvalidInput);
        }

        let address = super::address::from_pubkey_hash(&recipient, request.case()?);
        let amount_value = BigUint::from_bytes_be(request.value());
        let displayed_source_amount = Amount {
            unit: params.unit,
            decimals: WEI_DECIMALS,
            value: amount_value.clone(),
        }
        .format();

        // Native ETH transfers encode the real deposit address directly in the
        // tx recipient field.
        verify_payment_request_recipient(
            hal,
            params,
            request.keypath(),
            payment_request,
            &displayed_source_amount,
            &amount_value,
            &address,
        )
        .await?;
        verify_standard_total_fee(hal, request, params, &amount_value).await?;
        return Ok(None);
    }

    let mut prepared_streaming_data = None;
    if !request.data().is_empty() || data_length > 0 {
        let title = crate::tr!(hal, "Unknown\ncontract");
        let body = if data_length > 0 {
            crate::tr!(
                hal,
                "You are signing a\ncontract interaction\nwith large data."
            )
        } else {
            crate::tr!(hal, "You will be shown\nthe raw\ntransaction data.")
        };
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &body,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;
        let title = crate::tr!(hal, "Unknown\ncontract");
        let body = if data_length > 0 {
            crate::tr!(
                hal,
                "Only proceed if you\nfully understand\nthe risks involved."
            )
        } else {
            crate::tr!(
                hal,
                "Only proceed if you\nunderstand exactly\nwhat the data means."
            )
        };
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &body,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;

        let (display_size, body) = if data_length > 0 {
            let prepared = prepare_streaming_standard_data(hal, params.chain_id, request).await?;
            let display_size = prepared.display_size;
            let body = prepared.body.clone();
            prepared_streaming_data = Some(prepared);
            (display_size, body)
        } else {
            (request.data().len(), hex::encode(request.data()))
        };
        let title = crate::tr!(hal, "Transaction\ndata");
        confirm::confirm_value(
            hal,
            &ConfirmParams {
                title: &title,
                body: &body,
                scrollable: true,
                display_size,
                accept_is_nextarrow: true,
                ..Default::default()
            },
        )
        .await?;
    }

    let address = super::address::from_pubkey_hash(&recipient, request.case()?);
    let address_display = super::address::format_display_address(&address);
    let amount = Amount {
        unit: params.unit,
        decimals: WEI_DECIMALS,
        value: BigUint::from_bytes_be(request.value()),
    };
    hal.ui()
        .verify_recipient_address(None, &address_display, &amount.format())
        .await?;

    verify_standard_total_fee(hal, request, params, &amount.value).await?;
    Ok(prepared_streaming_data.map(|prepared| prepared.hash))
}

pub async fn _process(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
) -> Result<Response, Error> {
    let params =
        super::params::get_and_warn_unknown(hal, request.coin()?, request.chain_id()).await?;

    if !super::keypath::is_valid_keypath_address(request.keypath()) {
        return Err(Error::InvalidInput);
    }
    super::keypath::warn_unusual_keypath(hal, &params, params.name, request.keypath()).await?;

    // Show chain confirmation only for known networks
    if super::params::is_known_network(request.coin()?, request.chain_id()) {
        let body = crate::tr_format!(hal, "Sign transaction on\n\n{}", &[params.name]);
        hal.ui()
            .confirm(&ConfirmParams {
                body: &body,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;
    }

    // Size limits.
    if request.nonce().len() > 16
        || request.gas_limit().len() > 16
        || request.value().len() > 32
        || request.data().len() > MAX_NONSTREAMING_DATA_LENGTH
        || request.data_length() > MAX_STREAMING_DATA_LENGTH
        || (request.data_length() > 0
            && request.data_length() <= MAX_NONSTREAMING_DATA_LENGTH as u32)
    {
        return Err(Error::InvalidInput);
    }

    // Can't use both inline data and streaming at the same time.
    if request.data_length() > 0 && !request.data().is_empty() {
        return Err(Error::InvalidInput);
    }

    // No zero prefix in the big endian numbers.
    if let [0, ..] = request.nonce()[..] {
        return Err(Error::InvalidInput);
    }
    if let [0, ..] = request.gas_limit()[..] {
        return Err(Error::InvalidInput);
    }
    if let [0, ..] = request.value()[..] {
        return Err(Error::InvalidInput);
    }

    // size and zero prefix checks for legacy and eip1559 transactions
    match request {
        Transaction::Legacy(legacy) => {
            if let [0, ..] = &legacy.gas_price[..] {
                return Err(Error::InvalidInput);
            }
            if legacy.gas_price.len() > 16 {
                return Err(Error::InvalidInput);
            }
        }
        Transaction::Eip1559(eip1559) => {
            if let [0, ..] = &eip1559.max_priority_fee_per_gas[..] {
                return Err(Error::InvalidInput);
            }
            if let [0, ..] = &eip1559.max_fee_per_gas[..] {
                return Err(Error::InvalidInput);
            }
            if eip1559.max_priority_fee_per_gas.len() > 16 || eip1559.max_fee_per_gas.len() > 16 {
                return Err(Error::InvalidInput);
            }
        }
    }

    let recipient = parse_recipient(request.recipient())?;
    if recipient == [0; 20] {
        // Reserved for contract creation.
        return Err(Error::InvalidInput);
    }

    // A payment request only changes how the recipient/source
    // asset is verified within the existing ETH/ERC20 flows.
    let payment_request = match request {
        Transaction::Eip1559(eip1559) => eip1559.payment_request.as_ref(),
        Transaction::Legacy(_) => None,
    };
    let erc20_transfer = parse_erc20(request);
    let precomputed_standard_hash;
    if let Some((erc20_recipient, erc20_value)) = erc20_transfer {
        verify_erc20_transaction(
            hal,
            request,
            &params,
            erc20_recipient,
            erc20_value,
            payment_request,
        )
        .await?;
        precomputed_standard_hash = None;
    } else {
        precomputed_standard_hash =
            verify_standard_transaction(hal, request, &params, payment_request).await?;
    }
    let status = crate::tr!(hal, "Transaction\nconfirmed");
    hal.ui().status(&status, true).await;

    let hash: [u8; 32] = match precomputed_standard_hash {
        Some(hash) => hash,
        None => match request {
            Transaction::Legacy(legacy) => hash_legacy(params.chain_id, legacy).await?,
            Transaction::Eip1559(eip1559) => hash_eip1559(eip1559).await?,
        },
    };

    let host_nonce = match request.host_nonce_commitment() {
        // Engage in the anti-klepto protocol if the host sends a host nonce commitment.
        Some(pb::AntiKleptoHostNonceCommitment { commitment }) => {
            let signer_commitment = crate::secp256k1::secp256k1_nonce_commit(
                keystore::secp256k1_get_private_key(hal, request.keypath())
                    .await?
                    .as_slice()
                    .try_into()
                    .unwrap(),
                &hash,
                commitment
                    .as_slice()
                    .try_into()
                    .or(Err(Error::InvalidInput))?,
            )?;

            // Send signer commitment to host and wait for the host nonce from the host.
            super::antiklepto_get_host_nonce(signer_commitment).await?
        }

        // Return the signature directly without the anti-klepto protocol for backwards
        // compatibility. Preserve the historical zero-contribution S2C signature; this differs
        // from plain RFC6979 and does not provide anti-klepto protection.
        None => [0; 32],
    };
    let sign_result = crate::secp256k1::secp256k1_sign(
        keystore::secp256k1_get_private_key(hal, request.keypath())
            .await?
            .as_slice()
            .try_into()
            .unwrap(),
        &hash,
        Some(&host_nonce),
    )?;
    let mut signature: Vec<u8> = sign_result.signature.to_vec();
    signature.push(sign_result.recid);

    Ok(Response::Sign(pb::EthSignResponse { signature }))
}

/// Verify and sign an Ethereum transaction.
pub async fn process(
    hal: &mut impl crate::hal::Hal,
    request: &Transaction<'_>,
) -> Result<Response, Error> {
    let result = _process(hal, request).await;
    if let Err(Error::UserAbort) = result {
        let status = crate::tr!(hal, "Transaction\ncanceled");
        hal.ui().status(&status, false).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;
    use crate::keystore::testing::mock_unlocked;
    use crate::workflow::confirm::MAX_CONFIRM_BODY_SIZE;
    use alloc::boxed::Box;
    use util::bip32::HARDENED;

    use super::super::super::payment_request;
    use super::super::address;
    use super::super::sighash::tests::{
        clear_chunk_responder, setup_chunk_responder, setup_counting_chunk_responder,
    };

    fn assert_progress_screen(mock_hal: &TestingHal<'_>, expected_values: &[(u32, u32)]) {
        let progress_screens = mock_hal.ui.progress_screens();
        assert_eq!(progress_screens.len(), 1);
        assert_eq!(progress_screens[0].title, "Loading data...");
        assert_eq!(progress_screens[0].values.as_slice(), expected_values);
    }

    // Base payment request fixture for ETH-side swap tests.
    fn make_eth_swap_payment_request() -> pb::BtcPaymentRequestRequest {
        use pb::btc_payment_request_request::{Memo, memo};

        let mut request = pb::BtcPaymentRequestRequest {
            recipient_name: "Test Merchant".into(),
            memos: vec![pb::btc_payment_request_request::Memo {
                memo: Some(pb::btc_payment_request_request::memo::Memo::CoinPurchaseMemo(
                    pb::btc_payment_request_request::memo::CoinPurchaseMemo {
                        coin_type: 60,
                        amount: "0.25 ETH".into(),
                        address: "0x773A77b9D32589be03f9132AF759e294f7851be9".into(),
                        address_derivation: Some(
                            pb::btc_payment_request_request::memo::coin_purchase_memo::AddressDerivation::Eth(
                                pb::btc_payment_request_request::memo::coin_purchase_memo::EthAddressDerivation {
                                    keypath: vec![
                                        44 + HARDENED,
                                        60 + HARDENED,
                                        0 + HARDENED,
                                        0,
                                        0,
                                    ],
                                },
                            ),
                        ),
                    },
                )),
            }],
            nonce: vec![],
            total_amount: 0,
            signature: vec![],
        };
        request.memos.push(Memo {
            memo: Some(memo::Memo::RefundMemo(memo::RefundMemo {
                address: "0x773A77b9D32589be03f9132AF759e294f7851be9".into(),
                address_derivation: Some(memo::refund_memo::AddressDerivation::Eth(
                    memo::coin_purchase_memo::EthAddressDerivation {
                        keypath: vec![44 + HARDENED, 60 + HARDENED, HARDENED, 0, 0],
                    },
                )),
            })),
        });
        request
    }

    #[test]
    fn test_parse_fee_matches_biguint_multiplication() {
        let params = Params {
            coin: Some(pb::EthCoin::Eth),
            chain_id: 1,
            bip44_coin: 60 + HARDENED,
            name: "Ethereum",
            unit: "ETH",
        };
        // Pair zero, one, mixed-byte values, and the largest allowed 128-bit value
        // to exercise byte order, zero bytes, and carries in both operands.
        let operands: &[&[u8]] = &[
            &[],
            &hex!("01"),
            &hex!("010002"),
            &hex!("0123456789abcdef0123456789abcdef"),
            &[0xff; 16],
        ];
        for price in operands {
            for limit in operands {
                let expected = BigUint::from_bytes_be(price) * BigUint::from_bytes_be(limit);
                let legacy = pb::EthSignRequest {
                    gas_price: price.to_vec(),
                    gas_limit: limit.to_vec(),
                    ..Default::default()
                };
                let eip1559 = pb::EthSignEip1559Request {
                    max_fee_per_gas: price.to_vec(),
                    max_priority_fee_per_gas: vec![1],
                    gas_limit: limit.to_vec(),
                    ..Default::default()
                };
                for request in [Transaction::Legacy(&legacy), Transaction::Eip1559(&eip1559)] {
                    assert_eq!(
                        parse_fee(&request, &params).value,
                        expected,
                        "price={price:02x?}, limit={limit:02x?}"
                    );
                }
            }
        }
    }

    #[test]
    pub fn test_parse_recipient() {
        assert_eq!(
            parse_recipient(b"01234567890123456789"),
            Ok(*b"01234567890123456789"),
        );

        assert_eq!(
            parse_recipient(b"0123456789012345678"),
            Err(Error::InvalidInput),
        );
        assert_eq!(
            parse_recipient(b"012345678901234567890"),
            Err(Error::InvalidInput),
        );
    }

    #[test]
    pub fn test_parse_erc20() {
        let valid_data = hex!(
            "a9059cbb0000000000000000000000006162636465666768696a6b6c6d6e6f707172737400000000000000000000000000000000000000000000000000000055000000ff"
        );
        assert_eq!(
            parse_erc20(&Transaction::Legacy(&pb::EthSignRequest {
                data: valid_data.to_vec(),
                ..Default::default()
            })),
            Some((*b"abcdefghijklmnopqrst", 365072220415u64.into()))
        );

        // ETH value must be 0 when transacting ERC20.
        assert!(
            parse_erc20(&Transaction::Legacy(&pb::EthSignRequest {
                value: vec![0],
                data: valid_data.to_vec(),
                ..Default::default()
            }))
            .is_none()
        );

        // Invalid method (first byte)
        let invalid_data = hex!(
            "a8059cbb0000000000000000000000006162636465666768696a6b6c6d6e6f707172737400000000000000000000000000000000000000000000000000000000000000ff"
        );
        assert!(
            parse_erc20(&Transaction::Legacy(&pb::EthSignRequest {
                data: invalid_data.to_vec(),
                ..Default::default()
            }))
            .is_none()
        );

        // Recipient too long (not zero padded)
        let invalid_data = hex!(
            "a9059cbb0000000000000000000000626162636465666768696a6b6c6d6e6f707172737400000000000000000000000000000000000000000000000000000000000000ff"
        );
        assert!(
            parse_erc20(&Transaction::Legacy(&pb::EthSignRequest {
                data: invalid_data.to_vec(),
                ..Default::default()
            }))
            .is_none()
        );

        // Value can't be zero
        let invalid_data = hex!(
            "a9059cbb0000000000000000000000006162636465666768696a6b6c6d6e6f70717273740000000000000000000000000000000000000000000000000000000000000000"
        );
        assert!(
            parse_erc20(&Transaction::Legacy(&pb::EthSignRequest {
                data: invalid_data.to_vec(),
                ..Default::default()
            }))
            .is_none()
        );
    }

    /// Standard ETH transaction with no data field.
    #[async_test::test]
    pub async fn test_process_standard_transaction() {
        struct TestCase {
            keypath: [u32; 5],
            legacy_chain_id: u64,
            chain_id: u64,
            name: &'static str,
            unit: &'static str,
            legacy_signature: [u8; 65],
            eip1559_signature: [u8; 65],
        }

        for test in [
            TestCase {
                keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0],
                legacy_chain_id: 0,
                chain_id: 1,
                name: "Ethereum",
                unit: "ETH",
                legacy_signature: hex!(
                    "c3ae24c167e216cfb75c72b5e03ef97acc2b607f3acf63865f80960f76f656470f8e23f1d2788fb0070e28c2a5c8aaf15b5dbf30b40907ff6c5068fdcbc11a2d00"
                ),
                eip1559_signature: hex!(
                    "289111770dc067895780de3e9b30454e331ba6661f046e9e26431576d7f08a496ffe6deffb07dd8d4713d8c523b6c33b53dd6ef2dc9c394d6e21f64307d2bcf001"
                ),
            },
            TestCase {
                keypath: [45 + HARDENED, 60, 0, 0, 0],
                legacy_chain_id: 1,
                chain_id: 1,
                name: "Ethereum",
                unit: "ETH",
                legacy_signature: hex!(
                    "e8b385d7fd1db48a67a898b9c5fadebd44440fc1e6abcdcf3507afd72e70c88f4e41577564cf2722e6dbe4f074d3c89b4bdd17d52c96f4723cf7ce294f521edf01"
                ),
                eip1559_signature: hex!(
                    "1baec5c318f43930bf71007351091db91700a277c89397a89af9d28c6e1932c4774de15b5fef804ed72f35bced6612bfecadfbbf4f23d33ca5f37154e61eb43201"
                ),
            },
            TestCase {
                keypath: [45 + HARDENED, 1, 0, 0, 0],
                legacy_chain_id: 11155111,
                chain_id: 11155111,
                name: "Sepolia",
                unit: "SEPETH",
                legacy_signature: hex!(
                    "3183003149766f76acf1760e5e194ecc79f6e09607036e2caf307f65d3494cdd1b667715ee709acc84c9714ad552b6fe753fb4e1ef9b4570b22b49c719f3a02501"
                ),
                eip1559_signature: hex!(
                    "6bbc5d9e398a5a8ab0d42d54e58190106375f9d075724f9eb86adee84a2e2bea0de450ddaba54772a19e527290188cf9e8e4617051dfcda576b4ba17f4ab528e01"
                ),
            },
        ] {
            mock_unlocked();
            let expected_screens = vec![
                Screen::Confirm {
                    title: "".into(),
                    body: format!("Sign transaction on\n\n{}", test.name),
                    longtouch: false,
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: format!("0.530564 {}", test.unit),
                },
                Screen::TotalFee {
                    total: format!("0.53069 {}", test.unit),
                    fee: format!("0.000126 {}", test.unit),
                    longtouch: true,
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true,
                },
            ];
            let legacy = pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: test.keypath.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                gas_price: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: test.legacy_chain_id,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            };
            let eip1559 = pb::EthSignEip1559Request {
                keypath: test.keypath.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                max_priority_fee_per_gas: b"".to_vec(),
                max_fee_per_gas: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: test.chain_id,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
                payment_request: None,
            };
            for (request, expected_signature) in [
                (Transaction::Legacy(&legacy), test.legacy_signature),
                (Transaction::Eip1559(&eip1559), test.eip1559_signature),
            ] {
                let mut mock_hal = TestingHal::new();
                assert_eq!(
                    process(&mut mock_hal, &request).await,
                    Ok(Response::Sign(pb::EthSignResponse {
                        signature: expected_signature.to_vec(),
                    }))
                );
                assert_eq!(mock_hal.ui.screens, expected_screens);
            }
        }
    }

    #[async_test::test]
    async fn test_process_eip1559_antiklepto() {
        mock_unlocked();
        let host_nonce = [1; 32];
        let request = pb::EthSignEip1559Request {
            keypath: vec![44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0],
            nonce: hex!("1fdc").to_vec(),
            max_fee_per_gas: hex!("0165a0bc00").to_vec(),
            gas_limit: hex!("5208").to_vec(),
            recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
            value: hex!("075cf1259e9c4000").to_vec(),
            host_nonce_commitment: Some(pb::AntiKleptoHostNonceCommitment {
                commitment: bitbox_secp256k1::ecdsa_anti_exfil_host_commit(
                    crate::secp256k1::SECP256K1,
                    &host_nonce,
                )
                .unwrap(),
            }),
            chain_id: 1,
            ..Default::default()
        };
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() = Some(Box::new(move |response| {
            let pb::response::Response::Eth(pb::EthResponse {
                response: Some(Response::AntikleptoSignerCommitment(signer)),
            }) = response
            else {
                panic!("expected anti-klepto signer commitment");
            };
            assert_eq!(
                signer.commitment,
                hex!("024777780cbf370e59bf365382a7788b5c6737ba04e9cd5afbd58b0df001858b56")
            );
            Ok(pb::request::Request::Eth(pb::EthRequest {
                request: Some(pb::eth_request::Request::AntikleptoSignature(
                    pb::AntiKleptoSignatureRequest {
                        host_nonce: host_nonce.to_vec(),
                    },
                )),
            }))
        }));

        let result = process(&mut TestingHal::new(), &Transaction::Eip1559(&request)).await;
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() = None;
        assert_eq!(
            result,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("0e2b31760cb0fdc5e5dff3cb1bd110911ac2b66c4974f35addf39594aaf304457f4cc1809aa33733adeeaf2a1bec2e7cc9090a0889965fc121f9c32f745a2a3e01").to_vec(),
            }))
        );
    }

    /// Test a transaction with an unusually high fee.
    #[async_test::test]
    async fn test_high_fee_warning() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();

        let mut mock_hal = TestingHal::new();
        assert!(
            process(
                &mut mock_hal,
                &Transaction::Legacy(&pb::EthSignRequest {
                    coin: pb::EthCoin::Eth as _,
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("1fdc").to_vec(),
                    // fee=gas_price*gas_limit=63713280000000000
                    gas_price: hex!("0165a0bc0000").to_vec(),
                    gas_limit: hex!("a208").to_vec(),
                    recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                    // 530564000000000000
                    value: hex!("075cf1259e9c4000").to_vec(),
                    data: b"".to_vec(),
                    host_nonce_commitment: None,
                    chain_id: 0,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 0,
                })
            )
            .await
            .is_ok()
        );

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nEthereum".into(),
                    longtouch: false,
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 ETH".into(),
                },
                Screen::TotalFee {
                    total: "0.59427728 ETH".into(),
                    fee: "0.06371328 ETH".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "High fee".into(),
                    body: "Fee is 12.0%\nof the send amount.\nProceed?".into(),
                    longtouch: true,
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true,
                },
            ]
        );
    }

    /// Test an EIP-1559 transaction with an unusually high fee.
    #[async_test::test]
    async fn test_high_fee_warning_eip1559() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert!(
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&pb::EthSignEip1559Request {
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("1fdc").to_vec(),
                    // fee=max_fee_per_gas*gas_limit=63713280000000000
                    max_priority_fee_per_gas: b"".to_vec(),
                    max_fee_per_gas: hex!("0165a0bc0000").to_vec(),
                    gas_limit: hex!("a208").to_vec(),
                    recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                    // 530564000000000000
                    value: hex!("075cf1259e9c4000").to_vec(),
                    data: b"".to_vec(),
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 0,
                    payment_request: None,
                })
            )
            .await
            .is_ok()
        );

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nEthereum".into(),
                    longtouch: false,
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 ETH".into(),
                },
                Screen::TotalFee {
                    total: "0.59427728 ETH".into(),
                    fee: "0.06371328 ETH".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "High fee".into(),
                    body: "Fee is 12.0%\nof the send amount.\nProceed?".into(),
                    longtouch: true,
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true,
                },
            ]
        );
    }

    /// Standard ETH transaction on an unusual keypath (Sepolia on mainnet keypath)
    #[async_test::test]
    pub async fn test_process_warn_unusual_keypath() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        process(
            &mut mock_hal,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                gas_price: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: 11155111,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            }),
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "Sepolia".into(),
                    body: "Warning: unusual keypath m/44'/60'/0'/0/0. Proceed only if you know what you are doing.".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nSepolia".into(),
                    longtouch: false,
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 SEPETH".into(),
                },
                Screen::TotalFee {
                    total: "0.53069 SEPETH".into(),
                    fee: "0.000126 SEPETH".into(),
                    longtouch: true,
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true,
                },
            ],
        );
    }

    /// Standard ETH transaction with an unknown data field.
    #[async_test::test]
    pub async fn test_process_standard_transaction_with_data() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                gas_price: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"foo bar".to_vec(),
                host_nonce_commitment: None,
                chain_id: 0,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("7d3f3713e3cf1082791d5c0fc68ec29eaff5e1ee8467a8ec547dc796e85a79042b7c01692fb72f5576ab50dcaa621ad1eeabd9975973b86256f40c6f8550ef4400")
                    .to_vec()
            }))
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nEthereum".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "You will be shown\nthe raw\ntransaction data.".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "Only proceed if you\nunderstand exactly\nwhat the data means.".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Transaction\ndata".into(),
                    body: "666f6f20626172".into(),
                    longtouch: false
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 ETH".into()
                },
                Screen::TotalFee {
                    total: "0.53069 ETH".into(),
                    fee: "0.000126 ETH".into(),
                    longtouch: true
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true
                }
            ]
        );
    }

    /// EIP-1559 ETH transaction with an unknown data field.
    #[async_test::test]
    pub async fn test_process_eip1559_transaction_with_data() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Eip1559(&pb::EthSignEip1559Request {
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                max_fee_per_gas: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"foo bar".to_vec(),
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
                payment_request: None,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("c5d9639a778a3415f63a11c03a58bede6b3cafff4f2ce6ea16411e76fba946f72166f09e313c07e78b7b1fff87450c4321170c02df2d36c44c3a021abf20546001")
                    .to_vec()
            }))
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nEthereum".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "You will be shown\nthe raw\ntransaction data.".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "Only proceed if you\nunderstand exactly\nwhat the data means.".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Transaction\ndata".into(),
                    body: "666f6f20626172".into(),
                    longtouch: false
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 ETH".into()
                },
                Screen::TotalFee {
                    total: "0.53069 ETH".into(),
                    fee: "0.000126 ETH".into(),
                    longtouch: true
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true
                }
            ]
        );
    }

    #[async_test::test]
    async fn test_process_eip1559_payment_request_invalid_contract_shape() {
        // Payment requests only support plain ETH transfers or standard ERC20 transfers.
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&pb::EthSignEip1559Request {
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("1fdc").to_vec(),
                    max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                    max_fee_per_gas: hex!("0165a0bc00").to_vec(),
                    gas_limit: hex!("5208").to_vec(),
                    recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                    value: hex!("075cf1259e9c4000").to_vec(),
                    data: b"foo bar".to_vec(),
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 0,
                    payment_request: Some(Default::default()),
                }),
            )
            .await,
            Err(Error::InvalidInput)
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            }]
        );
    }

    #[async_test::test]
    async fn test_process_eip1559_payment_request_plain_eth() {
        mock_unlocked();
        // Native ETH swaps use the tx recipient/value as the signed source-side output.
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        // 0.530564 ETH in wei
        let value = hex!("075cf1259e9c4000");
        // value serialized as 32-byte little endian
        let output_value = hex!("00409c9e25f15c07000000000000000000000000000000000000000000000000");
        // recipient address
        let output_address = address::from_pubkey_hash(
            &hex!("04f264cf34440313b4a0192a352814fbe927b885"),
            pb::EthAddressCase::Mixed,
        );
        let mut payment_request = make_eth_swap_payment_request();
        payment_request::tst_sign_payment_request_eth(
            60,
            &mut payment_request,
            &output_value,
            &output_address,
        );

        let expected_screens = vec![
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            },
            Screen::Recipient {
                recipient: "Test Merchant".into(),
                amount: "0.530564 ETH".into(),
            },
            Screen::Swap {
                title: "Swap".into(),
                from: "0.530564 ETH".into(),
                to: "0.25 ETH".into(),
            },
            Screen::TotalFee {
                total: "0.53069 ETH".into(),
                fee: "0.000126 ETH".into(),
                longtouch: true,
            },
            Screen::Status {
                body: "Transaction\nconfirmed".into(),
                success: true,
            },
        ];

        let mut request = pb::EthSignEip1559Request {
            keypath: KEYPATH.to_vec(),
            nonce: hex!("1fdc").to_vec(),
            max_priority_fee_per_gas: b"".to_vec(),
            max_fee_per_gas: hex!("0165a0bc00").to_vec(),
            gas_limit: hex!("5208").to_vec(),
            recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
            value: value.to_vec(),
            data: b"".to_vec(),
            host_nonce_commitment: None,
            chain_id: 1,
            address_case: pb::EthAddressCase::Mixed as _,
            data_length: 0,
            payment_request: Some(payment_request),
        };

        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&request),
            ).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("289111770dc067895780de3e9b30454e331ba6661f046e9e26431576d7f08a496ffe6deffb07dd8d4713d8c523b6c33b53dd6ef2dc9c394d6e21f64307d2bcf001")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);

        request.keypath[4] = 1;
        assert_eq!(
            process(&mut TestingHal::new(), &Transaction::Eip1559(&request)).await,
            Err(Error::InvalidInput)
        );
    }

    #[async_test::test]
    async fn test_process_eip1559_payment_request_known_erc20() {
        mock_unlocked();
        // Known ERC20 swaps decode the transfer recipient/amount and show the token unit.
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        // function selector + recipient address (left padded) + token amount
        let data = hex!(
            "a9059cbb000000000000000000000000e6ce0a092a99700cd4ccccbb1fedc39cf53e6330000000000000000000000000000000000000000000000000000000000365c040"
        );
        let output_value_be: [u8; 32] = data[36..68].try_into().unwrap();
        let output_value =
            payment_request::serialize_eth_output_value(&BigUint::from_bytes_be(&output_value_be))
                .unwrap();
        let output_address = address::from_pubkey_hash(
            &hex!("e6ce0a092a99700cd4ccccbb1fedc39cf53e6330"),
            pb::EthAddressCase::Mixed,
        );
        let mut payment_request = make_eth_swap_payment_request();
        payment_request::tst_sign_payment_request_eth(
            60,
            &mut payment_request,
            &output_value,
            &output_address,
        );

        let expected_screens = vec![
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            },
            Screen::Recipient {
                recipient: "Test Merchant".into(),
                amount: "57 USDT".into(),
            },
            Screen::Swap {
                title: "Swap".into(),
                from: "57 USDT".into(),
                to: "0.25 ETH".into(),
            },
            Screen::TotalFee {
                total: "57 USDT".into(),
                fee: "0.0012658164 ETH".into(),
                longtouch: true,
            },
            Screen::Status {
                body: "Transaction\nconfirmed".into(),
                success: true,
            },
        ];

        let mut request = pb::EthSignEip1559Request {
            keypath: KEYPATH.to_vec(),
            nonce: hex!("2367").to_vec(),
            max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
            max_fee_per_gas: hex!("027aca1a80").to_vec(),
            gas_limit: hex!("01d048").to_vec(),
            recipient: hex!("dac17f958d2ee523a2206206994597c13d831ec7").to_vec(),
            value: b"".to_vec(),
            data: data.to_vec(),
            host_nonce_commitment: None,
            chain_id: 1,
            address_case: pb::EthAddressCase::Mixed as _,
            data_length: 0,
            payment_request: Some(payment_request),
        };

        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&request),
            ).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("3162487880abdea1f352d9a4e3d56066f122f04ff112117c8ca3cd220f1666302dacd5e5e8da4cd39704e33443a9a7f32602d332bb52567c2e34aafe9ed48feb01")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);

        request.keypath[4] = 1;
        assert_eq!(
            process(&mut TestingHal::new(), &Transaction::Eip1559(&request)).await,
            Err(Error::InvalidInput)
        );
    }

    async fn erc20_transfer_screens(contract: [u8; 20], eip1559: bool, value: u64) -> Vec<Screen> {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let mut data = hex!(
            "a9059cbb000000000000000000000000e6ce0a092a99700cd4ccccbb1fedc39cf53e63300000000000000000000000000000000000000000000000000de0b6b3a7640000"
        );
        data[60..].copy_from_slice(&value.to_be_bytes());

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        if eip1559 {
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&pb::EthSignEip1559Request {
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("2367").to_vec(),
                    max_priority_fee_per_gas: b"".to_vec(),
                    max_fee_per_gas: hex!("3b9aca00").to_vec(),
                    gas_limit: hex!("5208").to_vec(),
                    recipient: contract.to_vec(),
                    value: b"".to_vec(),
                    data: data.to_vec(),
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 0,
                    payment_request: None,
                }),
            )
            .await
            .unwrap();
        } else {
            process(
                &mut mock_hal,
                &Transaction::Legacy(&pb::EthSignRequest {
                    coin: pb::EthCoin::Eth as _,
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("2367").to_vec(),
                    gas_price: hex!("3b9aca00").to_vec(),
                    gas_limit: hex!("5208").to_vec(),
                    recipient: contract.to_vec(),
                    value: b"".to_vec(),
                    data: data.to_vec(),
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 0,
                }),
            )
            .await
            .unwrap();
        }
        mock_hal.ui.screens
    }

    #[async_test::test]
    async fn test_process_erc20_contract_identity() {
        const KNOWN_UNI_A: [u8; 20] = hex!("e6877ea9c28fbdec631ffbc087956d0023a76bf2");
        const KNOWN_UNI_B: [u8; 20] = hex!("1f9840a85d5af5bf1d1762f925bdaddc4201f984");
        const KNOWN_UNI_8_DECIMALS: [u8; 20] = hex!("2730d6fdc86c95a74253beffaa8306b40fedecbb");
        const UNKNOWN_A: [u8; 20] = hex!("1111111111111111111111111111111111111111");
        const UNKNOWN_B: [u8; 20] = hex!("2222222222222222222222222222222222222222");

        for eip1559 in [false, true] {
            for (contract_a, contract_b, value_a, value_b, expected_amount, expected_total) in [
                (
                    KNOWN_UNI_A,
                    KNOWN_UNI_B,
                    10u64.pow(18),
                    10u64.pow(18),
                    "1 UNI",
                    "1 UNI",
                ),
                // Different raw amounts compensate for differing decimals, preserving the UI.
                (
                    KNOWN_UNI_B,
                    KNOWN_UNI_8_DECIMALS,
                    10u64.pow(18),
                    10u64.pow(8),
                    "1 UNI",
                    "1 UNI",
                ),
                (
                    UNKNOWN_A,
                    UNKNOWN_B,
                    10u64.pow(18),
                    10u64.pow(18),
                    "Unknown token",
                    "Unknown amount",
                ),
            ] {
                let screens_a = erc20_transfer_screens(contract_a, eip1559, value_a).await;
                let screens_b = erc20_transfer_screens(contract_b, eip1559, value_b).await;

                assert_eq!(screens_a[0], screens_b[0]);
                assert_ne!(screens_a[1], screens_b[1]);
                assert_eq!(screens_a[2..], screens_b[2..]);
                for (screens, contract) in [(&screens_a, contract_a), (&screens_b, contract_b)] {
                    assert_eq!(
                        screens[1],
                        Screen::Confirm {
                            title: "Token\ncontract".into(),
                            body: address::format_display_address(&address::from_pubkey_hash(
                                &contract,
                                pb::EthAddressCase::Mixed,
                            )),
                            longtouch: false,
                        }
                    );
                    assert!(matches!(
                        &screens[2],
                        Screen::Recipient { amount, .. } if amount == expected_amount
                    ));
                    assert!(matches!(
                        &screens[3],
                        Screen::TotalFee { total, .. } if total == expected_total
                    ));
                }
            }
        }
    }

    /// ERC20 transaction: recipient is an ERC20 contract address, and
    /// the data field contains an ERC20 transfer method invocation.
    #[async_test::test]
    pub async fn test_process_standard_erc20_transaction() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        let expected_screens = vec![
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            },
            Screen::Recipient {
                recipient: "0x E6CE 0a09 2A99 700C D4cc CcBb 1fED c39C f53E 6330".into(),
                amount: "57 USDT".into(),
            },
            Screen::TotalFee {
                total: "57 USDT".into(),
                fee: "0.0012658164 ETH".into(),
                longtouch: true,
            },
            Screen::Status {
                body: "Transaction\nconfirmed".into(),
                success: true,
            },
        ];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::RopstenEth as _, // ignored because chain_id > 0
                keypath: KEYPATH.to_vec(),
                nonce: hex!("2367").to_vec(),
                gas_price: hex!("027aca1a80").to_vec(),
                gas_limit: hex!("01d048").to_vec(),
                recipient: hex!("dac17f958d2ee523a2206206994597c13d831ec7").to_vec(),
                value: b"".to_vec(),
                data: hex!("a9059cbb000000000000000000000000e6ce0a092a99700cd4ccccbb1fedc39cf53e6330000000000000000000000000000000000000000000000000000000000365c040").to_vec(),
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("674e9a0170eee0ca8c406ec9a7df2e3a6bdd179cf69385800e1fd378e7cfb19c4d55162c547b04d1818e43901691aec988ef75cd67d9bb301d14902fd6e6929201")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);

        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Eip1559(&pb::EthSignEip1559Request {
                keypath: KEYPATH.to_vec(),
                nonce: hex!("2367").to_vec(),
                max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                max_fee_per_gas: hex!("027aca1a80").to_vec(),
                gas_limit: hex!("01d048").to_vec(),
                recipient: hex!("dac17f958d2ee523a2206206994597c13d831ec7").to_vec(),
                value: b"".to_vec(),
                data: hex!("a9059cbb000000000000000000000000e6ce0a092a99700cd4ccccbb1fedc39cf53e6330000000000000000000000000000000000000000000000000000000000365c040").to_vec(),
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
                payment_request: None,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("3162487880abdea1f352d9a4e3d56066f122f04ff112117c8ca3cd220f1666302dacd5e5e8da4cd39704e33443a9a7f32602d332bb52567c2e34aafe9ed48feb01")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);
    }

    /// An ERC20 transaction which is not in our list of supported ERC20 tokens.
    #[async_test::test]
    pub async fn test_process_standard_unknown_erc20_transaction() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        let expected_screens = vec![
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            },
            Screen::Confirm {
                title: "Token\ncontract".into(),
                body: address::format_display_address(&address::from_pubkey_hash(
                    &hex!("9c23d67aea7b95d80942e3836bcdf7e708a747c1"),
                    pb::EthAddressCase::Mixed,
                )),
                longtouch: false,
            },
            Screen::Recipient {
                recipient: "0x 857B 3D96 9eAc B775 a9f7 9cab c62E c4bB 1D1c d60e".into(),
                amount: "Unknown token".into(),
            },
            Screen::TotalFee {
                total: "Unknown amount".into(),
                fee: "0.000067973 ETH".into(),
                longtouch: true,
            },
            Screen::Status {
                body: "Transaction\nconfirmed".into(),
                success: true,
            },
        ];
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("b9").to_vec(),
                gas_price: hex!("3b9aca00").to_vec(),
                gas_limit: hex!("010985").to_vec(),
                recipient: hex!("9c23d67aea7b95d80942e3836bcdf7e708a747c1").to_vec(),
                value: b"".to_vec(),
                data: hex!("a9059cbb000000000000000000000000857b3d969eacb775a9f79cabc62ec4bb1d1cd60e000000000000000000000000000000000000000000000098a63cbeb859d027b0").to_vec(),
                host_nonce_commitment: None,
                chain_id: 0,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("ec6e530c8ee25434fc440e9ac0f888e9c63cf07ebcf1c2f8a83e2e8c39832c551512716f6e1a8b66ce3811a726bcb244664ef26f98ee35c0c9db4caab073985600")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);

        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Eip1559(&pb::EthSignEip1559Request {
                keypath: KEYPATH.to_vec(),
                nonce: hex!("b9").to_vec(),
                max_priority_fee_per_gas: b"".to_vec(),
                max_fee_per_gas: hex!("3b9aca00").to_vec(),
                gas_limit: hex!("010985").to_vec(),
                recipient: hex!("9c23d67aea7b95d80942e3836bcdf7e708a747c1").to_vec(),
                value: b"".to_vec(),
                data: hex!("a9059cbb000000000000000000000000857b3d969eacb775a9f79cabc62ec4bb1d1cd60e000000000000000000000000000000000000000000000098a63cbeb859d027b0").to_vec(),
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
                payment_request: None,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("8203d80b600dce8e77cdcb119d45db7f60d7ca34e7369140e92d93919221f85a0a119d2464dfab65833095c12763fed37c072feb29610e1437f388958d77562801")
                    .to_vec()
            }))
        );
        assert_eq!(mock_hal.ui.screens, expected_screens);
    }

    #[async_test::test]
    pub async fn test_process_unhappy() {
        let valid_request = pb::EthSignRequest {
            coin: pb::EthCoin::Eth as _,
            keypath: vec![44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0],
            nonce: hex!("1fdc").to_vec(),
            gas_price: hex!("0165a0bc00").to_vec(),
            gas_limit: hex!("5208").to_vec(),
            recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
            value: hex!("075cf1259e9c4000").to_vec(),
            data: b"".to_vec(),
            host_nonce_commitment: None,
            chain_id: 0,
            address_case: pb::EthAddressCase::Mixed as _,
            data_length: 0,
        };

        {
            // Check that the above is valid before making invalid variants.
            mock_unlocked();
            assert!(
                process(&mut TestingHal::new(), &Transaction::Legacy(&valid_request))
                    .await
                    .is_ok()
            );
        }

        {
            // invalid coin
            let mut invalid_request = valid_request.clone();
            invalid_request.coin = 100;
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // invalid keypath (wrong coin part).
            let mut invalid_request = valid_request.clone();
            invalid_request.keypath = vec![44 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 0];
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // invalid keypath (account too high).
            let mut invalid_request = valid_request.clone();
            invalid_request.keypath = vec![44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 100];
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // data too long
            let mut invalid_request = valid_request.clone();
            invalid_request.data = vec![0; 6145];
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            let mut invalid_request = valid_request.clone();
            invalid_request.data_length = 1_048_577;
            *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() =
                Some(Box::new(|_| panic!("oversized transaction requested data")));
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
            clear_chunk_responder();
        }

        {
            // recipient too long
            let mut invalid_request = valid_request.clone();
            invalid_request.recipient = vec![b'a'; 21];
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // recipient has the right size, but is all zeroes
            let mut invalid_request = valid_request.clone();
            invalid_request.recipient = vec![0; 20];
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Legacy(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // User rejects first, second or third screen.
            for i in 0..3 {
                let mut mock_hal = TestingHal::new();
                mock_hal.ui.abort_nth(i);
                assert_eq!(
                    process(&mut mock_hal, &Transaction::Legacy(&valid_request)).await,
                    Err(Error::UserAbort)
                );
                let mut expected_screens = [
                    Screen::Confirm {
                        title: "".into(),
                        body: "Sign transaction on\n\nEthereum".into(),
                        longtouch: false,
                    },
                    Screen::Recipient {
                        recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                        amount: "0.530564 ETH".into(),
                    },
                    Screen::TotalFee {
                        total: "0.53069 ETH".into(),
                        fee: "0.000126 ETH".into(),
                        longtouch: true,
                    },
                ][..i + 1]
                    .to_vec();
                expected_screens.push(Screen::Status {
                    body: "Transaction\ncanceled".into(),
                    success: false,
                });
                assert_eq!(mock_hal.ui.screens, expected_screens);
            }
        }

        {
            // Keystore locked.
            keystore::lock();
            assert_eq!(
                process(&mut TestingHal::new(), &Transaction::Legacy(&valid_request)).await,
                Err(Error::Generic)
            );
        }
    }

    #[async_test::test]
    pub async fn test_process_unhappy_eip1559() {
        let valid_request = pb::EthSignEip1559Request {
            keypath: vec![44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0],
            nonce: hex!("1fdc").to_vec(),
            max_priority_fee_per_gas: b"".to_vec(),
            max_fee_per_gas: hex!("0165a0bc00").to_vec(),
            gas_limit: hex!("5208").to_vec(),
            recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
            value: hex!("075cf1259e9c4000").to_vec(),
            data: b"".to_vec(),
            host_nonce_commitment: None,
            chain_id: 1,
            address_case: pb::EthAddressCase::Mixed as _,
            data_length: 0,
            payment_request: None,
        };

        {
            // Check that the above is valid before making invalid variants.
            mock_unlocked();
            assert!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Eip1559(&valid_request)
                )
                .await
                .is_ok()
            );
        }

        {
            let mut invalid_request = valid_request.clone();
            invalid_request.data_length = 1_048_577;
            *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() =
                Some(Box::new(|_| panic!("oversized transaction requested data")));
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Eip1559(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
            clear_chunk_responder();
        }

        {
            // invalid chain ID
            let mut invalid_request = valid_request.clone();
            invalid_request.chain_id = 0;
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Eip1559(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // max_fee_per_gas with leading zero byte
            let mut invalid_request = valid_request.clone();
            invalid_request.max_fee_per_gas = hex!("000165a0bc00").to_vec();
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Eip1559(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        {
            // max_priority_fee_per_gas with leading zero byte
            let mut invalid_request = valid_request.clone();
            invalid_request.max_priority_fee_per_gas = hex!("003b9aca00").to_vec();
            assert_eq!(
                process(
                    &mut TestingHal::new(),
                    &Transaction::Eip1559(&invalid_request)
                )
                .await,
                Err(Error::InvalidInput)
            );
        }
    }

    /// Unknown chain ID (network params not hardcoded in in the firmware).
    #[async_test::test]
    pub async fn test_process_unknown_network() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(&mut mock_hal, &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                gas_price: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: 12345,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            })).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("b1b6b34e15a0309ddc2603df4c4038ea8665ed85d3f2c81e7f1aa0254b2138720d601f4219fb29ab3d5ff776eae1be1526b467e2b0e630e8e634a4da4a822e3900").to_vec()
            }))
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "Warning".into(),
                    body: "Unknown network\nwith chain ID:\n12345".into(),
                    longtouch: false
                },
                Screen::Confirm {
                    title: "Warning".into(),
                    body: "Only proceed if\nyou recognize\nthis chain ID.".into(),
                    longtouch: false
                },
                Screen::Recipient {
                    recipient: "0x 04F2 64Cf 3444 0313 B4A0 192A 3528 14FB e927 b885".into(),
                    amount: "0.530564 ".into(),
                },
                Screen::TotalFee {
                    total: "0.53069 ".into(),
                    fee: "0.000126 ".into(),
                    longtouch: true
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true
                }
            ]
        );
    }

    /// Test that the chain confirmation screen appears for known non-mainnet networks.
    #[async_test::test]
    pub async fn test_chain_confirmation() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        // Test with Arbitrum (chain_id 42161)
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        process(
            &mut mock_hal,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                gas_price: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: 42161,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            }),
        )
        .await
        .unwrap();

        assert_eq!(
            mock_hal.ui.screens[0],
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nArbitrum One".into(),
                longtouch: false,
            }
        );
    }

    /// Test that EIP-1559 transactions also get the chain confirmation screen
    #[async_test::test]
    pub async fn test_chain_confirmation_for_eip1559() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];

        // Test with Polygon network (chain_id 137)
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        process(
            &mut mock_hal,
            &Transaction::Eip1559(&pb::EthSignEip1559Request {
                keypath: KEYPATH.to_vec(),
                nonce: hex!("1fdc").to_vec(),
                max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                max_fee_per_gas: hex!("0165a0bc00").to_vec(),
                gas_limit: hex!("5208").to_vec(),
                recipient: hex!("04f264cf34440313b4a0192a352814fbe927b885").to_vec(),
                value: hex!("075cf1259e9c4000").to_vec(),
                data: b"".to_vec(),
                host_nonce_commitment: None,
                chain_id: 137,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
                payment_request: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            mock_hal.ui.screens[0],
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nPolygon".into(),
                longtouch: false,
            }
        );
    }

    #[async_test::test]
    pub async fn test_process_streaming_below_threshold_rejected_legacy() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..4000u32).map(|i| (i % 256) as u8).collect();

        mock_unlocked();
        let mut mock_hal_nonstreaming = TestingHal::new();
        let nonstreaming_result = process(
            &mut mock_hal_nonstreaming,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                gas_price: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: test_data.clone(),
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            }),
        )
        .await;

        setup_chunk_responder(test_data.clone());
        mock_unlocked();
        let mut mock_hal_streaming = TestingHal::new();
        let streaming_result = process(
            &mut mock_hal_streaming,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                gas_price: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: vec![],
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 4000,
            }),
        )
        .await;
        clear_chunk_responder();

        assert!(nonstreaming_result.is_ok());
        assert_eq!(streaming_result, Err(Error::InvalidInput));
    }

    #[async_test::test]
    pub async fn test_nonstreaming_large_data_shows_warning_and_display_size() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..321u32).map(|i| (i % 256) as u8).collect();

        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        let result = process(
            &mut mock_hal,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                gas_price: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: test_data,
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 0,
            }),
        )
        .await;

        match result {
            Ok(Response::Sign(ref sig)) => assert_eq!(sig.signature.len(), 65),
            other => panic!("expected Ok(Sign), got {:?}", other),
        }
        assert_eq!(mock_hal.ui.confirm_display_sizes, vec![0, 0, 0, 0, 321]);
        assert_eq!(
            mock_hal.ui.screens[3],
            Screen::Confirm {
                title: "Warning".into(),
                body: "The next value is\ntoo large to display\nin full".into(),
                longtouch: false,
            }
        );
        match &mock_hal.ui.screens[4] {
            Screen::Confirm { title, body, .. } => {
                assert_eq!(title, "Transaction\ndata");
                assert!(body.len() > MAX_CONFIRM_BODY_SIZE);
            }
            _ => panic!("unexpected screen"),
        }
        assert!(mock_hal.ui.progress_screens().is_empty());
    }

    #[async_test::test]
    pub async fn test_streaming_large_data_legacy() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..10000u32).map(|i| (i % 256) as u8).collect();

        setup_chunk_responder(test_data);
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &Transaction::Legacy(&pb::EthSignRequest {
                    coin: pb::EthCoin::Eth as _,
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("01").to_vec(),
                    gas_price: hex!("04a817c800").to_vec(),
                    gas_limit: hex!("0f4240").to_vec(),
                    recipient: hex!("112233445566778899aabbccddeeff0011223344")
                        .to_vec(),
                    value: b"".to_vec(),
                    data: vec![],
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 10000,
                }),
            )
            .await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("f00a05084c540bb69b9d0d1e7783a0fe315ffc3ffdc0edc32a3d0e9d00f9d8a86c7b5c36fc136062adc1857e2edcf73eb75138d5390ed807b2cb0b90652fef2201")
                    .to_vec()
            }))
        );
        clear_chunk_responder();
        assert_progress_screen(
            &mock_hal,
            &[(4096, 10_000), (8192, 10_000), (10_000, 10_000)],
        );
        assert_eq!(mock_hal.ui.confirm_display_sizes, vec![0, 0, 0, 0, 10_000]);
        assert_eq!(
            mock_hal.ui.screens[0],
            Screen::Confirm {
                title: "".into(),
                body: "Sign transaction on\n\nEthereum".into(),
                longtouch: false,
            }
        );
        assert_eq!(
            mock_hal.ui.screens[1],
            Screen::Confirm {
                title: "Unknown\ncontract".into(),
                body: "You are signing a\ncontract interaction\nwith large data.".into(),
                longtouch: false,
            }
        );
        assert_eq!(
            mock_hal.ui.screens[2],
            Screen::Confirm {
                title: "Unknown\ncontract".into(),
                body: "Only proceed if you\nfully understand\nthe risks involved.".into(),
                longtouch: false,
            }
        );
        assert_eq!(
            mock_hal.ui.screens[3],
            Screen::Confirm {
                title: "Warning".into(),
                body: "The next value is\ntoo large to display\nin full".into(),
                longtouch: false,
            }
        );
        match &mock_hal.ui.screens[4] {
            Screen::Confirm { title, body, .. } => {
                assert_eq!(title, "Transaction\ndata");
                assert!(body.len() > MAX_CONFIRM_BODY_SIZE);
            }
            _ => panic!("unexpected screen"),
        }
        assert_eq!(
            mock_hal.ui.screens[5],
            Screen::Recipient {
                recipient: "0x 1122 3344 5566 7788 99Aa bbcC DDeE FF00 1122 3344".into(),
                amount: "0 ETH".into(),
            }
        );
        assert_eq!(
            mock_hal.ui.screens[6],
            Screen::TotalFee {
                total: "0.02 ETH".into(),
                fee: "0.02 ETH".into(),
                longtouch: true,
            }
        );
        assert_eq!(
            mock_hal.ui.screens[7],
            Screen::Status {
                body: "Transaction\nconfirmed".into(),
                success: true,
            }
        );
    }

    #[async_test::test]
    pub async fn test_process_streaming_at_threshold_rejected_legacy() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..MAX_NONSTREAMING_DATA_LENGTH as u32)
            .map(|i| (i % 256) as u8)
            .collect();

        setup_chunk_responder(test_data);
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        let result = process(
            &mut mock_hal,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                gas_price: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: vec![],
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: MAX_NONSTREAMING_DATA_LENGTH as u32,
            }),
        )
        .await;
        clear_chunk_responder();
        assert_eq!(result, Err(Error::InvalidInput));
    }

    #[async_test::test]
    pub async fn test_streaming_large_data_eip1559() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..12000u32).map(|i| (i % 256) as u8).collect();

        setup_chunk_responder(test_data);
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &Transaction::Eip1559(&pb::EthSignEip1559Request {
                    keypath: KEYPATH.to_vec(),
                    nonce: hex!("01").to_vec(),
                    max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                    max_fee_per_gas: hex!("04a817c800").to_vec(),
                    gas_limit: hex!("0f4240").to_vec(),
                    recipient: hex!("112233445566778899aabbccddeeff0011223344")
                        .to_vec(),
                    value: b"".to_vec(),
                    data: vec![],
                    host_nonce_commitment: None,
                    chain_id: 1,
                    address_case: pb::EthAddressCase::Mixed as _,
                    data_length: 12000,
                    payment_request: None,
                }),
            ).await,
            Ok(Response::Sign(pb::EthSignResponse {
                signature: hex!("dc853640b4a75390b5b59478c18b1fba135025bf40bb41d54f95d35628443e1900376e1be2916829be4cbb0d897cc69ad80987a57a489254d561dfd3071a0db101")
                    .to_vec()
            }))
        );
        clear_chunk_responder();
        assert_progress_screen(
            &mock_hal,
            &[(4096, 12_000), (8192, 12_000), (12_000, 12_000)],
        );
        assert_eq!(mock_hal.ui.confirm_display_sizes, vec![0, 0, 0, 0, 12_000]);
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "".into(),
                    body: "Sign transaction on\n\nEthereum".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "You are signing a\ncontract interaction\nwith large data.".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Unknown\ncontract".into(),
                    body: "Only proceed if you\nfully understand\nthe risks involved.".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Warning".into(),
                    body: "The next value is\ntoo large to display\nin full".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Transaction\ndata".into(),
                    body: "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9fa0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d8d9dadbdcdddedfe0e1e2e3e4e5e6e7e8e9eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeff000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f40".into(),
                    longtouch: false,
                },
                Screen::Recipient {
                    recipient: "0x 1122 3344 5566 7788 99Aa bbcC DDeE FF00 1122 3344".into(),
                    amount: "0 ETH".into(),
                },
                Screen::TotalFee {
                    total: "0.02 ETH".into(),
                    fee: "0.02 ETH".into(),
                    longtouch: true,
                },
                Screen::Status {
                    body: "Transaction\nconfirmed".into(),
                    success: true,
                },
            ]
        );
    }

    #[async_test::test]
    async fn test_streaming_large_data_legacy_chunk_request_count() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..1_048_576)
            .map(|i| ((i ^ (i >> 8) ^ (i >> 16)) & 0xff) as u8)
            .collect();

        let chunk_request_count = setup_counting_chunk_responder(test_data);
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        let result = process(
            &mut mock_hal,
            &Transaction::Legacy(&pb::EthSignRequest {
                coin: pb::EthCoin::Eth as _,
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                gas_price: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: vec![],
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 1_048_576,
            }),
        )
        .await;
        clear_chunk_responder();

        match result {
            Ok(Response::Sign(ref sig)) => assert_eq!(sig.signature.len(), 65),
            other => panic!("expected Ok(Sign), got {:?}", other),
        }
        assert_eq!(chunk_request_count.get(), 256);
    }

    #[async_test::test]
    async fn test_streaming_large_data_eip1559_chunk_request_count() {
        const KEYPATH: &[u32] = &[44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0];
        let test_data: Vec<u8> = (0..1_048_576)
            .map(|i| ((i ^ (i >> 8) ^ (i >> 16)) & 0xff) as u8)
            .collect();

        let chunk_request_count = setup_counting_chunk_responder(test_data);
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        let result = process(
            &mut mock_hal,
            &Transaction::Eip1559(&pb::EthSignEip1559Request {
                keypath: KEYPATH.to_vec(),
                nonce: hex!("01").to_vec(),
                max_priority_fee_per_gas: hex!("3b9aca00").to_vec(),
                max_fee_per_gas: hex!("04a817c800").to_vec(),
                gas_limit: hex!("0f4240").to_vec(),
                recipient: hex!("112233445566778899aabbccddeeff0011223344").to_vec(),
                value: b"".to_vec(),
                data: vec![],
                host_nonce_commitment: None,
                chain_id: 1,
                address_case: pb::EthAddressCase::Mixed as _,
                data_length: 1_048_576,
                payment_request: None,
            }),
        )
        .await;
        clear_chunk_responder();

        match result {
            Ok(Response::Sign(ref sig)) => assert_eq!(sig.signature.len(), 65),
            other => panic!("expected Ok(Sign), got {:?}", other),
        }
        assert_eq!(chunk_request_count.get(), 256);
    }
}
