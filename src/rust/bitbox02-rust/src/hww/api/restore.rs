// SPDX-License-Identifier: Apache-2.0

use super::Error;
use crate::hal::ui::ConfirmParams;
use crate::i18n::I18n as _;
use crate::pb;

use pb::response::Response;

#[cfg(feature = "app-u2f")]
use crate::hal::SecureChip;
use crate::hal::{Memory, Ui};
use crate::workflow::{password, unlock};

async fn finish_restore(hal: &mut impl crate::hal::Hal, _timestamp: u32) -> Result<(), Error> {
    // A retained seed must not be left in the pre-backup state if the host disconnects.
    #[cfg(feature = "app-u2f")]
    let _guard = crate::async_usb::prevent_cancellation();
    #[cfg(feature = "app-u2f")]
    {
        // Ignore error - the U2F counter not being set can lead to problems with U2F, but it should
        // not fail the recovery, so the user can access their coins.
        let _ = hal.securechip().u2f_counter_set(_timestamp).await;
    }
    hal.memory().set_initialized().or(Err(Error::Memory))
}

pub async fn from_file(
    hal: &mut impl crate::hal::Hal,
    request: &pb::RestoreBackupRequest,
) -> Result<Response, Error> {
    // This is a separate screen because 'Restore from microSD backup?' does not fit in the title field.
    let body = crate::tr!(hal, "Restore from\nmicroSD backup?");
    hal.ui()
        .confirm(&ConfirmParams {
            body: &body,
            accept_is_nextarrow: true,
            ..Default::default()
        })
        .await?;

    let (data, metadata) = match crate::backup::load(hal, &request.id).await {
        Ok(d) => d,
        Err(_) => {
            let status = crate::tr!(hal, "Could not\nrestore backup");
            hal.ui().status(&status, false).await;
            return Err(Error::Generic);
        }
    };

    let device_name = {
        let ui = hal.ui();
        crate::backup::sanitize_name(&metadata.name, |c| ui.has_glyph(c))
    };
    let body = crate::tr_format!(hal, "Name: {}. ID: {}", &[&device_name, &request.id]);
    hal.ui()
        .confirm(&ConfirmParams {
            body: &body,
            scrollable: true,
            accept_is_nextarrow: true,
            ..Default::default()
        })
        .await?;

    #[cfg(feature = "app-u2f")]
    {
        let datetime_string = hal
            .tr_datetime(request.timestamp, request.timezone_offset, false)
            .map_err(|_| Error::InvalidInput)?;
        let title = crate::tr!(hal, "Is now?");
        let params = ConfirmParams {
            title: &title,
            body: &datetime_string,
            accept_is_nextarrow: true,
            ..Default::default()
        };
        hal.ui().confirm(&params).await?;
    }

    let password = password::enter_twice(hal).await?;
    let unlock_animation = hal.ui().unlock_animation_create();
    let seed = data.get_seed();
    if let Err(err) = crate::keystore::encrypt_and_store_seed(hal, seed, &password).await {
        drop(unlock_animation);
        let mut status = crate::tr!(hal, "Could not\nrestore backup").into_owned();
        status.push('\n');
        status.push_str(&crate::keystore::format_error(&err));
        hal.ui().status(&status, false).await;
        return Err(Error::Generic);
    }

    // Ignore error here. Missing birthdate should not abort an otherwise successful restore.
    let _ = hal.memory().set_seed_birthdate(data.0.birthdate);

    finish_restore(hal, request.timestamp).await?;

    // Ignore non-critical error.
    let _ = hal.memory().set_device_name(&device_name);

    unlock::unlock_bip39(hal, seed, unlock_animation).await;
    Ok(Response::Success(pb::Success {}))
}

