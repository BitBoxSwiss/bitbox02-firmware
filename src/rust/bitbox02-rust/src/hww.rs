// SPDX-License-Identifier: Apache-2.0

pub mod api;
pub mod noise;
#[cfg(feature = "simulator-graphical")]
pub mod transport;

use crate::hal::{Memory, Ui};
use alloc::vec::Vec;

const OP_UNLOCK: u8 = b'u';
const OP_ATTESTATION: u8 = b'a';

const OP_STATUS_SUCCESS: u8 = 0;
const OP_STATUS_FAILURE: u8 = 1;
const OP_STATUS_FAILURE_UNINITIALIZED: u8 = 2;

/// Reset the host session. Call between task polls, after transport arbitration has ensured
/// that no U2F workflow owns the shared UI.
#[must_use]
pub fn reset_session(hal: &mut impl crate::hal::Hal) -> bool {
    // Drop the task first: its UI components must be dropped before resetting the screen stack.
    if !crate::async_usb::try_cancel() {
        return false;
    }
    noise::reset();
    hal.ui().reset();
    true
}

/// Must be called during the execution of a usb task. This sends out the response to the host and
/// awaits the next request. If the request is not a valid noise encrypted protofbuf api request
/// message, `Err(Error::InvalidInput)` is returned.
/// In tests, set `MOCK_NEXT_REQUEST` to replace the encrypted transport.
pub async fn next_request(
    response: crate::pb::response::Response,
) -> Result<crate::pb::request::Request, api::error::Error> {
    #[cfg(any(test, feature = "testing"))]
    if let Some(func) = MOCK_NEXT_REQUEST.0.borrow().as_ref() {
        return func(response);
    }
    let mut out = [OP_STATUS_SUCCESS].to_vec();
    noise::encrypt(&api::encode(response), &mut out).or(Err(api::error::Error::NoiseEncrypt))?;
    let request = crate::async_usb::next_request(out).await;
    match request.split_first() {
        Some((&noise::OP_NOISE_MSG, encrypted_request)) => {
            let decrypted_request = zeroize::Zeroizing::new(
                noise::decrypt(encrypted_request).or(Err(api::error::Error::NoiseDecrypt))?,
            );
            api::decode(&decrypted_request[..])
        }
        _ => Err(api::error::Error::InvalidInput),
    }
}

#[cfg(any(test, feature = "testing"))]
pub struct SafeData<T>(T);
// Safety: must not be accessed concurrently.
#[cfg(any(test, feature = "testing"))]
unsafe impl<T> Sync for SafeData<T> {}

#[cfg(any(test, feature = "testing"))]
pub static MOCK_NEXT_REQUEST: SafeData<
    core::cell::RefCell<
        Option<
            alloc::boxed::Box<
                dyn Fn(
                    crate::pb::response::Response,
                ) -> Result<crate::pb::request::Request, api::error::Error>,
            >,
        >,
    >,
> = SafeData(core::cell::RefCell::new(None));

/// Process OP_UNLOCK.
async fn api_unlock(hal: &mut impl crate::hal::Hal) -> Vec<u8> {
    match crate::workflow::unlock::unlock(hal).await {
        Ok(()) => [OP_STATUS_SUCCESS].to_vec(),
        Err(()) => [OP_STATUS_FAILURE_UNINITIALIZED].to_vec(),
    }
}

/// Process OP_ATTESTATION.
///
/// On failure, returns < 1 >.
///
/// On success, returns < 0 | bootloader_hash 32 | device_pubkey 64 |
/// certificate 64 | root_pubkey_identifier 32 | challenge_signature 64>
async fn api_attestation(hal: &mut impl crate::hal::Hal, usb_in: &[u8]) -> Vec<u8> {
    use core::convert::TryInto;

    let usb_in: [u8; 32] = match usb_in.try_into() {
        Ok(usb_in) => usb_in,
        Err(_) => return [OP_STATUS_FAILURE].to_vec(),
    };

    let result = match crate::attestation::perform(hal, usb_in).await {
        Ok(result) => result,
        Err(()) => return [OP_STATUS_FAILURE].to_vec(),
    };

    let mut out = Vec::with_capacity(257);
    out.push(OP_STATUS_SUCCESS);
    out.extend_from_slice(&result.bootloader_hash[..]);
    out.extend_from_slice(&result.device_pubkey[..]);
    out.extend_from_slice(&result.certificate[..]);
    out.extend_from_slice(&result.root_pubkey_identifier[..]);
    out.extend_from_slice(&result.challenge_signature[..]);
    out
}

