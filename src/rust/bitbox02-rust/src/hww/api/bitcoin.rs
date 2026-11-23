// SPDX-License-Identifier: Apache-2.0

use crate::hal::ui::ConfirmParams;
use crate::i18n::I18n as _;
#[cfg(not(feature = "app-bitcoin"))]
compile_error!("Bitcoin code is being compiled even though the app-bitcoin feature is not enabled");

mod bip143;
mod bip341;
pub mod common;
pub mod keypath;
mod multisig;
pub mod params;
mod policies;
mod registration;
mod script_configs;
pub mod signmsg;
pub mod signtx;
mod xpubs;

use super::Error;
use super::pb;

use crate::hal::Ui;

use alloc::string::ToString;

use util::bip32::HARDENED;

use crate::keystore;

use pb::BtcCoin;
use pb::BtcScriptConfig;
use pb::btc_pub_request::{Output, XPubType};
use pb::btc_request::Request;
use pb::btc_script_config::{Config, SimpleType};
use pb::btc_script_config::{Multisig, Policy};
use pb::response::Response;

use alloc::string::String;

const MAX_KEYPATH_DEPTH: usize = 15;

/// Like `hww::next_request`, but for Bitcoin requests/responses.
pub async fn next_request(response: pb::btc_response::Response) -> Result<Request, Error> {
    let request = crate::hww::next_request(pb::response::Response::Btc(pb::BtcResponse {
        response: Some(response),
    }))
    .await?;
    match request {
        pb::request::Request::Btc(pb::BtcRequest {
            request: Some(request),
        }) => Ok(request),
        _ => Err(Error::InvalidState),
    }
}

/// Sends the `signer_nonce_commitment` to the host and waits for the next request, which has to be a
/// `AntiKleptoSignatureRequest` message containing the host nonce.
pub async fn antiklepto_get_host_nonce(
    signer_nonce_commitment: [u8; 33],
) -> Result<[u8; 32], Error> {
    let request = next_request(pb::btc_response::Response::AntikleptoSignerCommitment(
        pb::AntiKleptoSignerCommitment {
            commitment: signer_nonce_commitment.to_vec(),
        },
    ))
    .await?;
    match request {
        Request::AntikleptoSignature(pb::AntiKleptoSignatureRequest { host_nonce }) => {
            Ok(host_nonce
                .as_slice()
                .try_into()
                .or(Err(Error::InvalidInput))?)
        }
        _ => Err(Error::InvalidState),
    }
}

/// Returns `Ok(())` if the coin is enabled in this edition of the firmware.
fn coin_enabled(coin: pb::BtcCoin) -> Result<(), Error> {
    use pb::BtcCoin::*;
    #[cfg(feature = "app-bitcoin")]
    if let Btc | Tbtc | Rbtc = coin {
        return Ok(());
    }
    #[cfg(feature = "app-litecoin")]
    if let Ltc | Tltc = coin {
        return Ok(());
    }
    Err(Error::Disabled)
}

