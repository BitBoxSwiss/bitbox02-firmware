// SPDX-License-Identifier: Apache-2.0

use crate::general::abort;
use crate::hal::ui::{CanCancel, ConfirmParams};
use crate::hal::{Memory, Ui};
use crate::i18n::I18n as _;
use crate::workflow::password;

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Confirm the entered mnemonic passphrase with the user. Returns Ok if the user confirmed it,
/// Err if the user rejected it.
pub(crate) async fn confirm_mnemonic_passphrase(
    hal: &mut impl crate::hal::Hal,
    passphrase: &str,
    from_host: bool,
) -> Result<(), crate::hal::ui::UserAbort> {
    // Accept empty passphrase without confirmation when entered on the device. Host input
    // must always be explicitly confirmed so the host cannot silently select another wallet.
    if passphrase.is_empty() {
        if from_host {
            let title = crate::tr!(hal, "Confirm");
            let body = crate::tr!(hal, "Use empty\npassphrase?");
            return hal
                .ui()
                .confirm(&ConfirmParams {
                    title: &title,
                    body: &body,
                    longtouch: true,
                    ..Default::default()
                })
                .await;
        }
        return Ok(());
    }

    let body = crate::tr!(
        hal,
        "You will be asked to\nvisually confirm your\npassphrase now."
    );
    let params = ConfirmParams {
        title: "",
        body: &body,
        accept_only: true,
        accept_is_nextarrow: true,
        ..Default::default()
    };

    hal.ui().confirm(&params).await?;

    let title = crate::tr!(hal, "Confirm");
    let params = ConfirmParams {
        title: &title,
        body: passphrase,
        kind: crate::hal::ui::ConfirmKind::Passphrase,
        scrollable: true,
        longtouch: true,
        ..Default::default()
    };

    hal.ui().confirm(&params).await
}

/// Enter the passphrase without confirmation. Dropping this future discards partial input.
pub(crate) async fn enter_mnemonic_passphrase(
    hal: &mut impl crate::hal::Hal,
) -> zeroize::Zeroizing<alloc::string::String> {
    let title = crate::tr!(hal, "Optional passphrase");
    password::enter(
        hal,
        &title,
        password::PasswordType::Bip39Passphrase,
        CanCancel::No,
    )
    .await
    .expect("not cancelable and does not call memory functions")
}

/// Enter and visually confirm the passphrase. Dropping this future discards partial input.
async fn enter_and_confirm_mnemonic_passphrase(
    hal: &mut impl crate::hal::Hal,
) -> zeroize::Zeroizing<alloc::string::String> {
    // Loop until the user confirms.
    loop {
        let passphrase = enter_mnemonic_passphrase(hal).await;

        if let Ok(()) = confirm_mnemonic_passphrase(hal, passphrase.as_str(), false).await {
            return passphrase;
        }
        let status = crate::tr!(hal, "Please try again");
        hal.ui().status(&status, false).await;
    }
}

#[derive(Debug)]
pub enum UnlockError {
    UserAbort,
    IncorrectPassword,
    Memory,
    Generic,
}

impl core::convert::From<password::EnterError> for UnlockError {
    fn from(error: password::EnterError) -> Self {
        match error {
            password::EnterError::Cancelled => UnlockError::UserAbort,
            password::EnterError::Memory => UnlockError::Memory,
        }
    }
}

async fn maybe_confirm_remaining_unlock_attempts(
    hal: &mut impl crate::hal::Hal,
    can_cancel: CanCancel,
) -> Result<(), crate::hal::ui::UserAbort> {
    let remaining = crate::keystore::get_remaining_unlock_attempts(hal);
    if remaining >= crate::keystore::MAX_UNLOCK_ATTEMPTS {
        return Ok(());
    }

    // Note that `remaining` can in fact be zero, if one disconnects the BitBox after the password
    // of the last attempt was entered, but before the device was reset (if it was a wrong password)
    // or before the attempts counter was reset (if it was a correct password). In this edge case,
    // the user indeed has no more attempts remaining, and the device will reset regardless of which
    // password is entered. This might be confusing UX if it happened, but it's an extreme edge
    // case, so we purposefully don't deal with this here.

    let body: String = if remaining == 1 {
        crate::tr!(
            hal,
            "This is your LAST\npassword attempt.\nDevice will reset\nif password is wrong."
        )
        .into_owned()
    } else {
        crate::tr_format!(
            hal,
            "You have {}\npassword attempts\nleft.",
            &[&remaining.to_string()],
        )
    };
    let title = crate::tr!(hal, "WARNING");

    hal.ui()
        .confirm(&ConfirmParams {
            title: &title,
            body: &body,
            accept_is_nextarrow: true,
            longtouch: remaining == 1,
            accept_only: matches!(can_cancel, CanCancel::No),
            ..Default::default()
        })
        .await
}

