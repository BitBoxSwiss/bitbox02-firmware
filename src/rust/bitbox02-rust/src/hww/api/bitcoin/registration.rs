// SPDX-License-Identifier: Apache-2.0

use super::Error;
use super::params;
use super::pb;
use crate::hal::ui::ConfirmParams;
use crate::i18n::I18n as _;

use alloc::string::String;

use pb::BtcCoin;
use pb::btc_register_script_config_request::XPubType;
use pb::btc_response::Response;
use pb::btc_script_config::Config;

use super::multisig::SortXpubs;

use crate::hal::ui::CanCancel;
use crate::hal::{Memory, Ui};

pub fn process_is_script_config_registered(
    hal: &mut impl crate::hal::Hal,
    request: &pb::BtcIsScriptConfigRegisteredRequest,
) -> Result<Response, Error> {
    match request.registration.as_ref() {
        Some(pb::BtcScriptConfigRegistration {
            coin,
            script_config:
                Some(pb::BtcScriptConfig {
                    config: Some(Config::Multisig(multisig)),
                }),
            keypath,
        }) => {
            let coin = BtcCoin::try_from(*coin)?;
            super::coin_enabled(coin)?;
            Ok(Response::IsScriptConfigRegistered(
                pb::BtcIsScriptConfigRegisteredResponse {
                    is_registered: super::multisig::get_name(hal, coin, multisig, keypath)?
                        .is_some(),
                },
            ))
        }
        Some(pb::BtcScriptConfigRegistration {
            coin,
            script_config:
                Some(pb::BtcScriptConfig {
                    config: Some(Config::Policy(policy)),
                }),
            ..
        }) => {
            let coin = BtcCoin::try_from(*coin)?;
            super::coin_enabled(coin)?;
            Ok(Response::IsScriptConfigRegistered(
                pb::BtcIsScriptConfigRegisteredResponse {
                    is_registered: super::policies::get_name(hal, coin, policy)
                        .map_err(|_| Error::InvalidInput)?
                        .is_some(),
                },
            ))
        }

        _ => Err(Error::InvalidInput),
    }
}

fn is_valid_name(hal: &mut impl crate::hal::Hal, name: &str) -> bool {
    let has_all_glyphs = {
        let ui = hal.ui();
        name.chars().all(|c| ui.has_glyph(c))
    };
    util::name::validate(name, bitbox_hal::memory::MULTISIG_NAME_MAX_LEN) && has_all_glyphs
}

async fn get_name(
    hal: &mut impl crate::hal::Hal,
    request: &pb::BtcRegisterScriptConfigRequest,
) -> Result<String, Error> {
    if !request.name.is_empty() {
        if !is_valid_name(hal, &request.name) {
            return Err(Error::InvalidInput);
        }
        return Ok(request.name.clone());
    }

    let title = crate::tr!(hal, "Register");
    let body = crate::tr!(hal, "Please name this\naccount");
    hal.ui()
        .confirm(&ConfirmParams {
            title: &title,
            body: &body,
            accept_is_nextarrow: true,
            ..Default::default()
        })
        .await?;

    let title = crate::tr!(hal, "Enter account name");
    let mut preset = String::new();
    loop {
        let name = hal
            .ui()
            .enter_string(
                &crate::hal::ui::EnterStringParams {
                    title: &title,
                    special_chars: true,
                    longtouch: true,
                    ..Default::default()
                },
                CanCancel::Yes,
                &preset,
            )
            .await?;
        // We truncate the user input string to fit into the maximum allowed multisig
        // account name length. This is not very nice, but it has to do until we have some
        // sort of indication in the input component.
        let name: String =
            util::strings::truncate_str(name.as_str(), bitbox_hal::memory::MULTISIG_NAME_MAX_LEN)
                .into();
        if is_valid_name(hal, &name) {
            return Ok(name);
        }
        let status = crate::tr!(hal, "Invalid name\nTry again");
        hal.ui().status(&status, false).await;
        preset = name;
    }
}

