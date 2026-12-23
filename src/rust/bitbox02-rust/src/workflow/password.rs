// SPDX-License-Identifier: Apache-2.0

use crate::hal::memory::{Platform, SecurechipType};
use crate::hal::ui::{CanCancel, ConfirmParams, UserAbort};
use crate::hal::{Memory, Ui};
use crate::i18n::I18n as _;

use alloc::string::{String, ToString};

async fn prompt_cancel(hal: &mut impl crate::hal::Hal) -> Result<(), crate::hal::ui::UserAbort> {
    let body = crate::tr!(hal, "Do you really\nwant to cancel?");
    hal.ui()
        .confirm(&ConfirmParams {
            body: &body,
            ..Default::default()
        })
        .await
}

pub enum PasswordType {
    /// The password to be entered is the device unlock password.
    DevicePassword,
    /// The password to be entered is the BIP39 passphrase.
    Bip39Passphrase,
}

#[derive(Debug)]
pub enum EnterError {
    Memory,
    Cancelled,
}

/// If `can_cancel` is `Yes`, the workflow can be cancelled.
/// If it is no, the result is always `Ok(())`.
///
/// Example:
/// ```no_run
/// let pw = enter(hal, "Enter password", PassswordType::DevicePassword, CanCancel::No).await.unwrap();
/// // use pw.
/// ```
pub async fn enter(
    hal: &mut impl crate::hal::Hal,
    title: &str,
    password_type: PasswordType,
    can_cancel: CanCancel,
) -> Result<zeroize::Zeroizing<String>, EnterError> {
    let params = crate::hal::ui::EnterStringParams {
        title,
        hide: true,
        special_chars: match password_type {
            PasswordType::DevicePassword => false,
            PasswordType::Bip39Passphrase => true,
        },
        passphrase: match password_type {
            PasswordType::DevicePassword => false,
            PasswordType::Bip39Passphrase => true,
        },
        pin: match password_type {
            PasswordType::DevicePassword => true,
            PasswordType::Bip39Passphrase => false,
        },
        longtouch: true,
        default_to_digits: match password_type {
            PasswordType::DevicePassword => {
                match hal
                    .memory()
                    .get_securechip_type()
                    .map_err(|_| EnterError::Memory)?
                {
                    SecurechipType::Atecc => false,
                    SecurechipType::Optiga => true,
                }
            }
            PasswordType::Bip39Passphrase => false,
        },
        ..Default::default()
    };

    loop {
        match hal.ui().enter_string(&params, can_cancel, "").await {
            Ok(pw) => return Ok(pw),
            Err(UserAbort) => match prompt_cancel(hal).await {
                Ok(()) => return Err(EnterError::Cancelled),
                Err(UserAbort) => {}
            },
        }
    }
}

pub enum EnterTwiceError {
    DoNotMatch,
    EnterError(EnterError),
}

impl core::convert::From<EnterError> for EnterTwiceError {
    fn from(error: EnterError) -> Self {
        EnterTwiceError::EnterError(error)
    }
}