/// Prompts the user for the device password, and returns `Ok` if the keystore was successfully
/// unlocked, or `Err` if the password was incorrect.
///
/// If there were failed password attempts already, a warning is shown before the password is
/// entered.
///
/// If the keystore is already unlocked, this function does not change the state and just checks the
/// password.
pub async fn unlock_keystore(
    hal: &mut impl crate::hal::Hal,
    title: &str,
    can_cancel: CanCancel,
) -> Result<zeroize::Zeroizing<Vec<u8>>, UnlockError> {
    maybe_confirm_remaining_unlock_attempts(hal, can_cancel)
        .await
        .map_err(|_| UnlockError::UserAbort)?;

    let password = password::enter(
        hal,
        title,
        password::PasswordType::DevicePassword,
        can_cancel,
    )
    .await?;

    match crate::keystore::unlock(hal, &password).await {
        Ok(seed) => Ok(seed),
        Err(crate::keystore::Error::IncorrectPassword) => {
            let status = crate::tr!(hal, "Wrong password");
            hal.ui().status(&status, false).await;
            Err(UnlockError::IncorrectPassword)
        }
        Err(err) => {
            let msg = crate::tr_format!(
                hal,
                "keystore unlock failed\n{}",
                &[&crate::keystore::format_error(&err)],
            );
            hal.ui().status(&msg, false).await;
            Err(UnlockError::Generic)
        }
    }
}

/// Performs the BIP39 keystore unlock, including unlock animation. If the optional passphrase
/// feature is enabled, the user will be asked for the passphrase.
///
/// `unlock_animation` must already be on the screen stack. It stays paused on the first frame
/// while the workflow transitions from password entry to the BIP39 unlock, then starts playing
/// immediately before the BIP39 unlock work begins.
pub async fn unlock_bip39<H: crate::hal::Hal>(
    hal: &mut H,
    seed: &[u8],
    unlock_animation: <H::Ui as crate::hal::ui::Ui>::UnlockAnimation,
) {
    // Empty passphrase by default.
    let mut mnemonic_passphrase = zeroize::Zeroizing::new("".into());

    // If setting activated, get the passphrase from the user.
    if hal.memory().is_mnemonic_passphrase_enabled() {
        mnemonic_passphrase = enter_and_confirm_mnemonic_passphrase(hal).await;
    }

    unlock_bip39_with_passphrase(hal, seed, &mnemonic_passphrase, unlock_animation).await;
}

/// Derive the selected wallet and play the already-created unlock animation.
async fn unlock_bip39_with_passphrase<H: crate::hal::Hal>(
    hal: &mut H,
    seed: &[u8],
    mnemonic_passphrase: &str,
    unlock_animation: <H::Ui as crate::hal::ui::Ui>::UnlockAnimation,
) {
    let result = {
        let crate::hal::HalSubsystems {
            ui,
            eeprom,
            random,
            securechip,
            memory,
            ..
        } = hal.as_mut();
        let mut keystore_hal =
            crate::keystore::KeystoreHalImpl::new(eeprom, memory, random, securechip);

        let ((), result) = futures_lite::future::zip(
            ui.unlock_animation_play(unlock_animation),
            crate::keystore::unlock_bip39(
                &mut keystore_hal,
                seed,
                mnemonic_passphrase,
                // for the simulator, we don't yield at all, otherwise unlock becomes very slow in the
                // simulator.
                #[cfg(any(feature = "c-unit-testing", feature = "simulator-graphical"))]
                async || {},
                // we yield every time to keep the processing time per iteration to a minimum.
                #[cfg(not(any(feature = "c-unit-testing", feature = "simulator-graphical")))]
                futures_lite::future::yield_now,
            ),
        )
        .await;
        result
    };

    if result.is_err() {
        abort(hal, "bip39 unlock failed");
    }
}

