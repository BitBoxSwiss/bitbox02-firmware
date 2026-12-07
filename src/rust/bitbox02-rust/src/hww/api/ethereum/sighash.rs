// SPDX-License-Identifier: Apache-2.0

use sha3::{Digest, Keccak256};

const RLP_SMALL_TAG: u8 = 0xc0;
const RLP_LARGE_TAG: u8 = 0xf7;

// Three length bytes cover the 1 MiB calldata limit and transaction overhead.
const MAX_ENCODED_TRANSACTION_SIZE: u32 = 0x00ff_ffff;

use core::future::Future;
use core::pin::Pin;

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::hal::ui::Progress;

use super::Error;

/// An async producer/generator of a bytes array. This is used to be able to accumulate the RLP hash
/// of the `data` field, which can be very large and has to be streamed in chunks in that case.
pub trait DataProducer {
    /// Returns the length of the data.
    fn len(&self) -> u32;
    /// Returns the first byte of the data.
    fn first_byte<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<u8, Error>> + 'a>>;
    /// Produces a chunk of the data. Returns `Ok(Some(data))` if data was available,
    /// `Ok(None)` when there are no more chunks, or `Err` on failure.
    fn next<'a>(&'a mut self)
    -> Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, Error>> + 'a>>;
}

pub struct ProgressProducer<'a, P: Progress> {
    producer: &'a mut dyn DataProducer,
    progress: &'a mut P,
    consumed: u32,
}

impl<'a, P: Progress> ProgressProducer<'a, P> {
    pub fn new(producer: &'a mut dyn DataProducer, progress: &'a mut P) -> Self {
        Self {
            producer,
            progress,
            consumed: 0,
        }
    }
}

impl<P: Progress> DataProducer for ProgressProducer<'_, P> {
    fn len(&self) -> u32 {
        self.producer.len()
    }

    fn first_byte<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<u8, Error>> + 'a>> {
        self.producer.first_byte()
    }

    fn next<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, Error>> + 'a>> {
        Box::pin(async move {
            let chunk = self.producer.next().await?;
            if let Some(chunk) = &chunk {
                let total = self.producer.len();
                self.consumed = self.consumed.saturating_add(chunk.len() as u32).min(total);
                if total > 0 {
                    self.progress.set_fraction(self.consumed, total);
                }
            }
            Ok(chunk)
        })
    }
}

pub struct Preview {
    cap: usize,
    bytes: Vec<u8>,
}

impl Preview {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            bytes: Vec::new(),
        }
    }

    fn capture(&mut self, chunk: &[u8]) {
        let remaining = self.cap.saturating_sub(self.bytes.len());
        if remaining == 0 {
            return;
        }
        let n = remaining.min(chunk.len());
        self.bytes.extend_from_slice(&chunk[..n]);
    }
}

pub enum ChunkingProducer<'a> {
    Inline {
        data: &'a [u8],
        consumed: bool,
        preview: Option<Preview>,
    },
    Host {
        total_length: u32,
        offset: u32,
        first_byte_cached: Option<u8>,
        preview: Option<Preview>,
    },
}

impl<'a> ChunkingProducer<'a> {
    pub fn from_data(data: &'a [u8]) -> Self {
        Self::Inline {
            data,
            consumed: false,
            preview: None,
        }
    }

    pub fn from_host(total_length: u32) -> Self {
        Self::Host {
            total_length,
            offset: 0,
            first_byte_cached: None,
            preview: None,
        }
    }

    pub fn with_preview(mut self, cap: usize) -> Self {
        match &mut self {
            Self::Inline { preview, .. } | Self::Host { preview, .. } => {
                *preview = Some(Preview::new(cap));
            }
        }
        self
    }

    pub fn preview(&self) -> &[u8] {
        match self {
            Self::Inline { preview, .. } | Self::Host { preview, .. } => preview
                .as_ref()
                .map_or(&[], |preview| preview.bytes.as_slice()),
        }
    }
}