/// Prompt the user to enter a password twice. Warn for passwords shorter than
/// 5 characters on BitBox02 Classic and 4 on other devices. Returns `Err` if
/// the passwords do not match, or if the user aborts at the warning.
///
/// Example:
/// ```no_run
/// let pw = enter_twice().await.unwrap();
/// // use pw.
pub async fn enter_twice(
    hal: &mut impl crate::hal::Hal,
) -> Result<zeroize::Zeroizing<String>, EnterTwiceError> {
    let title = crate::tr!(hal, "Set password");
    let password = enter(hal, &title, PasswordType::DevicePassword, CanCancel::Yes).await?;
    let title = crate::tr!(hal, "Repeat password");
    let password_repeat = enter(hal, &title, PasswordType::DevicePassword, CanCancel::Yes).await?;
    if password.as_str() != password_repeat.as_str() {
        let status = crate::tr!(hal, "Passwords\ndo not match");
        hal.ui().status(&status, false).await;
        return Err(EnterTwiceError::DoNotMatch);
    }
    let warning_threshold = match hal
        .memory()
        .get_platform()
        .map_err(|_| EnterError::Memory)?
    {
        Platform::BitBox02 => 5,
        Platform::BitBox02Plus | Platform::BitBox03 => 4,
    };
    if password.as_str().len() < warning_threshold {
        let title = crate::tr!(hal, "WARNING");
        let body = crate::tr_format!(
            hal,
            "Your password\n has fewer than\n {} characters.\nContinue?",
            &[&warning_threshold.to_string()],
        );
        loop {
            match hal
                .ui()
                .confirm(&ConfirmParams {
                    title: &title,
                    body: &body,
                    longtouch: true,
                    ..Default::default()
                })
                .await
            {
                Ok(()) => break,
                Err(UserAbort) => match prompt_cancel(hal).await {
                    Ok(()) => return Err(EnterTwiceError::EnterError(EnterError::Cancelled)),
                    Err(UserAbort) => {}
                },
            }
        }
    }
    let status = crate::tr!(hal, "Success");
    hal.ui().status(&status, true).await;
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::testing::{Screen, TestingHal};
    use alloc::boxed::Box;

    #[async_test::test]
    async fn test_enter_twice_short_password_warning() {
        for (platform, password, expected_threshold) in [
            (Platform::BitBox02, "1234", Some(5)),
            (Platform::BitBox02, "12345", None),
            (Platform::BitBox02Plus, "123", Some(4)),
            (Platform::BitBox02Plus, "1234", None),
            (Platform::BitBox03, "123", Some(4)),
            (Platform::BitBox03, "1234", None),
        ] {
            let mut hal = TestingHal::new();
            hal.memory.set_platform(platform);
            hal.ui.set_enter_string(Box::new(|_| Ok(password.into())));

            assert!(enter_twice(&mut hal).await.is_ok());
            let warning = hal
                .ui
                .screens
                .into_iter()
                .find(|screen| matches!(screen, Screen::Confirm { .. }));
            assert_eq!(
                warning,
                expected_threshold.map(|threshold| Screen::Confirm {
                    title: "WARNING".into(),
                    body: format!(
                        "Your password\n has fewer than\n {threshold} characters.\nContinue?"
                    ),
                    longtouch: true,
                })
            );
        }
    }

    #[async_test::test]
    async fn test_enter_default_to_digits_atecc() {
        let mut hal = TestingHal::new();
        hal.memory.set_securechip_type(SecurechipType::Atecc);
        hal.ui.set_enter_string(Box::new(|params| {
            assert!(!params.default_to_digits);
            Ok("pw".into())
        }));

        let password = enter(
            &mut hal,
            "Enter password",
            PasswordType::DevicePassword,
            CanCancel::No,
        )
        .await
        .unwrap();

        assert_eq!(password.as_str(), "pw");
    }

    #[async_test::test]
    async fn test_enter_default_to_digits_optiga() {
        let mut hal = TestingHal::new();
        hal.memory.set_securechip_type(SecurechipType::Optiga);
        hal.ui.set_enter_string(Box::new(|params| {
            assert!(params.default_to_digits);
            Ok("pw".into())
        }));

        let password = enter(
            &mut hal,
            "Enter password",
            PasswordType::DevicePassword,
            CanCancel::No,
        )
        .await
        .unwrap();

        assert_eq!(password.as_str(), "pw");
    }

    #[async_test::test]
    async fn test_enter_cancelled() {
        let mut hal = TestingHal::new();
        hal.memory.set_securechip_type(SecurechipType::Atecc);
        hal.ui.set_enter_string(Box::new(|_params| Err(UserAbort)));

        let result = enter(
            &mut hal,
            "Enter password",
            PasswordType::DevicePassword,
            CanCancel::Yes,
        )
        .await;

        assert!(matches!(result, Err(EnterError::Cancelled)));
        assert!(
            hal.ui
                .contains_confirm("", "Do you really\nwant to cancel?")
        );
    }
}