/// Invokes the unlock workflow. This function does not finish until the keystore is unlocked, or
/// the device is reset due to too many failed unlock attempts.
///
/// If the optional passphrase feature is enabled, the passphrase will also be entered by the
/// user. Otherwise, the empty "" passphrase is used by default.
///
/// Returns Ok on success, Err if the device cannot be unlocked because it was not initialized.
pub async fn unlock(hal: &mut impl crate::hal::Hal) -> Result<(), ()> {
    if !hal.memory().is_initialized() {
        return Err(());
    }

    unlock_with_passphrase(hal, async |hal| {
        Ok(enter_and_confirm_mnemonic_passphrase(hal).await)
    })
    .await
}

/// A cancelled or failed attempt must not leave the password-unlocked seed behind. The
/// guard is only created for a locked device and is disarmed after successful BIP39 unlock.
struct UnlockGuard(bool);

impl Drop for UnlockGuard {
    fn drop(&mut self) {
        if self.0 {
            crate::keystore::lock();
        }
    }
}

/// Unlock an initialized device, leaving an already unlocked wallet unchanged.
/// `enter_passphrase` must return a confirmed passphrase. It is called only when the optional
/// passphrase feature is enabled. Errors and cancellation relock the keystore.
pub(crate) async fn unlock_with_passphrase<H: crate::hal::Hal, E>(
    hal: &mut H,
    enter_passphrase: impl AsyncFnOnce(&mut H) -> Result<zeroize::Zeroizing<alloc::string::String>, E>,
) -> Result<(), E> {
    if !crate::keystore::is_locked() {
        return Ok(());
    }

    let mut guard = UnlockGuard(true);
    let unlock_animation = hal.ui().unlock_animation_create();

    // Loop unlock until the password is correct or the device resets.
    let seed = loop {
        let title = crate::tr!(hal, "Enter password");
        if let Ok(seed) = unlock_keystore(hal, &title, CanCancel::No).await {
            break seed;
        }
    };

    let passphrase = if hal.memory().is_mnemonic_passphrase_enabled() {
        enter_passphrase(hal).await?
    } else {
        zeroize::Zeroizing::new(alloc::string::String::new())
    };
    unlock_bip39_with_passphrase(hal, &seed, &passphrase, unlock_animation).await;
    guard.0 = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;
    use crate::keystore::testing::{mock_unlocked, mock_unlocked_using_mnemonic};
    use alloc::boxed::Box;

    use hex_lit::hex;

    #[async_test::test]
    async fn test_unlock_success() {
        let mut password_entered = false;
        let mut mock_hal = TestingHal::new();

        // Set up an initialized wallet with password
        crate::keystore::encrypt_and_store_seed(
            &mut mock_hal,
            &hex!("c7940c13479b8d9a6498f4e50d5a42e0d617bc8e8ac9f2b8cecf97e94c2b035c"),
            "password",
        )
        .await
        .unwrap();

        mock_hal.memory.set_initialized().unwrap();

        // Lock the keystore to simulate the normal locked state
        crate::keystore::lock();

        mock_hal.ui.set_enter_string(Box::new(|_params| {
            password_entered = true;
            Ok("password".into())
        }));
        mock_hal.securechip.event_counter_reset();
        assert_eq!(unlock(&mut mock_hal).await, Ok(()));
        // 6 for keystore unlock, 1 for keystore bip39 unlock.
        assert_eq!(mock_hal.securechip.get_event_counter(), 6);

        assert!(!crate::keystore::is_locked());
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::UnlockAnimationPaused, Screen::UnlockAnimationPlayed,]
        );

        assert_eq!(
            crate::keystore::copy_bip39_seed(&mut mock_hal)
                .await
                .unwrap()
                .as_slice(),
            &hex!(
                "cff4b263e5b0eb299e5fd35fcd09988f6b14e5b464f8d18fb84b152f889dd2a30550f4c2b346cae825ffedd4a87fc63fc12a9433de5125b6c7fdbc5eab0c590b"
            ),
        );

        drop(mock_hal); // to remove mutable borrow of `password_entered`
        assert!(password_entered);
    }

    #[async_test::test]
    async fn test_unlock_retry_uses_same_unlock_animation_handle() {
        let mut password_entries = 0;
        let mut mock_hal = TestingHal::new();

        crate::keystore::encrypt_and_store_seed(
            &mut mock_hal,
            &hex!("c7940c13479b8d9a6498f4e50d5a42e0d617bc8e8ac9f2b8cecf97e94c2b035c"),
            "password",
        )
        .await
        .unwrap();
        mock_hal.memory.set_initialized().unwrap();
        crate::keystore::lock();

        mock_hal.ui.set_enter_string(Box::new(|_params| {
            password_entries += 1;
            match password_entries {
                1 => Ok("wrong password".into()),
                2 => Ok("password".into()),
                _ => panic!("too many user inputs"),
            }
        }));

        assert_eq!(unlock(&mut mock_hal).await, Ok(()));

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::UnlockAnimationPaused,
                Screen::Status {
                    title: "Wrong password".into(),
                    success: false,
                },
                Screen::Confirm {
                    title: "WARNING".into(),
                    body: format!(
                        "You have {}\npassword attempts\nleft.",
                        crate::keystore::MAX_UNLOCK_ATTEMPTS - 1
                    ),
                    longtouch: false,
                },
                Screen::UnlockAnimationPlayed,
            ],
        );

        drop(mock_hal); // to remove mutable borrow of `password_entries`
        assert_eq!(password_entries, 2);
    }

    #[async_test::test]
    async fn test_unlock_keystore_wrong_password() {
        let mut password_entered = false;
        let mut mock_hal = TestingHal::new();

        // Set up an initialized wallet with password
        crate::keystore::encrypt_and_store_seed(
            &mut mock_hal,
            &hex!("c7940c13479b8d9a6498f4e50d5a42e0d617bc8e8ac9f2b8cecf97e94c2b035c"),
            "password",
        )
        .await
        .unwrap();

        mock_hal.memory.set_initialized().unwrap();

        // Lock the keystore to simulate the normal locked state
        crate::keystore::lock();

        mock_hal.ui.set_enter_string(Box::new(|_params| {
            password_entered = true;
            Ok("wrong password".into())
        }));

        mock_hal.securechip.event_counter_reset();
        assert!(matches!(
            unlock_keystore(&mut mock_hal, "title", CanCancel::No,).await,
            Err(UnlockError::IncorrectPassword),
        ));
        assert_eq!(mock_hal.securechip.get_event_counter(), 4);

        // Checks that the device is locked.
        assert!(crate::keystore::copy_seed(&mut mock_hal).await.is_err());

        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Status {
                title: "Wrong password".into(),
                success: false,
            },],
        );

        drop(mock_hal); // to remove mutable borrow of `password_entered`
        assert!(password_entered);
    }

    #[async_test::test]
    async fn test_unlock_keystore_warning_before_password() {
        let mut password_entered = false;
        let mut mock_hal = TestingHal::new();

        // Set up an initialized wallet with password
        crate::keystore::encrypt_and_store_seed(
            &mut mock_hal,
            &hex!("c7940c13479b8d9a6498f4e50d5a42e0d617bc8e8ac9f2b8cecf97e94c2b035c"),
            "password",
        )
        .await
        .unwrap();

        mock_hal.memory.set_initialized().unwrap();

        // Lock the keystore to simulate the normal locked state
        crate::keystore::lock();

        mock_hal.eeprom.set_unlock_attempts_for_testing(1);

        mock_hal.ui.set_enter_string(Box::new(|_params| {
            password_entered = true;
            Ok("wrong password".into())
        }));

        assert!(matches!(
            unlock_keystore(&mut mock_hal, "title", CanCancel::No,).await,
            Err(UnlockError::IncorrectPassword),
        ));

        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "WARNING".into(),
                    body: "You have 9\npassword attempts\nleft.".into(),
                    longtouch: false,
                },
                Screen::Status {
                    title: "Wrong password".into(),
                    success: false,
                },
            ],
        );

        drop(mock_hal); // to remove mutable borrow of `password_entered`
        assert!(password_entered);
    }

    #[async_test::test]
    async fn test_unlock_keystore_last_attempt_warning() {
        let mut mock_hal = TestingHal::new();

        mock_hal
            .eeprom
            .set_unlock_attempts_for_testing(crate::keystore::MAX_UNLOCK_ATTEMPTS - 1);

        mock_hal.ui.abort_nth(0);

        assert!(matches!(
            unlock_keystore(&mut mock_hal, "title", CanCancel::No,).await,
            Err(UnlockError::UserAbort),
        ));

        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "WARNING".into(),
                body:
                    "This is your LAST\npassword attempt.\nDevice will reset\nif password is wrong."
                        .into(),
                longtouch: true,
            }],
        );
    }
}
