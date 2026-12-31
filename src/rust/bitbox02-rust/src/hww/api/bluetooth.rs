// SPDX-License-Identifier: Apache-2.0

use super::Error;
use super::pb;
use crate::hal::ui::{ConfirmParams, Progress};
use crate::i18n::I18n as _;

use hex_lit::hex;

use pb::bluetooth_request::Request;
use pb::bluetooth_response::Response;

use digest::Digest;
use util::sha256::Sha256;

use crate::hal::{Memory, System, Ui, memory as hal_memory};

use alloc::vec::Vec;

// See also bitbox-da14531-firmware.bin.sha256.
const ALLOWED_HASH: [u8; 32] =
    hex!("1e4aa8364e935c0785e4f891208307d832f788172e4bf61621de6df9ec3c215f");

/// Like `hww::next_request`, but for Bluetooth requests/responses.
async fn next_request(response: Response) -> Result<Request, Error> {
    let request =
        crate::hww::next_request(pb::response::Response::Bluetooth(pb::BluetoothResponse {
            response: Some(response),
        }))
        .await?;
    match request {
        pb::request::Request::Bluetooth(pb::BluetoothRequest {
            request: Some(request),
        }) => Ok(request),
        _ => Err(Error::InvalidState),
    }
}

async fn get_fw_chunk_from_host(offset: u32, length: u32) -> Result<Vec<u8>, Error> {
    let request = next_request(Response::RequestChunk(pb::BluetoothRequestChunkResponse {
        offset,
        length,
    }))
    .await?;
    match request {
        Request::Chunk(pb::BluetoothChunkRequest { data }) => Ok(data),
        _ => Err(Error::InvalidInput),
    }
}

