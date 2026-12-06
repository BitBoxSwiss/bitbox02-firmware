// SPDX-License-Identifier: Apache-2.0

use crate::pb;

pub(super) mod error;

#[cfg(feature = "app-ethereum")]
pub mod ethereum;

#[cfg(any(feature = "app-bitcoin", feature = "app-litecoin"))]
pub mod bitcoin;
#[cfg(any(feature = "app-bitcoin", feature = "app-litecoin"))]
pub(crate) mod payment_request;

#[cfg(feature = "app-cardano")]
mod cardano;

mod backup;
mod bip85;
#[cfg(feature = "bitboxsync")]
mod bitboxsync;
mod bluetooth;
mod change_password;
mod device_info;
mod electrum;
mod reset;
mod restore;
mod rootfingerprint;
mod sdcard;
mod set_device_language;
mod set_device_name;
mod set_mnemonic_passphrase_enabled;
mod set_password;
mod show_mnemonic;
mod system;
mod unlock;

use alloc::vec::Vec;

use error::{Error, make_error};
use pb::request::Request;
use pb::response::Response;
use prost::Message;

use crate::hal::{Memory, Sd};

/// Encodes a protobuf Response message.
pub fn encode(response: Response) -> Vec<u8> {
    let response = pb::Response {
        response: Some(response),
    };
    response.encode_to_vec()
}

/// Decodes a protofbuf Request message.
pub fn decode(input: &[u8]) -> Result<Request, Error> {
    match pb::Request::decode(input) {
        Ok(pb::Request {
            request: Some(request),
        }) => Ok(request),
        _ => Err(Error::InvalidInput),
    }
}

#[cfg(any(feature = "app-bitcoin", feature = "app-litecoin"))]
async fn process_api_btc(
    hal: &mut impl crate::hal::Hal,
    request: &Request,
) -> Result<Response, Error> {
    match request {
        Request::BtcPub(request) => bitcoin::process_pub(hal, request).await,
        Request::BtcSignInit(request) => bitcoin::signtx::process(hal, request).await,
        Request::Btc(pb::BtcRequest {
            request: Some(request),
        }) => bitcoin::process_api(hal, request)
            .await
            .map(|r| Response::Btc(pb::BtcResponse { response: Some(r) })),
        _ => Err(Error::Generic),
    }
}

#[cfg(not(any(feature = "app-bitcoin", feature = "app-litecoin")))]
async fn process_api_btc(
    _hal: &mut impl crate::hal::Hal,
    _request: &Request,
) -> Result<Response, Error> {
    Err(Error::Disabled)
}

/// Checks if the device is ready to accept/handle an api endpoint.
fn can_call(hal: &mut impl crate::hal::Hal, request: &Request) -> bool {
    // We have four main states:
    // Creating a wallet on an uninitialized device goes from Uninitialized to Seeded, and then to
    // `Initialized*` after a microSD backup or confirmation of the recovery words.
    // Restoring from a backup or recovery words goes straight to `Initialized*`.
    // Each state has a set of valid api calls associated.
    enum State {
        // Uninitialized (reset).
        Uninitialized,
        // Seeded (password defined, seed created/loaded).
        Seeded,
        // InitializedAndLocked (wallet setup or recovery completed, keystore locked).
        InitializedAndLocked,
        // InitializedAndUnlocked (wallet setup or recovery completed, keystore unlocked).
        InitializedAndUnlocked,
    }
    let state: State = if hal.memory().is_initialized() {
        if crate::keystore::is_locked() {
            State::InitializedAndLocked
        } else {
            State::InitializedAndUnlocked
        }
    } else if hal.memory().is_seeded() {
        State::Seeded
    } else {
        State::Uninitialized
    };

    match request {
        Request::Unlock(_) => true,
        Request::UnlockContinue(_) | Request::UnlockHostInfo(_) => false,
        // Deprecated call, last used in v1.0.0.
        Request::PerformAttestation(_) => false,
        Request::DeviceInfo(_)
        | Request::Reboot(_)
        | Request::DeviceName(_)
        | Request::DeviceLanguage(_)
        | Request::CheckSdcard(_)
        | Request::InsertRemoveSdcard(_)
        | Request::ListBackups(_)
        | Request::Bluetooth(_) => matches!(
            state,
            State::Uninitialized | State::Seeded | State::InitializedAndUnlocked
        ),
        Request::SetPassword(_) | Request::RestoreBackup(_) | Request::RestoreFromMnemonic(_) => {
            matches!(state, State::Uninitialized | State::Seeded)
        }
        Request::CreateBackup(_) | Request::ShowMnemonic(_) => {
            matches!(state, State::Seeded | State::InitializedAndUnlocked)
        }
        Request::Fingerprint(_)
        | Request::ElectrumEncryptionKey(_)
        | Request::BtcPub(_)
        | Request::Btc(_)
        | Request::BtcSignInit(_)
        | Request::CheckBackup(_)
        | Request::SetMnemonicPassphraseEnabled(_)
        | Request::Eth(_)
        | Request::Reset(_)
        | Request::Cardano(_)
        | Request::Bip85(_)
        | Request::BitboxSync(_)
        | Request::ChangePassword(_) => {
            matches!(state, State::InitializedAndUnlocked)
        }
        // These are streamed asynchronously using the `next_request()` primitive in
        // bitcoin/signtx.rs and are not handled directly.
        Request::BtcSignInput(_) | Request::BtcSignOutput(_) => false,
    }
}