impl DataProducer for ChunkingProducer<'_> {
    fn len(&self) -> u32 {
        match self {
            Self::Inline { data, .. } => data.len() as u32,
            Self::Host { total_length, .. } => *total_length,
        }
    }

    fn first_byte<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<u8, Error>> + 'a>> {
        Box::pin(async move {
            match self {
                Self::Inline { data, .. } => Ok(data[0]),
                Self::Host {
                    first_byte_cached: Some(b),
                    ..
                } => Ok(*b),
                Self::Host {
                    first_byte_cached, ..
                } => {
                    let response =
                        super::next_request(super::pb::eth_response::Response::DataRequestChunk(
                            super::pb::EthSignDataRequestChunkResponse {
                                offset: 0,
                                length: 1,
                            },
                        ))
                        .await?;
                    match response {
                        super::pb::eth_request::Request::DataResponseChunk(
                            super::pb::EthSignDataResponseChunkRequest { chunk },
                        ) => {
                            if chunk.len() != 1 {
                                return Err(Error::InvalidInput);
                            }
                            *first_byte_cached = Some(chunk[0]);
                            Ok(chunk[0])
                        }
                        _ => Err(Error::InvalidInput),
                    }
                }
            }
        })
    }

    fn next<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, Error>> + 'a>> {
        Box::pin(async move {
            match self {
                Self::Inline {
                    data,
                    consumed,
                    preview,
                } => {
                    if !*consumed {
                        *consumed = true;
                        let chunk = data.to_vec();
                        if let Some(preview) = preview {
                            preview.capture(&chunk);
                        }
                        Ok(Some(chunk))
                    } else {
                        Ok(None)
                    }
                }
                Self::Host {
                    total_length,
                    offset,
                    ..
                } if *offset >= *total_length => Ok(None),
                Self::Host {
                    total_length: 1,
                    offset,
                    first_byte_cached: Some(byte),
                    preview,
                } if *offset == 0 => {
                    *offset += 1;
                    let chunk = alloc::vec![*byte];
                    if let Some(preview) = preview {
                        preview.capture(&chunk);
                    }
                    Ok(Some(chunk))
                }
                Self::Host {
                    first_byte_cached: Some(_),
                    ..
                } => Err(Error::InvalidInput),
                Self::Host {
                    total_length,
                    offset,
                    first_byte_cached: None,
                    preview,
                } => {
                    const CHUNK_SIZE: u32 = 4096;
                    let remaining = *total_length - *offset;
                    let chunk_length = core::cmp::min(CHUNK_SIZE, remaining);

                    let response =
                        super::next_request(super::pb::eth_response::Response::DataRequestChunk(
                            super::pb::EthSignDataRequestChunkResponse {
                                offset: *offset,
                                length: chunk_length,
                            },
                        ))
                        .await?;

                    match response {
                        super::pb::eth_request::Request::DataResponseChunk(
                            super::pb::EthSignDataResponseChunkRequest { chunk },
                        ) => {
                            if chunk.len() as u32 != chunk_length {
                                return Err(Error::InvalidInput);
                            }

                            *offset += chunk.len() as u32;
                            if let Some(preview) = preview {
                                preview.capture(&chunk);
                            }
                            Ok(Some(chunk))
                        }
                        _ => Err(Error::InvalidInput),
                    }
                }
            }
        })
    }
}

pub struct ParamsLegacy<'a> {
    pub nonce: &'a [u8],
    pub gas_price: &'a [u8],
    pub gas_limit: &'a [u8],
    pub recipient: &'a [u8],
    pub value: &'a [u8],
    pub data: &'a mut dyn DataProducer,
    pub chain_id: u64,
}

pub struct ParamsEIP1559<'a> {
    pub chain_id: u64,
    pub nonce: &'a [u8],
    pub max_priority_fee_per_gas: &'a [u8],
    pub max_fee_per_gas: &'a [u8],
    pub gas_limit: &'a [u8],
    pub recipient: &'a [u8],
    pub value: &'a [u8],
    pub data: &'a mut dyn DataProducer,
}