trait Funcs {
    async fn get_fw_chunk(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, Error>;
}

async fn process_upgrade_helper<M: Memory>(
    memory: &mut M,
    funcs: &mut impl Funcs,
    progress: &mut impl Progress,
    request: &pb::BluetoothUpgradeInitRequest,
    allowed_hash: &[u8; 32],
) -> Result<Response, Error> {
    if request.firmware_length == 0
        || request.firmware_length as usize > hal_memory::BLE_FIRMWARE_MAX_SIZE
    {
        return Err(Error::InvalidInput);
    }

    let mut ble_metadata = memory.ble_get_metadata();

    // We work on the inactive firmware memory area.
    let inactive_index: u8 = if ble_metadata.active_index == 0 { 1 } else { 0 };
    let inactive_slot = if inactive_index == 0 {
        hal_memory::BleFirmwareSlot::First
    } else {
        hal_memory::BleFirmwareSlot::Second
    };

    let mut firmware_hasher = Sha256::new();
    let mut firmware_checksum = 0u8;

    let flash_chunk_size = M::BLE_FW_FLASH_CHUNK_SIZE;

    // The host needs to send this many chunks.
    let num_chunks = request.firmware_length.div_ceil(flash_chunk_size);

    // Stream chunks from host.
    for chunk_index in 0..num_chunks {
        let chunk_offset = chunk_index * flash_chunk_size;
        let chunk_length = core::cmp::min(flash_chunk_size, request.firmware_length - chunk_offset);
        let chunk: Vec<u8> = funcs.get_fw_chunk(chunk_offset, chunk_length).await?;
        if chunk.len() != chunk_length as usize {
            return Err(Error::InvalidInput);
        }
        firmware_hasher.update(&chunk);
        for &byte in &chunk {
            firmware_checksum ^= byte;
        }

        memory.ble_firmware_flash_chunk(inactive_slot, chunk_index, &chunk)?;

        // Update progress.
        progress.set_fraction(chunk_index + 1, num_chunks);
    }

    let firmware_hash: [u8; 32] = firmware_hasher.finalize().into();
    if &firmware_hash != allowed_hash {
        return Err(Error::InvalidInput);
    }

    // TODO: read back and verify FW bytes

    // Activate!
    ble_metadata.active_index = inactive_index;
    ble_metadata.allowed_firmware_hash = firmware_hash;
    // Conversion safe because the length is checked to be below the maximum allowed length above.
    ble_metadata.firmware_sizes[inactive_index as usize] = request.firmware_length as u16;
    ble_metadata.firmware_checksums[inactive_index as usize] = firmware_checksum;

    memory.set_ble_metadata(&ble_metadata)?;

    Ok(pb::bluetooth_response::Response::Success(
        pb::BluetoothSuccess {},
    ))
}

async fn process_upgrade(
    hal: &mut impl crate::hal::Hal,
    request: &pb::BluetoothUpgradeInitRequest,
) -> Result<Response, Error> {
    struct RealFuncs;
    impl Funcs for RealFuncs {
        async fn get_fw_chunk(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, Error> {
            get_fw_chunk_from_host(offset, length).await
        }
    }

    let title = crate::tr!(hal, "Bluetooth");
    let body = crate::tr!(hal, "Upgrade\nfirmware?");
    hal.ui()
        .confirm(&ConfirmParams {
            title: &title,
            body: &body,
            longtouch: true,
            ..Default::default()
        })
        .await?;

    let progress_title = crate::tr!(hal, "Upgrading...");
    let mut progress = hal.ui().progress_create(&progress_title);
    let response = process_upgrade_helper(
        hal.memory(),
        &mut RealFuncs,
        &mut progress,
        request,
        &ALLOWED_HASH,
    )
    .await;
    drop(progress);

    if response.is_ok() {
        let status = crate::tr!(hal, "Upgrade\nsuccessful");
        hal.ui().status(&status, true).await;
        hal.system().reset_ble();
        if crate::communication_mode::ble_enabled(hal) {
            // Since the Bluetooth host will not be there anymore to read this response, this task
            // will not be cleared by the executor. We do it manually to make space for the next
            // task upon reconnection.
            assert!(crate::async_usb::try_cancel());
        }
    } else {
        let status = crate::tr!(hal, "Upgrade failed");
        hal.ui().status(&status, false).await;
    }
    response
}

async fn process_toggle_enabled(hal: &mut impl crate::hal::Hal) -> Result<Response, Error> {
    let enabled = hal.memory().ble_enabled();
    let body = if enabled {
        crate::tr!(hal, "Disable Bluetooth?")
    } else {
        crate::tr!(hal, "Enable Bluetooth?")
    };

    hal.ui()
        .confirm(&ConfirmParams {
            body: &body,
            longtouch: true,
            ..Default::default()
        })
        .await?;

    hal.memory()
        .ble_enable(!enabled)
        .map_err(|_| Error::Memory)?;

    let status_body = if enabled {
        crate::tr!(hal, "Bluetooth\ndisabled")
    } else {
        crate::tr!(hal, "Bluetooth\nenabled")
    };
    hal.ui().status(&status_body, true).await;

    Ok(pb::bluetooth_response::Response::Success(
        pb::BluetoothSuccess {},
    ))
}

/// Processes a Bluetooth API call (BB02+ only).
pub async fn process_api(
    hal: &mut impl crate::hal::Hal,
    request: &Request,
) -> Result<Response, Error> {
    if !matches!(
        hal.memory().get_platform().map_err(|_| Error::Memory)?,
        hal_memory::Platform::BitBox02Plus
    ) {
        return Err(Error::Disabled);
    }
    match request {
        Request::UpgradeInit(request) => process_upgrade(hal, request).await,
        // These are streamed asynchronously using the `next_request()` primitive are not handled
        // directly.
        Request::Chunk(_) => Err(Error::InvalidInput),
        Request::ToggleEnabled(_) => process_toggle_enabled(hal).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::memory::{BleFirmwareSlot, BleMetadata};

    struct MockFuncs {
        chunk_requests: Vec<(u32, u32)>,
    }

    impl Funcs for MockFuncs {
        async fn get_fw_chunk(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, Error> {
            self.chunk_requests.push((offset, length));
            Ok(vec![0; length as usize])
        }
    }

    #[derive(Default)]
    struct TestProgress {
        values: Vec<f32>,
    }

    impl Progress for TestProgress {
        fn set_fraction(&mut self, numerator: u32, denominator: u32) {
            self.values.push(numerator as f32 / denominator as f32);
        }
    }

    fn compute_checksum(data: &[u8]) -> u8 {
        data.iter().fold(0u8, |acc, byte| acc ^ *byte)
    }

    fn make_metadata(active_index: u8) -> BleMetadata {
        BleMetadata {
            allowed_firmware_hash: [9; 32],
            active_index,
            firmware_sizes: [11, 22],
            firmware_checksums: [33, 44],
        }
    }

    fn assert_progress_values(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (actual_value, expected_value) in actual.iter().zip(expected.iter()) {
            assert!((actual_value - expected_value).abs() < 1e-6);
        }
    }

    /// Verifies that successful upgrades request host chunks with exact offset/length boundaries.
    #[async_test::test]
    async fn test_process_upgrade_helper_chunk_streaming() {
        struct Test<'a> {
            firmware_length: u32,
            expected_chunk_requests: &'a [(u32, u32)],
        }

        let test_cases = [
            Test {
                firmware_length: 1,
                expected_chunk_requests: &[(0, 1)],
            },
            Test {
                firmware_length: 4095,
                expected_chunk_requests: &[(0, 4095)],
            },
            Test {
                firmware_length: 4096,
                expected_chunk_requests: &[(0, 4096)],
            },
            Test {
                firmware_length: 4097,
                expected_chunk_requests: &[(0, 4096), (4096, 1)],
            },
            Test {
                firmware_length: 5 * 4096,
                expected_chunk_requests: &[
                    (0, 4096),
                    (4096, 4096),
                    (8192, 4096),
                    (12288, 4096),
                    (16384, 4096),
                ],
            },
            Test {
                firmware_length: 5 * 4096 + 1,
                expected_chunk_requests: &[
                    (0, 4096),
                    (4096, 4096),
                    (8192, 4096),
                    (12288, 4096),
                    (16384, 4096),
                    (20480, 1),
                ],
            },
        ];

        for test in test_cases {
            let mut memory = crate::hal::testing::TestingMemory::new();
            let mut mock_funcs = MockFuncs {
                chunk_requests: Vec::new(),
            };
            let mut progress = TestProgress::default();
            let allowed_hash: [u8; 32] =
                Sha256::digest(vec![0; test.firmware_length as usize]).into();

            assert_eq!(
                process_upgrade_helper(
                    &mut memory,
                    &mut mock_funcs,
                    &mut progress,
                    &pb::BluetoothUpgradeInitRequest {
                        firmware_length: test.firmware_length,
                    },
                    &allowed_hash,
                )
                .await,
                Ok(Response::Success(pb::BluetoothSuccess {}))
            );
            assert_eq!(mock_funcs.chunk_requests, test.expected_chunk_requests);
            assert_eq!(progress.values.len(), test.expected_chunk_requests.len());
            if !progress.values.is_empty() {
                let last = *progress.values.last().unwrap();
                assert!((last - 1.0).abs() < 1e-6);
            }
        }
    }

    /// Verifies that a successful upgrade writes firmware bytes to the inactive slot and updates BLE metadata.
    #[async_test::test]
    async fn test_process_upgrade_helper_success_updates_metadata_and_slot_data() {
        let mut memory = crate::hal::testing::TestingMemory::new();
        let initial_metadata = make_metadata(0);
        memory.set_ble_metadata(&initial_metadata).unwrap();

        let firmware = vec![0; 4096 + 5];
        let allowed_hash: [u8; 32] = Sha256::digest(firmware.as_slice()).into();

        let mut mock_funcs = MockFuncs {
            chunk_requests: Vec::new(),
        };
        let mut progress = TestProgress::default();

        assert_eq!(
            process_upgrade_helper(
                &mut memory,
                &mut mock_funcs,
                &mut progress,
                &pb::BluetoothUpgradeInitRequest {
                    firmware_length: firmware.len() as u32,
                },
                &allowed_hash,
            )
            .await,
            Ok(Response::Success(pb::BluetoothSuccess {}))
        );
        assert_eq!(mock_funcs.chunk_requests, vec![(0, 4096), (4096, 5)]);
        assert_progress_values(&progress.values, &[0.5, 1.0]);

        let metadata = memory.ble_get_metadata();
        assert_eq!(metadata.active_index, 1);
        assert_eq!(metadata.allowed_firmware_hash, allowed_hash);
        assert_eq!(
            metadata.firmware_sizes[0],
            initial_metadata.firmware_sizes[0]
        );
        assert_eq!(metadata.firmware_sizes[1], firmware.len() as u16);
        assert_eq!(
            metadata.firmware_checksums[0],
            initial_metadata.firmware_checksums[0]
        );
        assert_eq!(metadata.firmware_checksums[1], compute_checksum(&firmware));

        assert_eq!(
            &memory.ble_firmware_slot_data(BleFirmwareSlot::Second)[..firmware.len()],
            firmware.as_slice()
        );
        assert!(
            memory.ble_firmware_slot_data(BleFirmwareSlot::First)[..firmware.len()]
                .iter()
                .all(|&byte| byte == 0xff)
        );
    }

    /// Verifies that when slot 1 is active, a successful upgrade targets slot 0 and flips active index.
    #[async_test::test]
    async fn test_process_upgrade_helper_success_uses_first_slot_if_second_is_active() {
        let mut memory = crate::hal::testing::TestingMemory::new();
        let initial_metadata = make_metadata(1);
        memory.set_ble_metadata(&initial_metadata).unwrap();

        let firmware = vec![0; 3];
        let allowed_hash: [u8; 32] = Sha256::digest(firmware.as_slice()).into();
        let mut mock_funcs = MockFuncs {
            chunk_requests: Vec::new(),
        };
        let mut progress = TestProgress::default();

        assert_eq!(
            process_upgrade_helper(
                &mut memory,
                &mut mock_funcs,
                &mut progress,
                &pb::BluetoothUpgradeInitRequest {
                    firmware_length: firmware.len() as u32,
                },
                &allowed_hash,
            )
            .await,
            Ok(Response::Success(pb::BluetoothSuccess {}))
        );
        assert_eq!(mock_funcs.chunk_requests, vec![(0, 3)]);
        assert_progress_values(&progress.values, &[1.0]);

        let metadata = memory.ble_get_metadata();
        assert_eq!(metadata.active_index, 0);
        assert_eq!(metadata.allowed_firmware_hash, allowed_hash);
        assert_eq!(metadata.firmware_sizes[0], firmware.len() as u16);
        assert_eq!(
            metadata.firmware_sizes[1],
            initial_metadata.firmware_sizes[1]
        );
        assert_eq!(metadata.firmware_checksums[0], compute_checksum(&firmware));
        assert_eq!(
            metadata.firmware_checksums[1],
            initial_metadata.firmware_checksums[1]
        );

        assert_eq!(
            &memory.ble_firmware_slot_data(BleFirmwareSlot::First)[..firmware.len()],
            firmware.as_slice()
        );
        assert!(
            memory.ble_firmware_slot_data(BleFirmwareSlot::Second)[..firmware.len()]
                .iter()
                .all(|&byte| byte == 0xff)
        );
    }
}