pub async fn process_register_script_config(
    hal: &mut impl crate::hal::Hal,
    request: &pb::BtcRegisterScriptConfigRequest,
) -> Result<Response, Error> {
    let title = crate::tr!(hal, "Register");
    match request.registration.as_ref() {
        Some(pb::BtcScriptConfigRegistration {
            coin,
            script_config:
                Some(pb::BtcScriptConfig {
                    config: Some(Config::Multisig(multisig)),
                }),
            keypath,
        }) => {
            let coin = BtcCoin::try_from(*coin)?;
            super::coin_enabled(coin)?;
            let coin_params = params::get(coin);
            let name = get_name(hal, request).await?;
            super::multisig::validate(hal, multisig, keypath).await?;
            let xpub_type = XPubType::try_from(request.xpub_type)?;
            super::multisig::confirm_extended(
                hal,
                &title,
                coin_params,
                &name,
                multisig,
                xpub_type,
                keypath,
            )
            .await?;
            let hash = super::multisig::get_hash(coin, multisig, SortXpubs::Yes, keypath)?;
            hal.memory().multisig_set_by_hash(&hash, &name)?;
            let status = crate::tr!(hal, "Multisig account\nregistered");
            hal.ui().status(&status, true).await;
            Ok(Response::Success(pb::BtcSuccess {}))
        }
        Some(pb::BtcScriptConfigRegistration {
            coin,
            script_config:
                Some(pb::BtcScriptConfig {
                    config: Some(Config::Policy(policy)),
                }),
            ..
        }) => {
            let coin = BtcCoin::try_from(*coin)?;
            super::coin_enabled(coin)?;
            let coin_params = params::get(coin);
            let name = get_name(hal, request).await?;
            let parsed = super::policies::parse(hal, policy, coin).await?;
            parsed
                .confirm(
                    hal,
                    &title,
                    coin_params,
                    &name,
                    super::policies::Mode::Advanced,
                )
                .await?;
            let hash = super::policies::get_hash(coin, policy)?;
            hal.memory().multisig_set_by_hash(&hash, &name)?;
            let status = crate::tr!(hal, "Policy\nregistered");
            hal.ui().status(&status, true).await;
            Ok(Response::Success(pb::BtcSuccess {}))
        }
        // Only multisig and policy registration supported for now.
        _ => Err(Error::InvalidInput),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::bip32::parse_xpub;
    use crate::keystore::testing::mock_unlocked_using_mnemonic;
    use util::bip32::HARDENED;

    use crate::hal::testing::TestingHal;

    #[async_test::test]
    async fn test_get_name_on_device_special_chars() {
        let request = pb::BtcRegisterScriptConfigRequest::default();
        let mut mock_hal = TestingHal::new();
        mock_hal
            .ui
            .set_enter_string(alloc::boxed::Box::new(|params| {
                assert!(params.special_chars);
                Ok("My-Quorum! #1".into())
            }));
        assert_eq!(
            get_name(&mut mock_hal, &request).await.unwrap(),
            "My-Quorum! #1"
        );
    }

    #[async_test::test]
    async fn test_get_name_on_device_invalid_retry() {
        let request = pb::BtcRegisterScriptConfigRequest::default();
        let mut mock_hal = TestingHal::new();
        let mut attempts = 0;
        mock_hal
            .ui
            .set_enter_string(alloc::boxed::Box::new(move |params| {
                assert!(params.special_chars);
                attempts += 1;
                match attempts {
                    1 => Ok(" leading".into()),
                    2 => Ok("trailing ".into()),
                    3 => Ok("".into()),
                    _ => Ok("Valid@Name!".into()),
                }
            }));
        assert_eq!(
            get_name(&mut mock_hal, &request).await.unwrap(),
            "Valid@Name!"
        );
    }

    #[async_test::test]
    async fn test_get_name_utf8() {
        let request = pb::BtcRegisterScriptConfigRequest {
            name: "Müller".into(),
            ..Default::default()
        };
        let mut mock_hal = TestingHal::new();
        assert_eq!(get_name(&mut mock_hal, &request).await.unwrap(), "Müller");

        mock_hal
            .ui
            .set_has_glyph(alloc::boxed::Box::new(|character| character != 'ü'));
        assert!(matches!(
            get_name(&mut mock_hal, &request).await,
            Err(Error::InvalidInput)
        ));
    }

    use pb::btc_script_config::{Multisig, multisig::ScriptType};

    #[test]
    fn test_process_is_script_config_registered_policy() {
        let mut mock_hal = TestingHal::new();
        let policy = pb::btc_script_config::Policy {
            policy: "wsh(pk(@0/**))".into(),
            keys: vec![pb::KeyOriginInfo {
                xpub: Some(parse_xpub("xpub6FMWuwbCA9KhoRzAMm63ZhLspk5S2DM5sePo8J8mQhcS1xyMbAqnc7Q7UescVEVFCS6qBMQLkEJWQ9Z3aDPgBov5nFUYxsJhwumsxM4npSo").unwrap()),
                ..Default::default()
            }],
        };
        let hash = super::super::policies::get_hash(BtcCoin::Btc, &policy).unwrap();
        let request = pb::BtcIsScriptConfigRegisteredRequest {
            registration: Some(pb::BtcScriptConfigRegistration {
                coin: BtcCoin::Btc as _,
                script_config: Some(pb::BtcScriptConfig {
                    config: Some(Config::Policy(policy)),
                }),
                keypath: vec![],
            }),
        };
        assert_eq!(
            process_is_script_config_registered(&mut mock_hal, &request),
            Ok(Response::IsScriptConfigRegistered(
                pb::BtcIsScriptConfigRegisteredResponse {
                    is_registered: false,
                },
            ))
        );
        mock_hal
            .memory
            .multisig_set_by_hash(&hash, "some name")
            .unwrap();
        assert_eq!(
            process_is_script_config_registered(&mut mock_hal, &request),
            Ok(Response::IsScriptConfigRegistered(
                pb::BtcIsScriptConfigRegisteredResponse {
                    is_registered: true,
                },
            ))
        );
    }

    #[test]
    fn test_process_is_script_config_registered_policy_invalid_xpub() {
        let valid_keys = vec![
            pb::KeyOriginInfo {
                xpub: Some(parse_xpub("xpub6FMWuwbCA9KhoRzAMm63ZhLspk5S2DM5sePo8J8mQhcS1xyMbAqnc7Q7UescVEVFCS6qBMQLkEJWQ9Z3aDPgBov5nFUYxsJhwumsxM4npSo").unwrap()),
                ..Default::default()
            },
            pb::KeyOriginInfo {
                xpub: Some(parse_xpub("xpub6EMfjyGVUvwhpc3WKN1zXhMFGKJGMaSBPqbja4tbGoYvRBSXeTBCaqrRDjcuGTcaY95JrrAnQvDG3pdQPdtnYUCugjeksHSbyZT7rq38VQF").unwrap()),
                ..Default::default()
            },
        ];
        for invalid_index in 0..valid_keys.len() {
            for invalid_xpub in [None, Some(pb::XPub::default())] {
                let mut keys = valid_keys.clone();
                keys[invalid_index].xpub = invalid_xpub;
                let request = pb::BtcIsScriptConfigRegisteredRequest {
                    registration: Some(pb::BtcScriptConfigRegistration {
                        coin: BtcCoin::Btc as _,
                        script_config: Some(pb::BtcScriptConfig {
                            config: Some(Config::Policy(pb::btc_script_config::Policy {
                                policy: "wsh(multi(2,@0/**,@1/**))".into(),
                                keys,
                            })),
                        }),
                        keypath: vec![],
                    }),
                };
                assert_eq!(
                    process_is_script_config_registered(&mut TestingHal::new(), &request),
                    Err(Error::InvalidInput)
                );
            }
        }
    }

    #[test]
    fn test_process_is_script_config_registered() {
        fn test(sort_xpubs: SortXpubs) {
            let mut mock_hal = TestingHal::new();

            let keypath = &[48 + HARDENED, 0 + HARDENED, 10 + HARDENED, 2 + HARDENED];
            // The xpubs in this test are deliberately not ordered correctly to test that ordering
            // does not matter.
            let multisig = Multisig {
                threshold: 1,
                xpubs: vec![
                    parse_xpub("xpub6FMWuwbCA9KhoRzAMm63ZhLspk5S2DM5sePo8J8mQhcS1xyMbAqnc7Q7UescVEVFCS6qBMQLkEJWQ9Z3aDPgBov5nFUYxsJhwumsxM4npSo").unwrap(),
                    parse_xpub("xpub6EMfjyGVUvwhpc3WKN1zXhMFGKJGMaSBPqbja4tbGoYvRBSXeTBCaqrRDjcuGTcaY95JrrAnQvDG3pdQPdtnYUCugjeksHSbyZT7rq38VQF").unwrap(),
                ],
                our_xpub_index: 0,
                script_type: ScriptType::P2wsh as _,
            };

            let hash =
                super::super::multisig::get_hash(BtcCoin::Btc, &multisig, sort_xpubs, keypath)
                    .unwrap();

            let request = pb::BtcIsScriptConfigRegisteredRequest {
                registration: Some(pb::BtcScriptConfigRegistration {
                    coin: BtcCoin::Btc as _,
                    script_config: Some(pb::BtcScriptConfig {
                        config: Some(Config::Multisig(multisig)), // `multisig` moved here, no more use after
                    }),
                    keypath: keypath.to_vec(),
                }),
            };
            assert_eq!(
                process_is_script_config_registered(&mut mock_hal, &request),
                Ok(Response::IsScriptConfigRegistered(
                    pb::BtcIsScriptConfigRegisteredResponse {
                        is_registered: false,
                    },
                ))
            );

            mock_hal
                .memory
                .multisig_set_by_hash(&hash, "some name")
                .unwrap();

            assert_eq!(
                process_is_script_config_registered(&mut mock_hal, &request),
                Ok(Response::IsScriptConfigRegistered(
                    pb::BtcIsScriptConfigRegisteredResponse {
                        is_registered: true,
                    },
                ))
            );
        }

        // Registration based on the hash using unsorted xpubs for backwards compatbility.
        test(SortXpubs::No);
        test(SortXpubs::Yes);
    }
}