pub async fn from_mnemonic(
    hal: &mut impl crate::hal::Hal,
    #[cfg_attr(not(feature = "app-u2f"), allow(unused_variables))]
    &pb::RestoreFromMnemonicRequest {
        timestamp,
        timezone_offset,
    }: &pb::RestoreFromMnemonicRequest,
) -> Result<Response, Error> {
    #[cfg(feature = "app-u2f")]
    {
        let datetime_string = hal
            .tr_datetime(timestamp, timezone_offset, false)
            .map_err(|_| Error::InvalidInput)?;
        let title = crate::tr!(hal, "Is now?");
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &datetime_string,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;
    }

    let language = hal.memory().get_device_language();
    let mnemonic = crate::workflow::mnemonic::get_with_language(hal.ui(), language).await?;
    let seed = match crate::bip39::mnemonic_to_seed(&mnemonic) {
        Ok(seed) => seed,
        Err(()) => {
            let status = crate::tr!(hal, "Recovery words\ninvalid");
            hal.ui().status(&status, false).await;
            return Err(Error::Generic);
        }
    };
    let status = crate::tr!(hal, "Recovery words\nvalid");
    hal.ui().status(&status, true).await;

    // If entering password fails (repeat password does not match the first), we don't want to abort
    // the process immediately. We break out only if the user confirms.
    let password = loop {
        match password::enter_twice(hal).await {
            Err(password::EnterTwiceError::DoNotMatch) => {
                let body = crate::tr!(hal, "Passwords\ndo not match.\nTry again?");
                hal.ui()
                    .confirm(&ConfirmParams {
                        title: "",
                        body: &body,
                        ..Default::default()
                    })
                    .await?;
            }
            Err(err @ password::EnterTwiceError::EnterError(_)) => return Err(err.into()),
            Ok(password) => break password,
        }
    };
    let unlock_animation = hal.ui().unlock_animation_create();

    if let Err(err) = crate::keystore::encrypt_and_store_seed(hal, &seed, &password).await {
        drop(unlock_animation);
        let mut status = crate::tr!(hal, "Could not\nrestore backup").into_owned();
        status.push('\n');
        status.push_str(&crate::keystore::format_error(&err));
        hal.ui().status(&status, false).await;
        return Err(Error::Generic);
    };

    finish_restore(hal, timestamp).await?;

    unlock::unlock_bip39(hal, &seed, unlock_animation).await;
    Ok(Response::Success(pb::Success {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::{Screen, TestingHal};

    use alloc::boxed::Box;
    use alloc::vec::Vec;

    #[cfg(feature = "app-u2f")]
    #[async_test::test]
    async fn test_finish_restore_prevents_cancellation() {
        let mut hal = TestingHal::new();
        hal.securechip.mock_u2f_counter_set_pending_once = true;
        {
            let mut restore = core::pin::pin!(finish_restore(&mut hal, 42));
            assert!(
                futures_lite::future::poll_once(restore.as_mut())
                    .await
                    .is_none()
            );
            assert!(!crate::async_usb::try_cancel());
            restore.await.unwrap();
        }
        assert!(hal.memory.is_initialized());
        assert_eq!(hal.securechip.get_u2f_counter(), 42);
        assert!(crate::async_usb::try_cancel());
    }

    #[async_test::test]
    async fn test_from_file_legacy_backup_name() {
        crate::keystore::lock();
        let seed = [0x42; 32];
        let mut mock_hal = TestingHal::new();
        crate::backup::create(&mut mock_hal, &seed, "Bït\nBox\t", 0, 0)
            .await
            .unwrap();
        let id = crate::backup::id(&seed);
        mock_hal
            .ui
            .set_enter_string(Box::new(|_| Ok("password".into())));

        assert_eq!(
            from_file(
                &mut mock_hal,
                &pb::RestoreBackupRequest {
                    id: id.clone(),
                    timestamp: 0,
                    timezone_offset: 0,
                },
            )
            .await,
            Ok(Response::Success(pb::Success {}))
        );
        assert_eq!(
            mock_hal.ui.screens[1],
            Screen::Confirm {
                title: "".into(),
                body: format!("Name: Bït?Box?. ID: {id}"),
                longtouch: false,
            }
        );
        assert_eq!(mock_hal.memory.get_device_name(), "Bït?Box?");
    }

    #[async_test::test]
    async fn test_from_mnemonic() {
        crate::keystore::lock();
        let mnemonic_words: Vec<&str> = "boring mistake dish oyster truth pigeon viable emerge sort crash wire portion cannon couple enact box walk height pull today solid off enable tide"
            .split(' ')
            .collect();
        let mut password_entries = 0usize;
        let mut mock_hal = TestingHal::new();
        mock_hal.ui.set_enter_string(Box::new(|params| {
            password_entries += 1;
            match password_entries {
                1 => assert_eq!(params.title, "Set password"),
                2 => assert_eq!(params.title, "Repeat password"),
                _ => panic!("too many password user inputs"),
            }
            Ok("password".into())
        }));
        mock_hal.ui.prepare_get_mnemonic_24_words(&mnemonic_words);

        mock_hal.securechip.event_counter_reset();
        assert_eq!(
            from_mnemonic(
                &mut mock_hal,
                &pb::RestoreFromMnemonicRequest {
                    timestamp: 0,
                    timezone_offset: 0,
                }
            )
            .await,
            Ok(Response::Success(pb::Success {}))
        );
        assert_eq!(mock_hal.securechip.get_event_counter(), 5);

        assert!(!crate::keystore::is_locked());
        assert!(mock_hal.memory.is_initialized());
        // Seed of hardcoded phrase used in unit tests:
        // boring mistake dish oyster truth pigeon viable emerge sort crash wire portion cannon couple enact box walk height pull today solid off enable tide
        assert_eq!(
            hex::encode(crate::keystore::copy_seed(&mut mock_hal).await.unwrap()),
            "19f1bcfccf3e9d497cd245cf864ff0d42216625258d4f68d56b571aceb329257"
        );
        assert_eq!(
            hex::encode(
                crate::keystore::copy_bip39_seed(&mut mock_hal)
                    .await
                    .unwrap()
            ),
            "257724bccc8858cfe565b456b01263a4a6a45184fab4531f5c199649207a74e74c399a01d4f957258c05cee818369b31404c884a4b7a29ff6886bae6700fb56a"
        );

        drop(mock_hal); // to remove mutable borrow of password_entries
        assert_eq!(password_entries, 2);
    }
}