/// Handle a protobuf api call.
async fn process_api(hal: &mut impl crate::hal::Hal, request: &Request) -> Result<Response, Error> {
    match request {
        Request::Unlock(_) => unlock::process(hal).await,
        Request::Reboot(request) => system::reboot_to_bootloader(hal, request).await,
        Request::DeviceInfo(_) => device_info::process(hal).await,
        Request::DeviceName(request) => set_device_name::process(hal, request).await,
        Request::DeviceLanguage(request) => set_device_language::process(hal, request).await,
        Request::SetPassword(request) => set_password::process(hal, request).await,
        Request::ChangePassword(_) => change_password::process(hal).await,
        Request::Reset(_) => reset::process(hal).await,
        Request::SetMnemonicPassphraseEnabled(request) => {
            set_mnemonic_passphrase_enabled::process(hal, request).await
        }
        Request::InsertRemoveSdcard(request) => sdcard::process(hal, request).await,
        Request::ListBackups(_) => backup::list(hal).await,
        Request::CheckSdcard(_) => Ok(Response::CheckSdcard(pb::CheckSdCardResponse {
            inserted: hal.sd().sdcard_inserted().await,
        })),
        Request::CheckBackup(request) => backup::check(hal, request).await,
        Request::CreateBackup(request) => backup::create(hal, request).await,
        Request::RestoreBackup(request) => restore::from_file(hal, request).await,
        Request::ShowMnemonic(_) => show_mnemonic::process(hal).await,
        Request::RestoreFromMnemonic(request) => restore::from_mnemonic(hal, request).await,
        Request::ElectrumEncryptionKey(request) => electrum::process(hal, request).await,

        #[cfg(feature = "app-ethereum")]
        Request::Eth(pb::EthRequest {
            request: Some(request),
        }) => ethereum::process_api(hal, request)
            .await
            .map(|r| Response::Eth(pb::EthResponse { response: Some(r) })),
        #[cfg(not(feature = "app-ethereum"))]
        Request::Eth(_) => Err(Error::Disabled),

        Request::Fingerprint(pb::RootFingerprintRequest {}) => rootfingerprint::process(),
        request @ Request::BtcPub(_)
        | request @ Request::Btc(_)
        | request @ Request::BtcSignInit(_) => process_api_btc(hal, request).await,

        #[cfg(feature = "app-cardano")]
        Request::Cardano(pb::CardanoRequest {
            request: Some(request),
        }) => cardano::process_api(hal, request)
            .await
            .map(|r| Response::Cardano(pb::CardanoResponse { response: Some(r) })),
        #[cfg(not(feature = "app-cardano"))]
        Request::Cardano(_) => Err(Error::Disabled),
        Request::Bip85(request) => bip85::process(hal, request).await,
        #[cfg(feature = "bitboxsync")]
        Request::BitboxSync(request) => bitboxsync::process(hal, request).await,
        #[cfg(not(feature = "bitboxsync"))]
        Request::BitboxSync(_) => Err(Error::Disabled),
        Request::Bluetooth(pb::BluetoothRequest {
            request: Some(request),
        }) => bluetooth::process_api(hal, request)
            .await
            .map(|r| Response::Bluetooth(pb::BluetoothResponse { response: Some(r) })),
        _ => Err(Error::InvalidInput),
    }
}

/// Handle a protobuf api call.
///
/// `input` is a hww.proto Request message, protobuf encoded.
/// Returns a protobuf encoded hww.proto Response message.
pub async fn process(hal: &mut impl crate::hal::Hal, input: Vec<u8>) -> Vec<u8> {
    // An invalid standalone request can also contain a host passphrase.
    let input = zeroize::Zeroizing::new(input);
    let request = match decode(&input[..]) {
        Ok(request) => request,
        Err(err) => return encode(make_error(err)),
    };
    if !can_call(hal, &request) {
        return encode(make_error(Error::InvalidState));
    }

    match process_api(hal, &request).await {
        Ok(response) => encode(response),
        Err(error) => encode(make_error(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::{Memory, testing::TestingHal};

    #[test]
    fn test_can_call_device_language_initialized_and_locked() {
        let mut hal = TestingHal::new();
        hal.memory.set_initialized().unwrap();
        crate::keystore::lock();
        assert!(!can_call(
            &mut hal,
            &Request::DeviceLanguage(pb::SetDeviceLanguageRequest {
                language: "de".into(),
            })
        ));
    }
}