/// Async HWW api processing main entry point.
/// `usb_in` - api request bytes.
/// Returns the usb response bytes.
pub async fn process_packet(hal: &mut impl crate::hal::Hal, usb_in: Vec<u8>) -> Vec<u8> {
    // Update the waiting screen from "See the BitBoxApp" to the logo, now that the host is
    // connected. When the device is initialized, we delay this until the unlock call, otherwise
    // there would be a flicker where the logo would be shown before the host invokes unlock.
    if !hal.memory().is_initialized() || usb_in.as_slice() == [OP_UNLOCK] {
        hal.ui().switch_to_logo();
    }

    match usb_in.split_first() {
        Some((&OP_UNLOCK, b"")) => return api_unlock(hal).await,
        Some((&OP_ATTESTATION, rest)) => return api_attestation(hal, rest).await,
        _ => (),
    }

    let mut out = [OP_STATUS_SUCCESS].to_vec();
    match noise::process(hal, usb_in, &mut out).await {
        Ok(()) => out,
        Err(noise::Error) => [OP_STATUS_FAILURE].to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;

    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;
    use util::bb02_async::block_on;

    use prost::Message;

    use alloc::boxed::Box;
    use alloc::string::String;
    use core::convert::TryInto;

    /// Make a new noise channel by invoking the noise handshake. Returns a request function which
    /// encrypts the message going in and decrypts the message coming out.
    pub(super) fn init_noise_ciphers()
    -> (impl FnMut(&[u8]) -> Vec<u8>, impl FnMut(&[u8]) -> Vec<u8>) {
        assert_eq!(
            block_on(process_packet(&mut TestingHal::new(), b"h".to_vec())),
            [OP_STATUS_SUCCESS].to_vec()
        );
        let mut host_noise = bitbox_noise::testing::make_mock_host();
        let host_handshake_1 = host_noise.write_message_vec(b"").unwrap();
        let bb02_handshake_1 = {
            let result = block_on(process_packet(&mut TestingHal::new(), {
                let mut m = b"H".to_vec(); // handshake opcode
                m.extend_from_slice(&host_handshake_1);
                m
            }));
            match result.split_first() {
                Some((&OP_STATUS_SUCCESS, rest)) => rest.to_vec(),
                _ => panic!("noise handshake failed"),
            }
        };

        let host_handshake_2 = {
            let payload = host_noise.read_message_vec(&bb02_handshake_1).unwrap();
            host_noise.write_message_vec(&payload).unwrap()
        };

        let response = block_on(process_packet(&mut TestingHal::new(), {
            let mut m = b"H".to_vec(); // handshake opcode
            m.extend_from_slice(&host_handshake_2);
            m
        }));
        let verification_required = match response[..] {
            // OP_STATUS_SUCCESS and verification required byte.
            [OP_STATUS_SUCCESS, 0x01] => true,
            [OP_STATUS_SUCCESS, 0x00] => false,
            _ => panic!("handshake failed"),
        };
        if verification_required {
            // Verify pairing code.

            // Handshake hash as computed by the host. Should be the same as computed on the
            // device. The pairing code is derived from that.
            let handshake_hash: bitbox_noise::HandshakeHash =
                host_noise.get_hash().try_into().unwrap();

            let mut mock_hal = TestingHal::new();
            assert_eq!(
                block_on(process_packet(&mut mock_hal, b"v".to_vec())),
                [OP_STATUS_SUCCESS].to_vec()
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![Screen::Confirm {
                    title: "Pairing code".into(),
                    body: crate::workflow::pairing::format_hash(&handshake_hash),
                    longtouch: false,
                }]
            );
        }

        let (mut host_send, mut host_recv) = host_noise.get_ciphers();
        (
            move |msg| {
                let mut packet = b"n".to_vec(); // message opcode
                packet.extend_from_slice(&host_send.encrypt_vec(msg));
                packet
            },
            move |msg| host_recv.decrypt_vec(msg).unwrap(),
        )
    }

    fn init_noise<H: crate::hal::Hal>() -> Box<dyn FnMut(&mut H, &[u8]) -> Result<Vec<u8>, ()>> {
        let (mut encrypt, mut decrypt) = init_noise_ciphers();
        Box::new(move |hal, msg| -> Result<Vec<u8>, ()> {
            let response_encrypted = block_on(process_packet(hal, encrypt(msg)));
            match response_encrypted.split_first() {
                Some((&OP_STATUS_SUCCESS, rest)) => Ok(decrypt(rest)),
                _ => Err(()),
            }
        })
    }

    #[async_test::test]
    async fn test_reset_session_resets_noise() {
        let mut old_query = init_noise();
        let mut hal = TestingHal::new();
        assert!(reset_session(&mut hal));
        assert!(noise::encrypt(b"response", &mut Vec::new()).is_err());
        assert!(old_query(&mut hal, b"request").is_err());

        // Starting a session repeatedly is safe, and a new handshake works normally.
        assert!(reset_session(&mut hal));
        let mut new_query = init_noise();
        let request = crate::pb::Request {
            request: Some(crate::pb::request::Request::ListBackups(
                crate::pb::ListBackupsRequest {},
            )),
        };
        let response = new_query(&mut hal, &request.encode_to_vec()).unwrap();
        assert!(matches!(
            crate::pb::Response::decode(response.as_slice())
                .unwrap()
                .response,
            Some(crate::pb::response::Response::ListBackups(_))
        ));
    }

    /// Can't unlock when the device is not initialized yet (not seeded).
    #[async_test::test]
    async fn test_cant_unlock() {
        assert_eq!(
            Box::pin(process_packet(&mut TestingHal::new(), vec![OP_UNLOCK])).await,
            [OP_STATUS_FAILURE_UNINITIALIZED].to_vec()
        );
    }

    /// Test establishing a noise channel and sending/receiving an API request over it.
    #[test]
    fn test_noise() {
        let mut make_request = init_noise();
        let request = crate::pb::Request {
            request: Some(crate::pb::request::Request::ListBackups(
                crate::pb::ListBackupsRequest {},
            )),
        };
        let response_encoded =
            make_request(&mut TestingHal::new(), &request.encode_to_vec()).unwrap();
        let response = crate::pb::Response::decode(&response_encoded[..]).unwrap();
        assert_eq!(
            response,
            crate::pb::Response {
                response: Some(crate::pb::response::Response::ListBackups(
                    crate::pb::ListBackupsResponse { info: vec![] }
                ))
            }
        );
    }

    /// Can initiate noise and send the Reboot protobuf request when the device is not seeded.
    #[test]
    fn test_reboot_when_uninitialized() {
        let mut make_request = init_noise();
        let request = crate::pb::Request {
            request: Some(crate::pb::request::Request::Reboot(
                crate::pb::RebootRequest {
                    purpose: crate::pb::reboot_request::Purpose::Upgrade as _,
                },
            )),
        };
        let request_encoded = request.encode_to_vec();
        let mut mock_hal = TestingHal::new();
        let reboot_called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            make_request(&mut mock_hal, &request_encoded).unwrap();
        }));
        match reboot_called {
            Ok(()) => panic!("reboot was not called"),
            Err(msg) => assert_eq!(
                msg.downcast_ref::<&str>(),
                Some(&"reboot_to_bootloader called")
            ),
        }
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "".into(),
                body: "Proceed to upgrade?".into(),
                longtouch: false,
            }]
        );
    }

    /// Can initiate noise and send the Reboot protobuf request when the device is seeded.
    #[test]
    fn test_reboot_when_seeded() {
        let mut make_request = init_noise();

        let mut mock_hal = TestingHal::new();
        mock_hal
            .ui
            .set_enter_string(Box::new(|_params| Ok("password".into())));
        make_request(
            &mut mock_hal,
            (crate::pb::Request {
                request: Some(crate::pb::request::Request::SetPassword(
                    crate::pb::SetPasswordRequest {
                        entropy: b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
                    },
                )),
            })
            .encode_to_vec()
            .as_ref(),
        )
        .unwrap();
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Status {
                    title: "Success".into(),
                    success: true,
                },
                Screen::UnlockAnimationPaused,
                Screen::UnlockAnimationPlayed,
            ]
        );

        assert!(!crate::keystore::is_locked());
        assert!(mock_hal.memory.is_seeded());
        assert!(!mock_hal.memory.is_initialized());

        let reboot_request = crate::pb::Request {
            request: Some(crate::pb::request::Request::Reboot(
                crate::pb::RebootRequest {
                    purpose: crate::pb::reboot_request::Purpose::Upgrade as _,
                },
            )),
        };

        // Can reboot when seeded and locked. This happens when the user sets a password and then
        // reconnects the device.
        crate::keystore::lock();
        let mut mock_hal = TestingHal::new();
        let reboot_called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            make_request(&mut mock_hal, reboot_request.encode_to_vec().as_ref()).unwrap();
        }));
        match reboot_called {
            Ok(()) => panic!("reboot was not called"),
            Err(msg) => assert_eq!(
                msg.downcast_ref::<&str>(),
                Some(&"reboot_to_bootloader called")
            ),
        }
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "".into(),
                body: "Proceed to upgrade?".into(),
                longtouch: false,
            }]
        );
    }

    /// Can initiate noise and send the Reboot protobuf request when the device is initialized.
    #[async_test::test]
    async fn test_reboot_when_initialized() {
        let mut make_request = init_noise();

        crate::keystore::lock();
        let mut mock_hal = TestingHal::new();
        mock_hal.sd.inserted = Some(true);
        mock_hal
            .ui
            .set_enter_string(Box::new(|_params| Ok("password".into())));
        make_request(
            &mut mock_hal,
            (crate::pb::Request {
                request: Some(crate::pb::request::Request::SetPassword(
                    crate::pb::SetPasswordRequest {
                        entropy: b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
                    },
                )),
            })
            .encode_to_vec()
            .as_ref(),
        )
        .unwrap();
        assert!(!crate::keystore::is_locked());
        assert!(!mock_hal.memory.is_initialized());
        mock_hal.ui = crate::hal::testing::TestingUi::new();
        make_request(
            &mut mock_hal,
            (crate::pb::Request {
                request: Some(crate::pb::request::Request::CreateBackup(
                    crate::pb::CreateBackupRequest {
                        timestamp: 1601281809,
                        timezone_offset: 18000,
                    },
                )),
            })
            .encode_to_vec()
            .as_ref(),
        )
        .unwrap();
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "Is today?".into(),
                    body: "Mon 2020-09-28".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "".into(),
                    body: "Create backup?".into(),
                    longtouch: true,
                },
                Screen::Status {
                    title: "Backup created".into(),
                    success: true,
                }
            ]
        );
        assert!(mock_hal.memory.is_initialized());

        let reboot_request = crate::pb::Request {
            request: Some(crate::pb::request::Request::Reboot(
                crate::pb::RebootRequest {
                    purpose: crate::pb::reboot_request::Purpose::Upgrade as _,
                },
            )),
        };

        // Can't reboot when initialized but locked.
        crate::keystore::lock();
        mock_hal.ui = crate::hal::testing::TestingUi::new();
        let response_encoded =
            make_request(&mut mock_hal, &reboot_request.encode_to_vec()).unwrap();
        let response = crate::pb::Response::decode(&response_encoded[..]).unwrap();
        assert_eq!(mock_hal.ui.screens, vec![]);
        assert_eq!(
            response,
            crate::pb::Response {
                response: Some(api::error::make_error(api::error::Error::InvalidState))
            },
        );

        // Unlock.
        mock_hal.ui = crate::hal::testing::TestingUi::new();
        mock_hal
            .ui
            .set_enter_string(Box::new(|_params| Ok("password".into())));
        assert_eq!(
            Box::pin(process_packet(&mut mock_hal, vec![OP_UNLOCK])).await,
            [OP_STATUS_SUCCESS].to_vec()
        );
        assert!(!crate::keystore::is_locked());

        // Since in the previous request the msg was encrypted but not decrypted (query was
        // rejected), the noise states are out of sync and we need to make a new channel.
        mock_hal.ui = crate::hal::testing::TestingUi::new();
        let mut make_request = init_noise();
        let reboot_called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            make_request(&mut mock_hal, reboot_request.encode_to_vec().as_ref()).unwrap();
        }));
        match reboot_called {
            Ok(()) => panic!("reboot was not called"),
            Err(msg) => assert_eq!(
                msg.downcast_ref::<&str>(),
                Some(&"reboot_to_bootloader called")
            ),
        }
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "".into(),
                body: "Proceed to upgrade?".into(),
                longtouch: false,
            }]
        );
    }

    /// Test creating a seed, backing it up on SD, checking the backup, and restoring from the that backup.
    #[cfg(feature = "app-u2f")]
    #[async_test::test]
    async fn test_backup_create_check_list_restore() {
        // Test everything with a 32 and 16 byte seed (determined by the host entropy when creating the seed).
        for host_entropy in &[
            &b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"[..],
            &b"aaaaaaaaaaaaaaaa"[..],
        ] {
            crate::keystore::lock();

            let mut make_request = init_noise();
            let mut mock_hal = TestingHal::new();
            mock_hal.memory.set_device_name("test device name").unwrap();
            mock_hal.sd.inserted = Some(true);
            mock_hal
                .ui
                .set_enter_string(Box::new(|_params| Ok("password".into())));
            make_request(
                &mut mock_hal,
                (crate::pb::Request {
                    request: Some(crate::pb::request::Request::SetPassword(
                        crate::pb::SetPasswordRequest {
                            entropy: host_entropy.to_vec(),
                        },
                    )),
                })
                .encode_to_vec()
                .as_ref(),
            )
            .unwrap();
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Status {
                        title: "Success".into(),
                        success: true,
                    },
                    Screen::UnlockAnimationPaused,
                    Screen::UnlockAnimationPlayed,
                ]
            );

            mock_hal.ui = crate::hal::testing::TestingUi::new();
            make_request(
                &mut mock_hal,
                (crate::pb::Request {
                    request: Some(crate::pb::request::Request::CreateBackup(
                        crate::pb::CreateBackupRequest {
                            timestamp: 1601281809,
                            timezone_offset: 18000,
                        },
                    )),
                })
                .encode_to_vec()
                .as_ref(),
            )
            .unwrap();
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "Is today?".into(),
                        body: "Mon 2020-09-28".into(),
                        longtouch: false,
                    },
                    Screen::Confirm {
                        title: "".into(),
                        body: "Create backup?".into(),
                        longtouch: true,
                    },
                    Screen::Status {
                        title: "Backup created".into(),
                        success: true,
                    }
                ]
            );

            let seed = crate::keystore::copy_seed(&mut mock_hal).await.unwrap();
            assert_eq!(seed.len(), host_entropy.len());
            mock_hal.ui = crate::hal::testing::TestingUi::new();
            assert!(matches!(
                crate::pb::Response::decode(
                    make_request(
                        &mut mock_hal,
                        (crate::pb::Request {
                            request: Some(crate::pb::request::Request::CheckBackup(
                                crate::pb::CheckBackupRequest { silent: true },
                            )),
                        })
                        .encode_to_vec()
                        .as_ref(),
                    )
                    .unwrap()
                    .as_slice(),
                )
                .unwrap(),
                crate::pb::Response {
                    response: Some(crate::pb::response::Response::CheckBackup(
                        crate::pb::CheckBackupResponse { .. }
                    )),
                }
            ));
            assert_eq!(mock_hal.ui.screens, vec![]);

            mock_hal.ui = crate::hal::testing::TestingUi::new();
            make_request(
                &mut mock_hal,
                (crate::pb::Request {
                    request: Some(crate::pb::request::Request::Reset(
                        crate::pb::ResetRequest {},
                    )),
                })
                .encode_to_vec()
                .as_ref(),
            )
            .unwrap();
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "Delete".into(),
                        body: "Delete your wallet\nfrom this device?".into(),
                        longtouch: true,
                    },
                    Screen::Status {
                        title: "Wallet deleted\nfrom this device".into(),
                        success: true,
                    }
                ]
            );

            mock_hal.ui = crate::hal::testing::TestingUi::new();
            assert!(matches!(
                crate::pb::Response::decode(
                    make_request(
                        &mut mock_hal,
                        (crate::pb::Request {
                            request: Some(crate::pb::request::Request::CheckBackup(
                                crate::pb::CheckBackupRequest { silent: true },
                            )),
                        })
                        .encode_to_vec()
                        .as_ref(),
                    )
                    .unwrap()
                    .as_slice(),
                )
                .unwrap(),
                crate::pb::Response {
                    response: Some(crate::pb::response::Response::Error(
                        crate::pb::Error { .. }
                    )),
                }
            ));
            assert_eq!(mock_hal.ui.screens, vec![]);

            mock_hal.ui = crate::hal::testing::TestingUi::new();
            let backup_id = match crate::pb::Response::decode(
                make_request(
                    &mut mock_hal,
                    (crate::pb::Request {
                        request: Some(crate::pb::request::Request::ListBackups(
                            crate::pb::ListBackupsRequest {},
                        )),
                    })
                    .encode_to_vec()
                    .as_ref(),
                )
                .unwrap()
                .as_slice(),
            )
            .unwrap()
            {
                crate::pb::Response {
                    response:
                        Some(crate::pb::response::Response::ListBackups(
                            crate::pb::ListBackupsResponse { info },
                        )),
                } => match info.as_slice() {
                    &[
                        crate::pb::BackupInfo {
                            ref id, ref name, ..
                        },
                    ] => {
                        assert_eq!(name.as_str(), "test device name");
                        id.clone()
                    }
                    _ => panic!("unexpected response"),
                },
                _ => panic!("unexpected response"),
            };
            assert_eq!(mock_hal.ui.screens, vec![]);

            mock_hal.ui = crate::hal::testing::TestingUi::new();
            mock_hal
                .ui
                .set_enter_string(Box::new(|_params| Ok("password".into())));
            assert!(matches!(
                crate::pb::Response::decode(
                    make_request(
                        &mut mock_hal,
                        (crate::pb::Request {
                            request: Some(crate::pb::request::Request::RestoreBackup(
                                crate::pb::RestoreBackupRequest {
                                    id: backup_id.clone(),
                                    timestamp: 1601281809,
                                    timezone_offset: 18000,
                                },
                            )),
                        })
                        .encode_to_vec()
                        .as_ref(),
                    )
                    .unwrap()
                    .as_slice(),
                )
                .unwrap(),
                crate::pb::Response {
                    response: Some(crate::pb::response::Response::Success(
                        crate::pb::Success { .. }
                    )),
                }
            ));
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "".into(),
                        body: "Restore from\nmicroSD backup?".into(),
                        longtouch: false,
                    },
                    Screen::Confirm {
                        title: "".into(),
                        body: format!("Name: test device name. ID: {}", backup_id.as_str()),
                        longtouch: false,
                    },
                    Screen::Confirm {
                        title: "Is now?".into(),
                        body: "Mon 2020-09-28\n13:30".into(),
                        longtouch: false,
                    },
                    Screen::Status {
                        title: "Success".into(),
                        success: true,
                    },
                    Screen::UnlockAnimationPaused,
                    Screen::UnlockAnimationPlayed,
                ]
            );

            // Restored seed is the same as the seed that was backed up.
            assert_eq!(
                seed,
                crate::keystore::copy_seed(&mut mock_hal).await.unwrap()
            );
        }
    }
}