trait Write {
    // Writes the given data to the writer.
    fn write(&mut self, data: &[u8]);
    // Same as `write`, but it writes all the data produced by the async data producer.
    async fn write_producer(&mut self, producer: &mut dyn DataProducer) -> Result<(), Error>;
}

struct Hasher(Keccak256);

impl Write for Hasher {
    fn write(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    async fn write_producer(&mut self, producer: &mut dyn DataProducer) -> Result<(), Error> {
        while let Some(data) = producer.next().await? {
            self.0.update(&data);
        }
        Ok(())
    }
}

struct Counter(u32);

impl Write for Counter {
    fn write(&mut self, data: &[u8]) {
        self.0 = self.0.saturating_add(u32::try_from(data.len()).unwrap());
    }

    async fn write_producer(&mut self, producer: &mut dyn DataProducer) -> Result<(), Error> {
        self.0 = self
            .0
            .checked_add(producer.len())
            .ok_or(Error::InvalidInput)?;
        Ok(())
    }
}

fn hash_header<W: Write>(writer: &mut W, small_tag: u8, large_tag: u8, len: u32) {
    // According to the RLP spec., buffer headers are encoded differently for lengths below and
    // above 55 (for >55, length of length is encoded).
    if len <= 55 {
        writer.write(&[small_tag + len as u8]);
    } else {
        let bytes = len.to_be_bytes();
        let bytes = &bytes[(len.leading_zeros() / 8) as usize..];
        writer.write(&[large_tag + bytes.len() as u8]);
        writer.write(bytes);
    }
}

fn hash_element<W: Write>(writer: &mut W, bytes: &[u8]) {
    // hash header
    let len = bytes.len();
    if len != 1 || bytes[0] > 0x7f {
        hash_header(writer, 0x80, 0xb7, len as _);
    }
    writer.write(bytes);
}

// Async version of `hash_element()` that streams the data to be hashed from the producer.
async fn hash_producer<W: Write>(
    writer: &mut W,
    producer: &mut dyn DataProducer,
) -> Result<(), Error> {
    // hash header
    let len = producer.len();
    if len != 1 || producer.first_byte().await? > 0x7f {
        hash_header(writer, 0x80, 0xb7, len);
    }
    writer.write_producer(producer).await
}

fn hash_u64<W: Write>(writer: &mut W, value: u64) {
    let bigendian = value.to_be_bytes();
    let mut stripped: &[u8] = bigendian.as_slice();
    while let [0, rest @ ..] = stripped {
        stripped = rest;
    }
    hash_element(writer, stripped)
}

async fn hash_params_legacy<W: Write>(
    writer: &mut W,
    params: &mut ParamsLegacy<'_>,
) -> Result<(), Error> {
    hash_element(writer, params.nonce);
    hash_element(writer, params.gas_price);
    hash_element(writer, params.gas_limit);
    hash_element(writer, params.recipient);
    hash_element(writer, params.value);
    hash_producer(writer, &mut *params.data).await?;
    {
        // EIP155, encodes <chainID><0><0>
        hash_u64(writer, params.chain_id);
        hash_u64(writer, 0);
        hash_u64(writer, 0);
    }
    Ok(())
}

async fn hash_params_eip1559<W: Write>(
    writer: &mut W,
    params: &mut ParamsEIP1559<'_>,
) -> Result<(), Error> {
    hash_u64(writer, params.chain_id);
    hash_element(writer, params.nonce);
    hash_element(writer, params.max_priority_fee_per_gas);
    hash_element(writer, params.max_fee_per_gas);
    hash_element(writer, params.gas_limit);
    hash_element(writer, params.recipient);
    hash_element(writer, params.value);
    hash_producer(writer, &mut *params.data).await?;
    hash_header(writer, RLP_SMALL_TAG, RLP_LARGE_TAG, 0); // access list not currently supported and hashed as empty list
    Ok(())
}

/// Computes the sighash of an Ethereum transaction, using the chain_id as described in EIP155.
/// `params` are the transaction data. nonce, gas_price, gas_limit, and value are big endian and are
/// not allowed to have leading zeros (unchecked).
///
/// See https://github.com/ethereum/wiki/wiki/RLP
pub async fn compute_legacy(params: &mut ParamsLegacy<'_>) -> Result<[u8; 32], Error> {
    // We hash [nonce, gas price, gas limit, recipient, value, data], RLP encoded.
    // The list length prefix is (0xc0 + length of the encoding of all elements).

    // 1) calculate length
    let mut counter = Counter(0);
    hash_params_legacy(&mut counter, params).await?;

    if counter.0 > MAX_ENCODED_TRANSACTION_SIZE {
        // Don't support bigger than this for now.
        return Err(Error::InvalidInput);
    }

    // 2) hash len and encoded tx elements
    let mut hasher = Hasher(Keccak256::new());
    hash_header(&mut hasher, RLP_SMALL_TAG, RLP_LARGE_TAG, counter.0);
    hash_params_legacy(&mut hasher, params).await?;
    Ok(hasher.0.finalize().into())
}

pub async fn compute_eip1559(params: &mut ParamsEIP1559<'_>) -> Result<[u8; 32], Error> {
    // https://eips.ethereum.org/EIPS/eip-1559
    // We hash [chain_id, nonce, max_priority_fee_per_gas, max_fee_per_gas, gas limit, recipient, value, data, access list]
    // RLP encoded. Prefixed with 0x02 for EIP1559 transaction type
    // The list length prefix is (0xc0 + length of the encoding of all elements).

    // 1) calculate length
    let mut counter = Counter(0);
    hash_params_eip1559(&mut counter, params).await?;

    if counter.0 > MAX_ENCODED_TRANSACTION_SIZE {
        // Don't support bigger than this for now.
        return Err(Error::InvalidInput);
    }

    // 2) hash len and encoded tx elements
    let mut hasher = Hasher(Keccak256::new());
    hasher.write(&[0x02]); // prefix the rlp encoding with transaction type before hashing
    hash_header(&mut hasher, RLP_SMALL_TAG, RLP_LARGE_TAG, counter.0);
    hash_params_eip1559(&mut hasher, params).await?;
    Ok(hasher.0.finalize().into())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    use alloc::boxed::Box;
    use alloc::rc::Rc;
    use alloc::string::String;
    use core::cell::Cell;
    use serde::Deserialize;

    pub fn setup_chunk_responder(data: Vec<u8>) {
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() = Some(Box::new(
            move |response: crate::pb::response::Response| match response {
                crate::pb::response::Response::Eth(crate::pb::EthResponse {
                    response: Some(super::super::pb::eth_response::Response::DataRequestChunk(req)),
                }) => {
                    let offset = req.offset as usize;
                    let length = req.length as usize;
                    let chunk = data[offset..offset + length].to_vec();
                    Ok(crate::pb::request::Request::Eth(crate::pb::EthRequest {
                        request: Some(super::super::pb::eth_request::Request::DataResponseChunk(
                            super::super::pb::EthSignDataResponseChunkRequest { chunk },
                        )),
                    }))
                }
                _ => panic!("unexpected response"),
            },
        ));
    }

    pub fn clear_chunk_responder() {
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() = None;
    }

    pub fn setup_counting_chunk_responder(data: Vec<u8>) -> Rc<Cell<usize>> {
        let count = Rc::new(Cell::new(0));
        let count_clone = count.clone();
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() = Some(Box::new(
            move |response: crate::pb::response::Response| match response {
                crate::pb::response::Response::Eth(crate::pb::EthResponse {
                    response: Some(super::super::pb::eth_response::Response::DataRequestChunk(req)),
                }) => {
                    count_clone.set(count_clone.get() + 1);
                    let offset = req.offset as usize;
                    let length = req.length as usize;
                    let chunk = data[offset..offset + length].to_vec();
                    Ok(crate::pb::request::Request::Eth(crate::pb::EthRequest {
                        request: Some(super::super::pb::eth_request::Request::DataResponseChunk(
                            super::super::pb::EthSignDataResponseChunkRequest { chunk },
                        )),
                    }))
                }
                _ => panic!("unexpected response"),
            },
        ));
        count
    }

    fn decode_hex(s: &str) -> Vec<u8> {
        hex::decode(s).unwrap()
    }

    #[derive(Debug, Deserialize)]
    struct Eip1559TestCase {
        chain_id: u64,
        nonce: String,
        max_priority_fee: String,
        max_fee_per_gas: String,
        gas_limit: String,
        recipient: String,
        value: String,
        data: String,
        expected_sighash: String,
    }

    #[derive(Debug, Deserialize)]
    struct LegacyTestCase {
        chain_id: u64,
        nonce: String,
        gas_price: String,
        gas_limit: String,
        recipient: String,
        value: String,
        data: String,
        expected_sighash: String,
    }

    const DATA_THRESHOLD: usize = 6144;

    #[async_test::test]
    async fn test_counter_length_overflow() {
        let mut counter = Counter(u32::MAX - 1);
        counter.write(&[0, 0]);
        assert_eq!(counter.0, u32::MAX);
        counter.write(&[0]);
        assert_eq!(counter.0, u32::MAX);
        assert_eq!(
            counter
                .write_producer(&mut ChunkingProducer::from_host(1))
                .await,
            Err(Error::InvalidInput),
        );

        let mut counter = Counter(10);
        counter
            .write_producer(&mut ChunkingProducer::from_host(u32::MAX - 10))
            .await
            .unwrap();
        assert_eq!(counter.0, u32::MAX);
        counter.write(&[0]);
        assert_eq!(counter.0, u32::MAX);
    }

    #[async_test::test]
    async fn test_compute_rejects_oversized_lengths() {
        *crate::hww::MOCK_NEXT_REQUEST.0.borrow_mut() =
            Some(Box::new(|_| panic!("oversized transaction requested data")));
        for data_length in [
            // Both transaction fixtures add 34 bytes of RLP overhead at this length.
            MAX_ENCODED_TRANSACTION_SIZE + 1 - 34,
            MAX_ENCODED_TRANSACTION_SIZE + 1,
            u32::MAX - 255,
            u32::MAX - 34,
            u32::MAX - 33,
            u32::MAX - 32,
            u32::MAX - 31,
            u32::MAX - 1,
            u32::MAX,
        ] {
            let mut producer = ChunkingProducer::from_host(data_length);
            assert_eq!(
                compute_legacy(&mut ParamsLegacy {
                    nonce: &[],
                    gas_price: &[2],
                    gas_limit: &[0x52, 0x08],
                    recipient: &[0x11; 20],
                    value: &[3],
                    data: &mut producer,
                    chain_id: 1,
                })
                .await,
                Err(Error::InvalidInput),
            );
            let mut producer = ChunkingProducer::from_host(data_length);
            assert_eq!(
                compute_eip1559(&mut ParamsEIP1559 {
                    chain_id: 1,
                    nonce: &[],
                    max_priority_fee_per_gas: &[1],
                    max_fee_per_gas: &[2],
                    gas_limit: &[0x52, 0x08],
                    recipient: &[0x11; 20],
                    value: &[3],
                    data: &mut producer,
                })
                .await,
                Err(Error::InvalidInput),
            );
        }
        clear_chunk_responder();
    }

    #[async_test::test]
    async fn test_compute_eip1559() {
        let json_data = include_str!("testdata/eip1559_tests.json");
        let tests: Vec<Eip1559TestCase> = serde_json::from_str(json_data).unwrap();

        for (i, test) in tests.iter().enumerate() {
            let nonce = decode_hex(&test.nonce);
            let max_priority_fee = decode_hex(&test.max_priority_fee);
            let max_fee_per_gas = decode_hex(&test.max_fee_per_gas);
            let gas_limit = decode_hex(&test.gas_limit);
            let recipient = decode_hex(&test.recipient);
            let value = decode_hex(&test.value);
            let data = decode_hex(&test.data);
            let expected_sighash: [u8; 32] = decode_hex(&test.expected_sighash).try_into().unwrap();

            if data.len() < DATA_THRESHOLD {
                let mut producer = ChunkingProducer::from_data(&data);
                let mut params = ParamsEIP1559 {
                    chain_id: test.chain_id,
                    nonce: &nonce,
                    max_priority_fee_per_gas: &max_priority_fee,
                    max_fee_per_gas: &max_fee_per_gas,
                    gas_limit: &gas_limit,
                    recipient: &recipient,
                    value: &value,
                    data: &mut producer,
                };
                let result = compute_eip1559(&mut params).await.unwrap();
                assert_eq!(
                    result, expected_sighash,
                    "EIP1559 test {} failed (ChunkingProducer::from_data)",
                    i
                );
            } else {
                setup_chunk_responder(data.clone());
                let mut producer = ChunkingProducer::from_host(data.len() as u32);
                let mut params = ParamsEIP1559 {
                    chain_id: test.chain_id,
                    nonce: &nonce,
                    max_priority_fee_per_gas: &max_priority_fee,
                    max_fee_per_gas: &max_fee_per_gas,
                    gas_limit: &gas_limit,
                    recipient: &recipient,
                    value: &value,
                    data: &mut producer,
                };
                let result = compute_eip1559(&mut params).await.unwrap();
                assert_eq!(
                    result, expected_sighash,
                    "EIP1559 test {} failed (ChunkingProducer::from_host)",
                    i
                );
                clear_chunk_responder();
            }
        }
    }

    #[async_test::test]
    async fn test_compute_legacy() {
        let json_data = include_str!("testdata/legacy_tests.json");
        let tests: Vec<LegacyTestCase> = serde_json::from_str(json_data).unwrap();

        for (i, test) in tests.iter().enumerate() {
            let nonce = decode_hex(&test.nonce);
            let gas_price = decode_hex(&test.gas_price);
            let gas_limit = decode_hex(&test.gas_limit);
            let recipient = decode_hex(&test.recipient);
            let value = decode_hex(&test.value);
            let data = decode_hex(&test.data);
            let expected_sighash: [u8; 32] = decode_hex(&test.expected_sighash).try_into().unwrap();

            if data.len() < DATA_THRESHOLD {
                let mut producer = ChunkingProducer::from_data(&data);
                let mut params = ParamsLegacy {
                    nonce: &nonce,
                    gas_price: &gas_price,
                    gas_limit: &gas_limit,
                    recipient: &recipient,
                    value: &value,
                    data: &mut producer,
                    chain_id: test.chain_id,
                };
                let result = compute_legacy(&mut params).await.unwrap();
                assert_eq!(
                    result, expected_sighash,
                    "Legacy test {} failed (ChunkingProducer::from_data)",
                    i
                );
            } else {
                setup_chunk_responder(data.clone());
                let mut producer = ChunkingProducer::from_host(data.len() as u32);
                let mut params = ParamsLegacy {
                    nonce: &nonce,
                    gas_price: &gas_price,
                    gas_limit: &gas_limit,
                    recipient: &recipient,
                    value: &value,
                    data: &mut producer,
                    chain_id: test.chain_id,
                };
                let result = compute_legacy(&mut params).await.unwrap();
                assert_eq!(
                    result, expected_sighash,
                    "Legacy test {} failed (ChunkingProducer::from_host)",
                    i
                );
                clear_chunk_responder();
            }
        }
    }

    #[test]
    fn test_hash_header_length_boundaries() {
        for (length, expected) in [
            (0, &[0x80][..]),
            (55, &[0xb7][..]),
            (56, &[0xb8, 0x38][..]),
            (255, &[0xb8, 0xff][..]),
            (256, &[0xb9, 0x01, 0x00][..]),
            (65_535, &[0xb9, 0xff, 0xff][..]),
            (65_536, &[0xba, 0x01, 0x00, 0x00][..]),
            (0x00ff_ffff, &[0xba, 0xff, 0xff, 0xff][..]),
            (0x0100_0000, &[0xbb, 0x01, 0x00, 0x00, 0x00][..]),
            (u32::MAX, &[0xbb, 0xff, 0xff, 0xff, 0xff][..]),
        ] {
            let mut hasher = Hasher(Keccak256::new());
            hash_header(&mut hasher, 0x80, 0xb7, length);
            let actual: [u8; 32] = hasher.0.finalize().into();
            let expected: [u8; 32] = Keccak256::digest(expected).into();
            assert_eq!(actual, expected);
        }
    }

    #[async_test::test]
    async fn test_compute_large_streaming_data() {
        // The outer list crosses its length boundary before the data string does.
        for (length, list_header, data_header) in [
            (65_502, &[0xf9, 0xff, 0xff][..], &[0xb9, 0xff, 0xde][..]),
            (
                65_503,
                &[0xfa, 0x01, 0x00, 0x00][..],
                &[0xb9, 0xff, 0xdf][..],
            ),
            (
                65_535,
                &[0xfa, 0x01, 0x00, 0x20][..],
                &[0xb9, 0xff, 0xff][..],
            ),
            (
                65_536,
                &[0xfa, 0x01, 0x00, 0x22][..],
                &[0xba, 0x01, 0x00, 0x00][..],
            ),
            (
                1_048_576,
                &[0xfa, 0x10, 0x00, 0x22][..],
                &[0xba, 0x10, 0x00, 0x00][..],
            ),
        ] {
            let data: Vec<u8> = (0..length)
                .map(|i| ((i ^ (i >> 8) ^ (i >> 16)) & 0xff) as u8)
                .collect();
            setup_chunk_responder(data.clone());

            let mut encoded = list_header.to_vec();
            encoded.extend([0x80, 0x02, 0x82, 0x52, 0x08, 0x94]);
            encoded.extend([0x11; 20]);
            encoded.push(0x03);
            encoded.extend_from_slice(data_header);
            encoded.extend_from_slice(&data);
            encoded.extend([0x01, 0x80, 0x80]);
            let expected: [u8; 32] = Keccak256::digest(&encoded).into();
            let mut producer = ChunkingProducer::from_host(length as u32);
            assert_eq!(
                compute_legacy(&mut ParamsLegacy {
                    nonce: &[],
                    gas_price: &[2],
                    gas_limit: &[0x52, 0x08],
                    recipient: &[0x11; 20],
                    value: &[3],
                    data: &mut producer,
                    chain_id: 1,
                })
                .await
                .unwrap(),
                expected,
            );

            let mut encoded = vec![0x02];
            encoded.extend_from_slice(list_header);
            encoded.extend([0x01, 0x80, 0x01, 0x02, 0x82, 0x52, 0x08, 0x94]);
            encoded.extend([0x11; 20]);
            encoded.push(0x03);
            encoded.extend_from_slice(data_header);
            encoded.extend_from_slice(&data);
            encoded.push(0xc0);
            let expected: [u8; 32] = Keccak256::digest(&encoded).into();
            let mut producer = ChunkingProducer::from_host(length as u32);
            assert_eq!(
                compute_eip1559(&mut ParamsEIP1559 {
                    chain_id: 1,
                    nonce: &[],
                    max_priority_fee_per_gas: &[1],
                    max_fee_per_gas: &[2],
                    gas_limit: &[0x52, 0x08],
                    recipient: &[0x11; 20],
                    value: &[3],
                    data: &mut producer,
                })
                .await
                .unwrap(),
                expected,
            );
            clear_chunk_responder();
        }
    }

    #[async_test::test]
    async fn test_chunking_producer_inline_empty() {
        let mut producer = ChunkingProducer::from_data(&[]);
        assert_eq!(producer.len(), 0);

        let chunk = producer.next().await;
        assert_eq!(chunk, Ok(Some(vec![])));

        let chunk2 = producer.next().await;
        assert_eq!(chunk2, Ok(None));
    }

    #[async_test::test]
    async fn test_chunking_producer_inline_single_byte() {
        let mut producer = ChunkingProducer::from_data(&[0x42]);
        assert_eq!(producer.len(), 1);
        assert_eq!(producer.first_byte().await.unwrap(), 0x42);

        let chunk = producer.next().await;
        assert_eq!(chunk, Ok(Some(vec![0x42])));

        let chunk2 = producer.next().await;
        assert_eq!(chunk2, Ok(None));
    }

    #[async_test::test]
    async fn test_chunking_producer_inline_4096_bytes() {
        let data = vec![0xAB; 4096];
        let mut producer = ChunkingProducer::from_data(&data);
        assert_eq!(producer.len(), 4096);
        assert_eq!(producer.first_byte().await.unwrap(), 0xAB);

        let chunk = producer.next().await;
        assert_eq!(chunk, Ok(Some(data.clone())));

        let chunk2 = producer.next().await;
        assert_eq!(chunk2, Ok(None));
    }

    #[async_test::test]
    async fn test_chunking_producer_inline_10kb() {
        let data = vec![0xCD; 10000];
        let mut producer = ChunkingProducer::from_data(&data);
        assert_eq!(producer.len(), 10000);
        assert_eq!(producer.first_byte().await.unwrap(), 0xCD);

        let chunk = producer.next().await;
        assert_eq!(chunk, Ok(Some(data)));
    }

    #[test]
    fn test_chunking_producer_host_len() {
        assert_eq!(ChunkingProducer::from_host(1).len(), 1);
        assert_eq!(ChunkingProducer::from_host(4096).len(), 4096);
        assert_eq!(ChunkingProducer::from_host(4097).len(), 4097);
        assert_eq!(ChunkingProducer::from_host(10000).len(), 10000);
    }

    #[async_test::test]
    async fn test_chunking_producer_single_chunk() {
        let data = vec![0xAB; 100];
        setup_chunk_responder(data.clone());

        let mut producer = ChunkingProducer::from_host(100);
        assert_eq!(producer.len(), 100);

        let chunk = producer.next().await.unwrap();
        assert_eq!(chunk, Some(data));
        assert_eq!(producer.first_byte().await.unwrap(), 0xAB);

        let chunk2 = producer.next().await.unwrap();
        assert_eq!(chunk2, None);

        clear_chunk_responder();
    }

    #[async_test::test]
    async fn test_chunking_producer_multiple_chunks() {
        let data = vec![0xCD; 10000];
        setup_chunk_responder(data);

        let mut producer = ChunkingProducer::from_host(10000);
        assert_eq!(producer.len(), 10000);

        let chunk1 = producer.next().await.unwrap().unwrap();
        assert_eq!(chunk1.len(), 4096);

        let chunk2 = producer.next().await.unwrap().unwrap();
        assert_eq!(chunk2.len(), 4096);

        let chunk3 = producer.next().await.unwrap().unwrap();
        assert_eq!(chunk3.len(), 1808);

        let chunk4 = producer.next().await.unwrap();
        assert_eq!(chunk4, None);

        clear_chunk_responder();
    }

    #[async_test::test]
    async fn test_chunking_producer_preview_multiple_chunks() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 256) as u8).collect();
        setup_chunk_responder(data.clone());

        let mut producer = ChunkingProducer::from_host(10_000).with_preview(321);
        while producer.next().await.unwrap().is_some() {}

        assert_eq!(producer.preview(), &data[..321]);

        clear_chunk_responder();
    }

    #[async_test::test]
    async fn test_chunking_producer_preview_cap_zero() {
        let data = vec![0xAB; 100];
        setup_chunk_responder(data);

        let mut producer = ChunkingProducer::from_host(100).with_preview(0);
        while producer.next().await.unwrap().is_some() {}

        assert_eq!(producer.preview(), &[0u8; 0]);

        clear_chunk_responder();
    }

    #[async_test::test]
    async fn test_chunking_producer_first_byte_before_next() {
        let data = vec![0xEF];
        setup_chunk_responder(data);

        let mut producer = ChunkingProducer::from_host(1);
        assert_eq!(producer.len(), 1);

        assert_eq!(producer.first_byte().await.unwrap(), 0xEF);

        let chunk = producer.next().await.unwrap();
        assert_eq!(chunk, Some(vec![0xEF]));

        let chunk2 = producer.next().await.unwrap();
        assert_eq!(chunk2, None);

        clear_chunk_responder();
    }
}