/// Processes an xpub api call.
async fn xpub(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    xpub_type: XPubType,
    keypath: &[u32],
    display: bool,
) -> Result<Response, Error> {
    if keypath.is_empty() || keypath.len() > MAX_KEYPATH_DEPTH {
        return Err(Error::InvalidInput);
    }
    let params = params::get(coin);
    let is_unusual =
        keypath::validate_xpub(keypath, params.bip44_coin, params.taproot_support).is_err();
    if is_unusual {
        // For unusual keypaths, we allow export after a confirmation.
        let title = if display {
            "xpub".into()
        } else {
            crate::tr!(hal, "Export xpub")
        };
        let body = crate::tr_format!(
            hal,
            "Warning: unusual keypath {}. Proceed only if you know what you are doing.",
            &[&util::bip32::to_string(keypath)],
        );
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &body,
                scrollable: true,
                longtouch: true,
                ..Default::default()
            })
            .await?
    }
    let xpub = keystore::get_xpub(hal, keypath, keystore::Compute::Twice)
        .await
        .or(Err(Error::InvalidInput))?
        .serialize_str(xpub_type)?;
    if display {
        let title = if is_unusual {
            "".into()
        } else if keypath == [45 + HARDENED] {
            crate::tr_format!(
                hal,
                "{}\nat\n{}",
                &[params.name, &util::bip32::to_string(keypath)],
            )
        } else {
            crate::tr_format!(
                hal,
                "{}\naccount #{}",
                &[params.name, &(keypath[2] - HARDENED + 1).to_string()],
            )
        };

        let confirm_params = ConfirmParams {
            title: &title,
            body: &xpub,
            scrollable: true,
            ..Default::default()
        };
        hal.ui().confirm(&confirm_params).await?;
    }
    Ok(Response::Pub(pb::PubResponse { r#pub: xpub }))
}

/// Derives a simple address without validating the keypath. Callers must validate the keypath
/// according to the requirements of their workflow before calling this function.
async fn derive_address_simple_unvalidated(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    simple_type: SimpleType,
    keypath: &[u32],
    compute: crate::keystore::Compute,
) -> Result<String, Error> {
    let coin_params = params::get(coin);
    Ok(common::Payload::from_simple(
        hal,
        &mut crate::xpubcache::XpubCache::new(compute),
        coin_params,
        simple_type,
        keypath,
    )
    .await?
    .address(coin_params)?)
}

pub async fn derive_address_simple(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    simple_type: SimpleType,
    keypath: &[u32],
    compute: crate::keystore::Compute,
) -> Result<String, Error> {
    let coin_params = params::get(coin);
    keypath::validate_address_simple(
        keypath,
        coin_params.bip44_coin,
        simple_type,
        coin_params.taproot_support,
        keypath::ReceiveSpend::Receive,
    )
    .or(Err(Error::InvalidInput))?;
    derive_address_simple_unvalidated(hal, coin, simple_type, keypath, compute).await
}

/// Processes a SimpleType (single-sig) address api call.
async fn address_simple(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    simple_type: SimpleType,
    keypath: &[u32],
    display: bool,
) -> Result<Response, Error> {
    let address = derive_address_simple(
        hal,
        coin,
        simple_type,
        keypath,
        crate::keystore::Compute::Twice,
    )
    .await?;
    if display {
        let address_formatted = util::strings::format_address(&address);
        let confirm_params = ConfirmParams {
            title: params::get(coin).name,
            body: &address_formatted,
            scrollable: true,
            body_is_address: true,
            qr_code: Some(&address),
            ..Default::default()
        };
        hal.ui().confirm(&confirm_params).await?;
    }
    Ok(Response::Pub(pb::PubResponse { r#pub: address }))
}

/// Processes a multisig address api call.
pub async fn address_multisig(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    multisig: &Multisig,
    keypath: &[u32],
    display: bool,
) -> Result<Response, Error> {
    let coin_params = params::get(coin);
    keypath::validate_address_multisig(keypath, keypath::ReceiveSpend::Receive)
        .or(Err(Error::InvalidInput))?;
    let account_keypath = &keypath[..keypath.len() - 2];
    multisig::validate(hal, multisig, account_keypath).await?;
    let name = match multisig::get_name(hal, coin, multisig, account_keypath)? {
        Some(name) => name,
        None => return Err(Error::InvalidInput),
    };
    let title = crate::tr!(hal, "Receive to");
    if display {
        multisig::confirm(hal, &title, coin_params, &name, multisig).await?;
    }
    let address = common::Payload::from_multisig(
        coin_params,
        multisig,
        keypath[keypath.len() - 2],
        keypath[keypath.len() - 1],
    )?
    .address(coin_params)?;
    if display {
        let address_formatted = util::strings::format_address(&address);
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &address_formatted,
                scrollable: true,
                body_is_address: true,
                qr_code: Some(&address),
                ..Default::default()
            })
            .await?;
    }
    Ok(Response::Pub(pb::PubResponse { r#pub: address }))
}

/// Processes a policy address api call.
async fn address_policy(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    policy: &Policy,
    keypath: &[u32],
    display: bool,
) -> Result<Response, Error> {
    let coin_params = params::get(coin);

    keypath::validate_address_policy(keypath, keypath::ReceiveSpend::Receive)
        .or(Err(Error::InvalidInput))?;

    let parsed = policies::parse(hal, policy, coin).await?;

    let name = parsed.name(hal, coin_params)?.ok_or(Error::InvalidInput)?;

    let title = crate::tr!(hal, "Receive to");

    if display {
        parsed
            .confirm(hal, &title, coin_params, &name, policies::Mode::Basic)
            .await?;
    }

    let address =
        common::Payload::from_policy(coin_params, &parsed, keypath)?.address(coin_params)?;
    if display {
        let address_formatted = util::strings::format_address(&address);
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                body: &address_formatted,
                scrollable: true,
                body_is_address: true,
                qr_code: Some(&address),
                ..Default::default()
            })
            .await?;
    }
    Ok(Response::Pub(pb::PubResponse { r#pub: address }))
}

/// Handle a Bitcoin xpub/address protobuf api call.
pub async fn process_pub(
    hal: &mut impl crate::hal::Hal,
    request: &pb::BtcPubRequest,
) -> Result<Response, Error> {
    let coin = BtcCoin::try_from(request.coin)?;
    coin_enabled(coin)?;
    match request.output {
        None => Err(Error::InvalidInput),
        Some(Output::XpubType(xpub_type)) => {
            let xpub_type = XPubType::try_from(xpub_type)?;
            xpub(hal, coin, xpub_type, &request.keypath, request.display).await
        }
        Some(Output::ScriptConfig(BtcScriptConfig {
            config: Some(Config::SimpleType(simple_type)),
        })) => {
            let simple_type = SimpleType::try_from(simple_type)?;
            address_simple(hal, coin, simple_type, &request.keypath, request.display).await
        }
        Some(Output::ScriptConfig(BtcScriptConfig {
            config: Some(Config::Multisig(ref multisig)),
        })) => address_multisig(hal, coin, multisig, &request.keypath, request.display).await,
        Some(Output::ScriptConfig(BtcScriptConfig {
            config: Some(Config::Policy(ref policy)),
        })) => address_policy(hal, coin, policy, &request.keypath, request.display).await,
        _ => Err(Error::InvalidInput),
    }
}

/// Handle a nexted Bitcoin protobuf api call.
pub async fn process_api(
    hal: &mut impl crate::hal::Hal,
    request: &Request,
) -> Result<pb::btc_response::Response, Error> {
    match request {
        Request::IsScriptConfigRegistered(request) => {
            registration::process_is_script_config_registered(hal, request)
        }
        Request::RegisterScriptConfig(request) => {
            registration::process_register_script_config(hal, request).await
        }
        Request::SignMessage(request) => signmsg::process(hal, request).await,
        Request::Xpubs(request) => xpubs::process_xpubs(hal, request).await,
        // These are streamed asynchronously using the `next_request()` primitive in
        // bitcoin/signtx.rs and are not handled directly.
        Request::PrevtxInit(_)
        | Request::PrevtxInput(_)
        | Request::PrevtxOutput(_)
        | Request::AntikleptoSignature(_)
        | Request::PaymentRequest(_) => Err(Error::InvalidState),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::bip32::parse_xpub;
    use crate::hal::testing::ui::Screen;
    use crate::hal::{Memory, testing::TestingHal};
    use crate::keystore::testing::{TEST_MNEMONIC, mock_unlocked, mock_unlocked_using_mnemonic};
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use pb::btc_script_config::multisig::ScriptType as MultisigScriptType;
    use util::bip32::HARDENED;

    #[async_test::test]
    async fn test_xpub_keypath_depth() {
        mock_unlocked();
        for depth in [14, 15] {
            let keypath = vec![u32::MAX; depth];
            let expected =
                keystore::get_xpub(&mut TestingHal::new(), &keypath, keystore::Compute::Once)
                    .await
                    .unwrap()
                    .serialize_str(XPubType::Xpub)
                    .unwrap();
            for display in [false, true] {
                let mut hal = TestingHal::new();
                assert_eq!(
                    xpub(&mut hal, BtcCoin::Btc, XPubType::Xpub, &keypath, display).await,
                    Ok(Response::Pub(pb::PubResponse {
                        r#pub: expected.clone(),
                    })),
                );
                assert!(!hal.ui.screens.is_empty());
            }
        }
        for depth in [16, 255] {
            for display in [false, true] {
                let mut hal = TestingHal::new();
                assert_eq!(
                    xpub(
                        &mut hal,
                        BtcCoin::Btc,
                        XPubType::Xpub,
                        &vec![HARDENED; depth],
                        display,
                    )
                    .await,
                    Err(Error::InvalidInput),
                );
                assert!(hal.ui.screens.is_empty());
                assert_eq!(hal.securechip.get_event_counter(), 0);
            }
        }
    }

    #[async_test::test]
    pub async fn test_xpub() {
        struct Test<'a> {
            mnemonic: &'a str,
            coin: BtcCoin,
            keypath: &'a [u32],
            xpub_type: XPubType,
            expected_xpub: &'a str,
            expected_display_title: &'a str,
        }

        for test in vec![
            // BTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6Bj8T8R98MTKGDcMpJnoKeHR54EF1JJohA2HLs2WeNiaZ9UdNVvAbYpPnVd3Mcymabx7fYDKx4ubku1DTPRoDzpziD4qK3vxN9FEiF25Hgx",
                expected_display_title: "Bitcoin\naccount #1",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Ypub,
                expected_xpub: "ypub6WZPko64H2zo7WoUefaRXjNvF2NgwvJJcGYW8FvQ2P6TcFHrdA5jDcUXohadMXdgzF4vR1otQjG9eBcnB5qp2EWbaYmFtxkSdsJt6svswWd",
                expected_display_title: "Bitcoin\naccount #1",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Zpub,
                expected_xpub: "zpub6qPf4TkyRiYGxozbV2N3jpURQzX8tYHoXP4iuepHQPULfM75spFHqg8fpuYDMSHcPtBjAVQSsPchXUELtnFppUCCStTgUsZvubNXVPGWjcc",
                expected_display_title: "Bitcoin\naccount #1",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[84 + HARDENED, 0 + HARDENED, 1 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6Bh4PT7iTyf6EHrFhc2ZaRYQxiLexYJQ7DtnNSNipD19JRV5jUW4gVHV9ouWvRY6DbbfyQhjP9E7LQ9QuR1SkPMnMi8NP3o2WtnWZim6Dqd",
                expected_display_title: "Bitcoin\naccount #2",
            },
            // BTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[84 + HARDENED, 0 + HARDENED, 1 + HARDENED],
                xpub_type: XPubType::Zpub,
                expected_xpub: "zpub6qMaznTYmLk3vtEVNKbozbjRJedYqnHPwSwDwEAVaDkuQd7YEnqBvcbmCDpgvEqw2sqHUMtrJTwD6yNYLoqULriz6PXDYsS14LuoLr3KxUC",
                expected_display_title: "Bitcoin\naccount #2",
            },
            // BTC m/45', no warning
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[45 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub67uTYzYstMMVao9Z7sseYh5m9N51ft82f6Wo3Lp773Qxe1JxFFDyP71C3xvo3jZ3p1Cg3xZQ8eqsFBHYEVFZt9iqoTBEcCigcmxF1xgqBPm",
                expected_display_title: "Bitcoin\nat\nm/45'",
            },
            // BTC P2TR
            Test {
                // Test vector from https://github.com/bitcoin/bips/blob/edffe529056f6dfd33d8f716fb871467c3c09263/bip-0086.mediawiki#test-vectors
                mnemonic: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                coin: BtcCoin::Btc,
                keypath: &[86 + HARDENED, 0 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6BgBgsespWvERF3LHQu6CnqdvfEvtMcQjYrcRzx53QJjSxarj2afYWcLteoGVky7D3UKDP9QyrLprQ3VCECoY49yfdDEHGCtMMj92pReUsQ",
                expected_display_title: "Bitcoin\naccount #1",
            },
            // TBTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[49 + HARDENED, 1 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6BmN7k2vQY7D5jQpmKErAMNRqgtDMz9ePjR83SRAR6GAiWr63z7QLBPvsEQ2ghgT8hm1BoeApuS3paSmGmax2u3ggETCfWJvCEu6jCZDneX",
                expected_display_title: "BTC Testnet\naccount #1",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[49 + HARDENED, 1 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Tpub,
                expected_xpub: "tpubDC8zdyrc7p4fMXbgDWDwNGhoAoysMNehwN1RPzUJm124ToWo8CxVUd4m7GUpDCdgvcHuoPA3N1G6WkwNfdSBvLVyjqCWM2y9nCVWVGLFiLh",
                expected_display_title: "BTC Testnet\naccount #1",
            },
            // TBTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[84 + HARDENED, 1 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6Bs9jH3KF6w5ibrAdLAvY4759RnU74dnmUZ42m5FMqoFQoW9xL6co535xiGzaZMXrYn3nqk94ruLVfArx7sxvUvoXeF3FvXLX9T2dgTLGgc",
                expected_display_title: "BTC Testnet\naccount #1",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[84 + HARDENED, 1 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Tpub,
                expected_xpub: "tpubDCEnFWrzxNtXzQ325XA1jySSUYt86T8rK79MPK8PhkZ9A6As2YwhwWhvCkMn74JmeTJxQRG1bxjPBqfULyjCovP6bEzLwTBa773SPehtXCt",
                expected_display_title: "BTC Testnet\naccount #1",
            },
            // TBTC P2TR
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[86 + HARDENED, 1 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6CQ45XSCvP42pyFcnL1pm2xsCwvNbqFUN8BZwRdzFz4ZrMAuJHLjQt4KP9c2pSMfp5GVy64kUkpytwnRiandtuy8KAX7o9iuhFsN8KPj8Fw",
                expected_display_title: "BTC Testnet\naccount #1",
            },
            // LTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[49 + HARDENED, 2 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6CC3f5yryzDqxUWHSFz69BcjP1yB7dX3d4MNoyCrc77Z3iAmDdfSmsTR2wCH4WnAhPcmRyAn4tnQsxBD9E1A3DiZ4PA81FUGCYXkJ5hUmEu",
                expected_display_title: "Litecoin\naccount #1",
            },
            // LTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[84 + HARDENED, 2 + HARDENED, 0 + HARDENED],
                xpub_type: XPubType::Xpub,
                expected_xpub: "xpub6CJNSECzxso6VQF15vTqSMUCLDfYytpKgbCEtuMTs6Sbjd3CGUoXynTvQYWDBThN337scHJnjqnQrL31ttZFa9CicdB3pRodqWxyEQwnrqm",
                expected_display_title: "Litecoin\naccount #1",
            },
        ] {
            mock_unlocked_using_mnemonic(test.mnemonic, "");

            // Without display.
            let mut req = pb::BtcPubRequest {
                coin: test.coin as _,
                keypath: test.keypath.to_vec(),
                display: false,
                output: Some(Output::XpubType(test.xpub_type as _)),
            };

            assert_eq!(
                process_pub(&mut TestingHal::new(), &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_xpub.into(),
                })),
            );

            // With display.
            req.display = true;
            mock_unlocked_using_mnemonic(test.mnemonic, "");

            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process_pub(&mut mock_hal, &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_xpub.into(),
                })),
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![Screen::Confirm {
                    title: test.expected_display_title.into(),
                    body: test.expected_xpub.into(),
                    longtouch: false,
                },]
            );
        }

        {
            // --- Unusual keypath, no display (still forces confirmation of unusual keypath)
            mock_unlocked();

            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process_pub(&mut mock_hal, &pb::BtcPubRequest {
                    coin: BtcCoin::Btc as _,
                    keypath: [1 + HARDENED, 2 + HARDENED, 3 + HARDENED, 4].to_vec(),
                    display: false,
                    output: Some(Output::XpubType(XPubType::Xpub as _)),
                }).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: "xpub6DdW7n2P4Ht8m9DNumbzVKPU4yXoBMR9mm39q6tGp8PHGgNTJWL3fBdoUS4E8tP9XmyK4F85ApxLEBTB6f3fJf3Ujk5PaqssRuTLsRVTn6E".into(),
                }))
            );

            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "Export xpub".into(),
                        body: "Warning: unusual keypath m/1'/2'/3'/4. Proceed only if you know what you are doing.".into(),
                        longtouch: true,
                    },
                ]);
        }

        {
            // --- Unusual keypath, with display
            mock_unlocked();

            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process_pub(&mut mock_hal, &pb::BtcPubRequest {
                    coin: BtcCoin::Btc as _,
                    keypath: [1 + HARDENED, 2 + HARDENED, 3 + HARDENED, 4].to_vec(),
                    display: true,
                    output: Some(Output::XpubType(XPubType::Xpub as _)),
                }).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: "xpub6DdW7n2P4Ht8m9DNumbzVKPU4yXoBMR9mm39q6tGp8PHGgNTJWL3fBdoUS4E8tP9XmyK4F85ApxLEBTB6f3fJf3Ujk5PaqssRuTLsRVTn6E".into(),
                }))
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "xpub".into(),
                        body: "Warning: unusual keypath m/1'/2'/3'/4. Proceed only if you know what you are doing.".into(),
                        longtouch: true,
                    },
                    Screen::Confirm {
                        title: "".into(),
                        body: "xpub6DdW7n2P4Ht8m9DNumbzVKPU4yXoBMR9mm39q6tGp8PHGgNTJWL3fBdoUS4E8tP9XmyK4F85ApxLEBTB6f3fJf3Ujk5PaqssRuTLsRVTn6E".into(),
                        longtouch: false,
                    },
                ]);
        }

        let req = pb::BtcPubRequest {
            coin: BtcCoin::Btc as _,
            keypath: [49 + HARDENED, 0 + HARDENED, 0 + HARDENED].to_vec(),
            display: false,
            output: Some(Output::XpubType(XPubType::Xpub as _)),
        };

        let mut root_req = req.clone();
        root_req.keypath.clear();
        for display in [false, true] {
            root_req.display = display;
            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process_pub(&mut mock_hal, &root_req).await,
                Err(Error::InvalidInput)
            );
            assert!(mock_hal.ui.screens.is_empty());
        }

        // -- Wrong coin: MIN-1
        let mut req_invalid = req.clone();
        req_invalid.coin = BtcCoin::Btc as i32 - 1;
        assert!(
            process_pub(&mut TestingHal::new(), &req_invalid)
                .await
                .is_err()
        );
        // -- Wrong coin: MAX + 1
        let mut req_invalid = req.clone();
        req_invalid.coin = BtcCoin::Rbtc as i32 + 1;
        assert!(
            process_pub(&mut TestingHal::new(), &req_invalid)
                .await
                .is_err()
        );
    }

    #[async_test::test]
    pub async fn test_address_simple() {
        struct Test<'a> {
            mnemonic: &'a str,
            coin: BtcCoin,
            keypath: &'a [u32],
            simple_type: SimpleType,
            expected_address: &'a str,
            expected_displayed_address: &'a str,
            expected_display_title: &'a str,
        }

        for test in vec![
            // BTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "3BaL6XecvLAidPToUDhXo1zxD99ZUrErpd",
                expected_displayed_address: "3BaL 6Xec vLAi dPTo UDhX o1zx D99Z UrEr pd",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 1],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "3QRfCGEJVzvR1HN13kxB7xkuUtdEvG2orZ",
                expected_displayed_address: "3QRf CGEJ VzvR 1HN1 3kxB 7xku UtdE vG2o rZ",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[49 + HARDENED, 0 + HARDENED, 1 + HARDENED, 1, 100],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "39r7CFVo1wpb3mxQfkG6yYyxMAfqAmZMhA",
                expected_displayed_address: "39r7 CFVo 1wpb 3mxQ fkG6 yYyx MAfq AmZM hA",
                expected_display_title: "Bitcoin",
            },
            // BTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[84 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkh,
                expected_address: "bc1qk5f9em9qc8yfpks8ngfg3h8h02n2e3yeqdyhpt",
                expected_displayed_address: "bc1q k5f9 em9q c8yf pks8 ngfg 3h8h 02n2 e3ye qdyh pt",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[84 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 1],
                simple_type: SimpleType::P2wpkh,
                expected_address: "bc1qtn7feuj7juxkzf48zfxtngrcyqyns9f4ska7hg",
                expected_displayed_address: "bc1q tn7f euj7 juxk zf48 zfxt ngrc yqyn s9f4 ska7 hg",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Btc,
                keypath: &[84 + HARDENED, 0 + HARDENED, 1 + HARDENED, 1, 100],
                simple_type: SimpleType::P2wpkh,
                expected_address: "bc1qarhxx6daqetewkjwz9p6y78a28ygxm2vndhdas",
                expected_displayed_address: "bc1q arhx x6da qete wkjw z9p6 y78a 28yg xm2v ndhd as",
                expected_display_title: "Bitcoin",
            },
            // BTC P2TR
            // Test vectors from https://github.com/bitcoin/bips/blob/edffe529056f6dfd33d8f716fb871467c3c09263/bip-0086.mediawiki#test-vectors.
            Test {
                mnemonic: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                coin: BtcCoin::Btc,
                keypath: &[86 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2tr,
                expected_address: "bc1p5cyxnuxmeuwuvkwfem96lqzszd02n6xdcjrs20cac6yqjjwudpxqkedrcr",
                expected_displayed_address: "bc1p 5cyx nuxm euwu vkwf em96 lqzs zd02 n6xd cjrs 20ca c6yq jjwu dpxq kedr cr",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                coin: BtcCoin::Btc,
                keypath: &[86 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 1],
                simple_type: SimpleType::P2tr,
                expected_address: "bc1p4qhjn9zdvkux4e44uhx8tc55attvtyu358kutcqkudyccelu0was9fqzwh",
                expected_displayed_address: "bc1p 4qhj n9zd vkux 4e44 uhx8 tc55 attv tyu3 58ku tcqk udyc celu 0was 9fqz wh",
                expected_display_title: "Bitcoin",
            },
            Test {
                mnemonic: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                coin: BtcCoin::Btc,
                keypath: &[86 + HARDENED, 0 + HARDENED, 0 + HARDENED, 1, 0],
                simple_type: SimpleType::P2tr,
                expected_address: "bc1p3qkhfews2uk44qtvauqyr2ttdsw7svhkl9nkm9s9c3x4ax5h60wqwruhk7",
                expected_displayed_address: "bc1p 3qkh fews 2uk4 4qtv auqy r2tt dsw7 svhk l9nk m9s9 c3x4 ax5h 60wq wruh k7",
                expected_display_title: "Bitcoin",
            },
            // TBTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[49 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "2N5Tjwx5Htk7gLbv7nWqXUgpg5K2Uf4TacQ",
                expected_displayed_address: "2N5T jwx5 Htk7 gLbv 7nWq XUgp g5K2 Uf4T acQ",
                expected_display_title: "BTC Testnet",
            },
            // TBTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tbtc,
                keypath: &[84 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkh,
                expected_address: "tb1qnlyrq9pshg0v0lsuudjgga4nvmjxhcvketqwdg",
                expected_displayed_address: "tb1q nlyr q9ps hg0v 0lsu udjg ga4n vmjx hcvk etqw dg",
                expected_display_title: "BTC Testnet",
            },
            // RBTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Rbtc,
                keypath: &[84 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkh,
                expected_address: "bcrt1qnlyrq9pshg0v0lsuudjgga4nvmjxhcvkmzer6p",
                expected_displayed_address: "bcrt 1qnl yrq9 pshg 0v0l suud jgga 4nvm jxhc vkmz er6p",
                expected_display_title: "BTC Regtest",
            },
            // LTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[49 + HARDENED, 2 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "MMmYgSH7fbTPnfdi1vTejMJyY7rKY4j9qv",
                expected_displayed_address: "MMmY gSH7 fbTP nfdi 1vTe jMJy Y7rK Y4j9 qv",
                expected_display_title: "Litecoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[49 + HARDENED, 2 + HARDENED, 0 + HARDENED, 0, 1],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "M7wA8gBLL4SBiwQ1muQeKcG6naYqWcaUHg",
                expected_displayed_address: "M7wA 8gBL L4SB iwQ1 muQe KcG6 naYq WcaU Hg",
                expected_display_title: "Litecoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[49 + HARDENED, 2 + HARDENED, 1 + HARDENED, 1, 100],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "MPBnihMP2JYjPtBnLxGydqvaALBsc5ALTG",
                expected_displayed_address: "MPBn ihMP 2JYj PtBn LxGy dqva ALBs c5AL TG",
                expected_display_title: "Litecoin",
            },
            // LTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[84 + HARDENED, 2 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkh,
                expected_address: "ltc1q7598y6mzud5fka043vs4vkx7zktvppxffsf7e3",
                expected_displayed_address: "ltc1 q759 8y6m zud5 fka0 43vs 4vkx 7zkt vppx ffsf 7e3",
                expected_display_title: "Litecoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[84 + HARDENED, 2 + HARDENED, 0 + HARDENED, 0, 1],
                simple_type: SimpleType::P2wpkh,
                expected_address: "ltc1qtgjfu2ltg4slmksv27awmh6h2pccvsth4mw2w9",
                expected_displayed_address: "ltc1 qtgj fu2l tg4s lmks v27a wmh6 h2pc cvst h4mw 2w9",
                expected_display_title: "Litecoin",
            },
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Ltc,
                keypath: &[84 + HARDENED, 2 + HARDENED, 1 + HARDENED, 1, 100],
                simple_type: SimpleType::P2wpkh,
                expected_address: "ltc1qwsz89auhpezjfllq9y9qegpfgdwpw5vesppsz0",
                expected_displayed_address: "ltc1 qwsz 89au hpez jfll q9y9 qegp fgdw pw5v espp sz0",
                expected_display_title: "Litecoin",
            },
            // TLTC P2WPKH-P2SH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tltc,
                keypath: &[49 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkhP2sh,
                expected_address: "2N5Tjwx5Htk7gLbv7nWqXUgpg5K2Uf4TacQ",
                expected_displayed_address: "2N5T jwx5 Htk7 gLbv 7nWq XUgp g5K2 Uf4T acQ",
                expected_display_title: "LTC Testnet",
            },
            // TLTC P2WPKH
            Test {
                mnemonic: TEST_MNEMONIC,
                coin: BtcCoin::Tltc,
                keypath: &[84 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0, 0],
                simple_type: SimpleType::P2wpkh,
                expected_address: "tltc1qnlyrq9pshg0v0lsuudjgga4nvmjxhcvkqrzsap",
                expected_displayed_address: "tltc 1qnl yrq9 pshg 0v0l suud jgga 4nvm jxhc vkqr zsap",
                expected_display_title: "LTC Testnet",
            },
        ] {
            let mut req = pb::BtcPubRequest {
                coin: test.coin as _,
                keypath: test.keypath.to_vec(),
                display: false,
                output: Some(Output::ScriptConfig(BtcScriptConfig {
                    config: Some(Config::SimpleType(test.simple_type as _)),
                })),
            };

            // Without display.
            mock_unlocked_using_mnemonic(test.mnemonic, "");
            assert_eq!(
                process_pub(&mut TestingHal::new(), &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_address.into(),
                })),
            );

            // With display.
            req.display = true;
            mock_unlocked_using_mnemonic(test.mnemonic, "");
            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process_pub(&mut mock_hal, &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_address.into()
                })),
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![Screen::Confirm {
                    title: test.expected_display_title.into(),
                    body: test.expected_displayed_address.into(),
                    longtouch: false,
                },]
            );
            assert_eq!(
                mock_hal.ui.confirm_qr_codes,
                vec![Some(test.expected_address.into())]
            );
        }

        // --- Negative tests
        mock_unlocked();
        // First check a valid request:
        let req = pb::BtcPubRequest {
            coin: BtcCoin::Btc as _,
            keypath: [49 + HARDENED, 0 + HARDENED, 1 + HARDENED, 1, 100].to_vec(),
            display: false,
            output: Some(Output::ScriptConfig(BtcScriptConfig {
                config: Some(Config::SimpleType(SimpleType::P2wpkhP2sh as _)),
            })),
        };
        assert!(process_pub(&mut TestingHal::new(), &req).await.is_ok());
        // -- Wrong coin: MIN-1
        let mut req_invalid = req.clone();
        req_invalid.coin = BtcCoin::Btc as i32 - 1;
        assert!(
            process_pub(&mut TestingHal::new(), &req_invalid)
                .await
                .is_err()
        );
        // -- Wrong coin: MAX + 1
        let mut req_invalid = req.clone();
        req_invalid.coin = BtcCoin::Tltc as i32 + 1;
        assert!(
            process_pub(&mut TestingHal::new(), &req_invalid)
                .await
                .is_err()
        );
        // -- Wrong keypath
        let mut req_invalid = req.clone();
        req_invalid.keypath = [49 + HARDENED, 0 + HARDENED, 1 + HARDENED, 1, 10000].to_vec();
        assert!(
            process_pub(&mut TestingHal::new(), &req_invalid)
                .await
                .is_err()
        );
        // -- No taproot in Litecoin
        assert!(
            process_pub(
                &mut TestingHal::new(),
                &pb::BtcPubRequest {
                    coin: BtcCoin::Ltc as _,
                    keypath: [86 + HARDENED, 0 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
                    display: false,
                    output: Some(Output::ScriptConfig(BtcScriptConfig {
                        config: Some(Config::SimpleType(SimpleType::P2tr as _)),
                    })),
                }
            )
            .await
            .is_err()
        );
    }

    #[async_test::test]
    pub async fn test_address_multisig() {
        static mut UI_COUNTER: u32 = 0;
        struct Test<'a> {
            coin: BtcCoin,
            xpubs: &'a [&'a str],
            threshold: u32,
            expected_info: &'a str,
            our_xpub_index: u32,
            keypath: &'a [u32],
            script_type: MultisigScriptType,
            expected_address: &'a str,
            expected_displayed_address: &'a str,
        }
        let tests = &[
            /* P2WSH */
            Test {
                coin: BtcCoin::Btc,
                threshold: 1,
                xpubs: &[
                    "xpub6FEZ9Bv73h1vnE4TJG4QFj2RPXJhhsPbnXgFyH3ErLvpcZrDcynY65bhWga8PazWHLSLi23PoBhGcLcYW6JRiJ12zXZ9Aop4LbAqsS3gtcy",
                    "xpub6EGAio99SxruuNxoBtG4fbYx3xM8fs7wjYJLRNcUg7UQin3LTANQiUYyb3RLjZ2EAyLsQBrtbNENUGh3oWzjHtgfQ3mtjPNFgNMronzTTVR",
                ],
                expected_info: "1-of-2\nBitcoin multisig",
                our_xpub_index: 1,
                keypath: &[
                    48 + HARDENED,
                    0 + HARDENED,
                    0 + HARDENED,
                    2 + HARDENED,
                    1,
                    2,
                ],
                script_type: MultisigScriptType::P2wsh,
                expected_address: "bc1q2fhgukymf0caaqrhfxrdju4wm94wwrch2ukntl5fuc0faz8zm49q0h6ss8",
                expected_displayed_address: "bc1q 2fhg ukym f0ca aqrh fxrd ju4w m94w wrch 2ukn tl5f uc0f az8z m49q 0h6s s8",
            },
            Test {
                coin: BtcCoin::Tbtc,
                threshold: 1,
                xpubs: &[
                    "xpub6EMfjyGVUvwhpc3WKN1zXhMFGKJGMaSBPqbja4tbGoYvRBSXeTBCaqrRDjcuGTcaY95JrrAnQvDG3pdQPdtnYUCugjeksHSbyZT7rq38VQF",
                    "xpub6ERxBysTYfQyY4USv6c6J1HNVv9hpZFN9LHVPu47Ac4rK8fLy6NnAeeAHyEsMvG4G66ay5aFZii2VM7wT3KxLKX8Q8keZPd67kRGmrD1WJj",
                ],
                expected_info: "1-of-2\nBTC Testnet multisig",
                our_xpub_index: 0,
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    2 + HARDENED,
                    1,
                    2,
                ],
                script_type: MultisigScriptType::P2wsh,
                expected_address: "tb1qw2scxk3zq0znr4ug9xkf3n7nfjsc8ldvemrm9dxjpl847zyu6afsfjjy28",
                expected_displayed_address: "tb1q w2sc xk3z q0zn r4ug 9xkf 3n7n fjsc 8ldv emrm 9dxj pl84 7zyu 6afs fjjy 28",
            },
            Test {
                coin: BtcCoin::Tbtc,
                threshold: 7,
                xpubs: &[
                    "xpub6Eu7xJRyXRCi4eLYhJPnfZVjgAQtM7qFaEZwUhvgxGf4enEZMxevGzWvZTawCj9USP2MFTEhKQAwnqHwoaPHetTLqGuvq5r5uaLKyGx5QDZ",
                    "xpub6EQcxF2jFkYGn89AwoQJEEJkYMbRjED9AZgt7bkxQA5BLhZEoaQpUHcADbB5GxcMrTdDSGmjP7M3u462Q9otyE2PPam66P5KFLWitPVfYz9",
                    "xpub6EP4EycVS5dq1PN7ZqsxBtptkYhfLvLGokZjnB3fvPshMiAohh6E5TaJjAafZWoPRjo6uiZxhtDXLgCuk81ooQgwrsnEdfSWSfa4VUtX8nu",
                    "xpub6Eszd4BGGmHShcGtys5gbvV2zrBtW1gaorKf9YuvV4L3bePw7XePyyb2DKswZ5AhFfkcQwjQsiJEUTKhfRstRdHZUjQnJ2RJoQqL8g7FS4b",
                    "xpub6Df3nbvH6P3FTvjgKaZcSuydyEofK545U4Bb15JY8R9MtFkKrhYrc3bpEF6fHtNM7xQ1qHwsVpS56TJWUjbKcmRwPkQr17ovV2RaVSJaBq3",
                    "xpub6FQQ62gUYzS9wnHWHMPLWrpVnzS8xAf8XvfW1xzXEXTkTCtBrfbeww2zNeCgm3PbueMoq8opQvQDzp5Yf9EtiqVd7d1ASDoWSC1m7g1KHza",
                    "xpub6EQNZUUAzJAoFAVVetYUrFVrf7mLyYsnHiQihkA3KPhoRHx7m6SgKBYV4z5Rd9CvUc11ACN8Ap5Wxigt6GYRPUqXGFfm3833ezJpjAmvJKt",
                    "xpub6EGZy7cizYn2zUf9NT4qJ3Kr1ZrxdzPRcv2CwAnB1BTGWw7n9ZgDYvwmzzJXM6V7AgZ6CL3DrARZk5DzM9o8tz2RVTeC7QoHh9SxbW3b7Pw",
                    "xpub6DaV7oCAkm4HJQMoProrrKYq1RvcgpStgYUCzLRaaeJSBSy9WBRFMNnQyAWJUYy9myUFRTvogq1C2f7x4A2yhtYgr7gL6eZXv2eJvzU12pe",
                    "xpub6FFVRbdHt5DgHqR69KuWXRVDp93e1xKxv8rRLwhhCGnWaoF1ecnfdxpg2Nf1pvJTgT1UYg28CVt7YbUXFJL86vi9FaPN9QGtWLeCmf9dA24",
                    "xpub6FNywxebMjvSSginZrk7DfNmAHvPJAy3j6pJ9FmUQCoh4FKPzNymdHnkA1z77Ke4GK7g5GkdrBhpyXfWTbZkH6Yo1t4v524wDwF8SAKny9J",
                    "xpub6F1V9y6gXejomurTy2hN1UDCJidYahVkqtQJSZLYmcPcPDWkxGgWTrrLnCrCkGESSUSq6GpVVQx9kejPV97BEa9F85utABNL9r6xyPZFiDm",
                    "xpub6ECHc4kmTC2tQg2ZoAoazwyag9C4V6yFsZEhjwMJixdVNsUibot6uEvsZY38ZLVqWCtyc9gbzFEwHQLHCT8EiDDKSNNsFAB8NQYRgkiAQwu",
                    "xpub6F7CaxXzBCtvXwpRi61KYyhBRkgT1856ujHV5AbJK6ySCUYoDruBH6Pnsi6eHkDiuKuAJ2tSc9x3emP7aax9Dc3u7nP7RCQXEjLKihQu6w1",
                    "xpub6EMfjyGVUvwhpc3WKN1zXhMFGKJGMaSBPqbja4tbGoYvRBSXeTBCaqrRDjcuGTcaY95JrrAnQvDG3pdQPdtnYUCugjeksHSbyZT7rq38VQF",
                ],
                expected_info: "7-of-15\nBTC Testnet multisig",
                our_xpub_index: 14,
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    2 + HARDENED,
                    1,
                    2,
                ],
                script_type: MultisigScriptType::P2wsh,
                expected_address: "tb1qndz49j0arp8g6jc8vcrgf9ugrsw96a0j5d7vqcun6jev6rlv47jsv99y5m",
                expected_displayed_address: "tb1q ndz4 9j0a rp8g 6jc8 vcrg f9ug rsw9 6a0j 5d7v qcun 6jev 6rlv 47js v99y 5m",
            },
            // An arbitrary "non-standard" keypath
            Test {
                coin: BtcCoin::Btc,
                threshold: 1,
                xpubs: &[
                    "xpub6FEZ9Bv73h1vnE4TJG4QFj2RPXJhhsPbnXgFyH3ErLvpcZrDcynY65bhWga8PazWHLSLi23PoBhGcLcYW6JRiJ12zXZ9Aop4LbAqsS3gtcy",
                    "xpub68yJakxtRe3azab9rb8DJqxDeCG7oBY3zhsNnvZybjTE9qc9Hgw4bCqdLjVGykZrwD6CC6r6xHrnuep5Dmb9uq2R4emCm8YzBuddFyhgvAD",
                ],
                expected_info: "1-of-2\nBitcoin multisig",
                our_xpub_index: 1,
                keypath: &[45 + HARDENED, 1, 2],
                script_type: MultisigScriptType::P2wsh,
                expected_address: "bc1qtsvlhzltl05etjjeqh00urwttu6ep4xn3c0ccndz77unttut9h0qvrcs04",
                expected_displayed_address: "bc1q tsvl hzlt l05e tjje qh00 urwt tu6e p4xn 3c0c cndz 77un ttut 9h0q vrcs 04",
            },
            /* P2WSH-P2SH */
            Test {
                coin: BtcCoin::Btc,
                threshold: 2,
                xpubs: &[
                    "xpub6FEZ9Bv73h1vnE4TJG4QFj2RPXJhhsPbnXgFyH3ErLvpcZrDcynY65bhWga8PazWHLSLi23PoBhGcLcYW6JRiJ12zXZ9Aop4LbAqsS3gtcy",
                    "xpub6EGAio99SxrurYgGH5BEzSiM4ZNedDX68RTGTSzGt5gk4STbs8B35ASC3RMdysGhJ7dJfffQcQEzFAkLxvMTyDsdrvMmsd45gr8pDmtTzEX",
                ],
                expected_info: "2-of-2\nBitcoin multisig",
                our_xpub_index: 1,
                keypath: &[
                    48 + HARDENED,
                    0 + HARDENED,
                    0 + HARDENED,
                    1 + HARDENED,
                    1,
                    0,
                ],
                script_type: MultisigScriptType::P2wshP2sh,
                expected_address: "3BKdK5c2kcFrNmmJbMAeWuveaoYDB4BYvu",
                expected_displayed_address: "3BKd K5c2 kcFr NmmJ bMAe Wuve aoYD B4BY vu",
            },
            /* P2WSH-P2SH Nunchuk keypath */
            Test {
                coin: BtcCoin::Btc,
                threshold: 2,
                xpubs: &[
                    "xpub6FEZ9Bv73h1vnE4TJG4QFj2RPXJhhsPbnXgFyH3ErLvpcZrDcynY65bhWga8PazWHLSLi23PoBhGcLcYW6JRiJ12zXZ9Aop4LbAqsS3gtcy",
                    "xpub6C2Btqv4ZLgC3f2kjqEvsWUsJosEYVzrMTS8JHjZHrQpuVRyjtXcGfwR5dtueTQaTPAEyiiAknU6V5GUyR4ryT2y2tv3VRnCNf57GWqocgd",
                ],
                expected_info: "2-of-2\nBitcoin multisig",
                our_xpub_index: 1,
                keypath: &[48 + HARDENED, 0 + HARDENED, 0 + HARDENED, 1, 0],
                script_type: MultisigScriptType::P2wshP2sh,
                expected_address: "341hw7cuzpf2AtSuXupX5Pu3tkkXv24bvo",
                expected_displayed_address: "341h w7cu zpf2 AtSu XupX 5Pu3 tkkX v24b vo",
            },
        ];
        for test in tests.iter() {
            let name = "some name";
            mock_unlocked_using_mnemonic(
                "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
                "",
            );

            let multisig = Multisig {
                threshold: test.threshold,
                xpubs: test.xpubs.iter().map(|s| parse_xpub(s).unwrap()).collect(),
                our_xpub_index: test.our_xpub_index,
                script_type: test.script_type as _,
            };
            let mut mock_hal = TestingHal::new();
            let account_keypath = &test.keypath[..test.keypath.len() - 2];
            let hash = multisig::get_hash(
                test.coin,
                &multisig,
                multisig::SortXpubs::Yes,
                account_keypath,
            )
            .unwrap();
            mock_hal.memory.multisig_set_by_hash(&hash, name).unwrap();
            let req = pb::BtcPubRequest {
                coin: test.coin as _,
                keypath: test.keypath.to_vec(),
                display: true,
                output: Some(Output::ScriptConfig(BtcScriptConfig {
                    config: Some(Config::Multisig(multisig)),
                })),
            };
            assert_eq!(
                process_pub(&mut mock_hal, &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_address.into(),
                })),
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![
                    Screen::Confirm {
                        title: "Receive to".into(),
                        body: test.expected_info.into(),
                        longtouch: false,
                    },
                    Screen::Confirm {
                        title: "Receive to".into(),
                        body: name.into(),
                        longtouch: false,
                    },
                    Screen::Confirm {
                        title: "Receive to".into(),
                        body: test.expected_displayed_address.into(),
                        longtouch: false,
                    },
                ]
            );
            assert_eq!(
                mock_hal.ui.confirm_qr_codes,
                vec![None, None, Some(test.expected_address.into())]
            );

            for display in [false, true] {
                let mut req = req.clone();
                req.display = display;
                req.keypath[account_keypath.len()] = 0;
                assert!(process_pub(&mut mock_hal, &req).await.is_ok());
                for branch in [2, 5000, HARDENED - 1] {
                    req.keypath[account_keypath.len()] = branch;
                    assert_eq!(
                        process_pub(&mut mock_hal, &req).await,
                        Err(Error::InvalidInput),
                    );
                }
            }
        }
    }

    #[async_test::test]
    async fn test_address_policy() {
        mock_unlocked_using_mnemonic(
            "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
            "",
        );

        const SOME_XPUB: &str = "tpubDFj9SBQssRHA5EB1ox58mcgF9sB61br9RGz6UrBukcNKmFe4fPgskZ4wigxQ1jSUzLdjnvvDHL8Z6L3ey5Ev5FNNqrDrePxwXsNHiLZhBTc";
        const KEYPATH_ACCOUNT_TESTNET: &[u32] =
            &[48 + HARDENED, 1 + HARDENED, 0 + HARDENED, 3 + HARDENED];
        const KEYPATH_ACCOUNT_MAINNET: &[u32] =
            &[48 + HARDENED, 0 + HARDENED, 0 + HARDENED, 3 + HARDENED];

        let our_key_testnet = pb::KeyOriginInfo {
            root_fingerprint: keystore::root_fingerprint().unwrap(),
            keypath: KEYPATH_ACCOUNT_TESTNET.to_vec(),
            xpub: Some(
                crate::keystore::get_xpub(
                    &mut TestingHal::new(),
                    KEYPATH_ACCOUNT_TESTNET,
                    crate::keystore::Compute::Once,
                )
                .await
                .unwrap()
                .into(),
            ),
        };
        let our_key_mainnet = pb::KeyOriginInfo {
            root_fingerprint: keystore::root_fingerprint().unwrap(),
            keypath: KEYPATH_ACCOUNT_MAINNET.to_vec(),
            xpub: Some(
                crate::keystore::get_xpub(
                    &mut TestingHal::new(),
                    KEYPATH_ACCOUNT_MAINNET,
                    crate::keystore::Compute::Once,
                )
                .await
                .unwrap()
                .into(),
            ),
        };
        let some_key = pb::KeyOriginInfo {
            root_fingerprint: vec![],
            keypath: vec![],
            xpub: Some(parse_xpub(SOME_XPUB).unwrap()),
        };

        struct Test<'a> {
            coin: BtcCoin,
            policy: &'a str,
            keys: &'a [pb::KeyOriginInfo],
            keypath: &'a [u32],
            expected_address: &'a str,
            expected_displayed_address: &'a str,
        }
        let tests = &[
            Test {
                coin: BtcCoin::Btc,
                policy: "wsh(multi(2,@0/**,@1/**))",
                keys: &[our_key_mainnet.clone(), some_key.clone()],
                keypath: &[
                    48 + HARDENED,
                    0 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    0,
                    0,
                ],
                expected_address: "bc1q9n0nxanmarawjpj2xz0echuhk4a2qga99xpn0nrpgfv2vv9279vsvrh6rj",
                expected_displayed_address: "bc1q 9n0n xanm araw jpj2 xz0e chuh k4a2 qga9 9xpn 0nrp gfv2 vv92 79vs vrh6 rj",
            },
            Test {
                coin: BtcCoin::Tbtc,
                policy: "wsh(multi(2,@0/**,@1/**))",
                keys: &[our_key_testnet.clone(), some_key.clone()],
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    0,
                    0,
                ],
                expected_address: "tb1qvq2793p7nyuxzqn5ts3kgqywxn9kj277skyvtz895gf7urfdxenqvq39sp",
                expected_displayed_address: "tb1q vq27 93p7 nyux zqn5 ts3k gqyw xn9k j277 skyv tz89 5gf7 urfd xenq vq39 sp",
            },
            Test {
                coin: BtcCoin::Tbtc,
                policy: "wsh(andor(pk(@0/**),older(12960),pk(@1/**)))",
                keys: &[our_key_testnet.clone(), some_key.clone()],
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    0,
                    0,
                ],
                expected_address: "tb1qeah5dqvya674w60ce6d3gk2xy7n8n0g4weztlywdd6zhu0csdv7s8yynr3",
                expected_displayed_address: "tb1q eah5 dqvy a674 w60c e6d3 gk2x y7n8 n0g4 wezt lywd d6zh u0cs dv7s 8yyn r3",
            },
            Test {
                coin: BtcCoin::Tbtc,
                policy: "wsh(or_b(pk(@0/<10;11>/*),s:pk(@1/**)))",
                keys: &[our_key_testnet.clone(), some_key.clone()],
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    10,
                    0,
                ],
                expected_address: "tb1qeyetg3vgjvrgax0c5z70yuev3egdtxvv870jvzn235agtqe0l3gqytjrmc",
                expected_displayed_address: "tb1q eyet g3vg jvrg ax0c 5z70 yuev 3egd txvv 870j vzn2 35ag tqe0 l3gq ytjr mc",
            },
            Test {
                coin: BtcCoin::Tbtc,
                policy: "wsh(or_b(pk(@0/<10;11>/*),s:pk(@1/**)))",
                keys: &[our_key_testnet.clone(), some_key.clone()],
                keypath: &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    11,
                    5,
                ],
                expected_address: "tb1qkfpeqx87pwjruet9c2xt88n6k47mz9q9m5jt77906780qrv4sl4sr5m72q",
                expected_displayed_address: "tb1q kfpe qx87 pwjr uet9 c2xt 88n6 k47m z9q9 m5jt 7790 6780 qrv4 sl4s r5m7 2q",
            },
        ];
        for test in tests {
            let policy = pb::btc_script_config::Policy {
                policy: test.policy.into(),
                keys: test.keys.to_vec(),
            };

            // Register policy.
            let name = "some name";
            let mut mock_hal = TestingHal::new();
            let hash = policies::get_hash(test.coin, &policy).unwrap();
            mock_hal.memory.multisig_set_by_hash(&hash, name).unwrap();
            let req = pb::BtcPubRequest {
                coin: test.coin as _,
                keypath: test.keypath.to_vec(),
                display: false,
                output: Some(Output::ScriptConfig(BtcScriptConfig {
                    config: Some(Config::Policy(policy)),
                })),
            };
            assert_eq!(
                process_pub(&mut mock_hal, &req).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: test.expected_address.into(),
                })),
            );

            let mut req = req.clone();
            req.display = true;
            assert!(process_pub(&mut mock_hal, &req).await.is_ok());
            assert_eq!(
                mock_hal.ui.confirm_qr_codes.last().unwrap().as_deref(),
                Some(test.expected_address)
            );
        }
    }
}
