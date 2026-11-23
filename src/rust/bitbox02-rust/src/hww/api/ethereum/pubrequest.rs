// SPDX-License-Identifier: Apache-2.0

use super::Error;
use super::pb;
use crate::hal::ui::{ConfirmKind, ConfirmParams};

use pb::eth_pub_request::OutputType;
use pb::eth_response::Response;

use crate::bip32;
use crate::hal::Ui;
use crate::keystore;

async fn process_address(
    hal: &mut impl crate::hal::Hal,
    request: &pb::EthPubRequest,
) -> Result<Response, Error> {
    let coin = pb::EthCoin::try_from(request.coin)?;

    let params = super::params::get_and_warn_unknown(hal, Some(coin), request.chain_id).await?;
    // If a contract_address is provided, it has to be a supported ERC20-token.
    let erc20_params: Option<erc20_params::Params> = if request.contract_address.is_empty() {
        None
    } else {
        let address: [u8; 20] = request
            .contract_address
            .as_slice()
            .try_into()
            .or(Err(Error::InvalidInput))?;
        Some(erc20_params::get(params.chain_id, address).ok_or(Error::InvalidInput)?)
    };

    let address =
        super::derive_address(hal, &request.keypath, crate::keystore::Compute::Twice).await?;

    if request.display {
        let address_display = super::address::format_display_address(&address);
        let title = match erc20_params {
            Some(erc20_params) => format!("{}\n{}", params.name, erc20_params.unit),
            None => params.name.into(),
        };
        super::keypath::warn_unusual_keypath(hal, &params, &title, &request.keypath).await?;
        hal.ui()
            .confirm(&ConfirmParams {
                title: &title,
                title_autowrap: true,
                body: &address_display,
                scrollable: true,
                kind: ConfirmKind::Address,
                qr_code: Some(&address),
                ..Default::default()
            })
            .await?;
    }

    Ok(Response::Pub(pb::PubResponse { r#pub: address }))
}

async fn process_xpub(
    hal: &mut impl crate::hal::Hal,
    request: &pb::EthPubRequest,
) -> Result<Response, Error> {
    if request.display {
        // No xpub user verification for now.
        return Err(Error::InvalidInput);
    }

    if !super::keypath::is_valid_keypath_xpub(&request.keypath) {
        return Err(Error::InvalidInput);
    }
    let xpub = keystore::get_xpub(hal, &request.keypath, keystore::Compute::Twice)
        .await
        .or(Err(Error::InvalidInput))?
        .serialize_str(bip32::XPubType::Xpub)?;

    Ok(Response::Pub(pb::PubResponse { r#pub: xpub }))
}

pub async fn process(
    hal: &mut impl crate::hal::Hal,
    request: &pb::EthPubRequest,
) -> Result<Response, Error> {
    let output_type = OutputType::try_from(request.output_type)?;
    match output_type {
        OutputType::Address => process_address(hal, request).await,
        OutputType::Xpub => process_xpub(hal, request).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::TestingHal;
    use crate::hal::testing::ui::Screen;
    use crate::keystore::testing::mock_unlocked;
    use alloc::boxed::Box;
    use hex_lit::hex;
    use util::bip32::HARDENED;

    #[async_test::test]
    pub async fn test_process_xpub() {
        const EXPECTED_XPUB: &str = "xpub6FNKHYBc1HTwuwZcj4dz7xiG1kN7Hs3v7efYmgtzu1Gv6wJXxaCnFdQDRodbQpJKwdeVBf1RRNHARa6FsUMTCuRe2gKR7xCkSDdnppUp9oW";
        const XPUB_M45: &str = "xpub67uTYzYstMMVao9Z7sseYh5m9N51ft82f6Wo3Lp773Qxe1JxFFDyP71C3xvo3jZ3p1Cg3xZQ8eqsFBHYEVFZt9iqoTBEcCigcmxF1xgqBPm";
        let request = pb::EthPubRequest {
            output_type: OutputType::Xpub as _,
            keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0].to_vec(),
            coin: pb::EthCoin::Eth as _,
            display: false,
            contract_address: b"".to_vec(),
            chain_id: 0,
        };

        // All good.
        mock_unlocked();
        for (keypath, expected_xpub) in [
            (request.keypath.as_slice(), EXPECTED_XPUB),
            (&[45 + HARDENED], XPUB_M45),
        ] {
            let mut hal = TestingHal::new();
            let request = pb::EthPubRequest {
                keypath: keypath.to_vec(),
                ..request.clone()
            };
            assert_eq!(
                process(&mut hal, &request).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: expected_xpub.into()
                }))
            );
            assert!(hal.ui.screens.is_empty());
            assert_eq!(
                process(
                    &mut hal,
                    &pb::EthPubRequest {
                        display: true,
                        ..request
                    },
                )
                .await,
                Err(Error::InvalidInput)
            );
        }

        // Wrong keypath (wrong expected coin)
        let mut invalid_request = request.clone();
        invalid_request.keypath[1] = 61 + HARDENED;
        assert_eq!(
            process(&mut TestingHal::new(), &invalid_request).await,
            Err(Error::InvalidInput)
        );

        // xpub fetching/encoding failed.
        keystore::lock();
        assert_eq!(
            process(&mut TestingHal::new(), &request).await,
            Err(Error::InvalidInput)
        );
    }

    #[async_test::test]
    pub async fn test_process_address() {
        const ADDRESS: &str = "0x773A77b9D32589be03f9132AF759e294f7851be9";
        const DISPLAY_ADDRESS: &str = "0x 773A 77b9 D325 89be 03f9 132A F759 e294 f785 1be9";

        let request = pb::EthPubRequest {
            output_type: OutputType::Address as _,
            keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
            coin: pb::EthCoin::Eth as _,
            display: false,
            contract_address: b"".to_vec(),
            chain_id: 0,
        };

        for (keypath, chain_id, name, expected_address, expected_display_address) in [
            (
                request.keypath.as_slice(),
                request.chain_id,
                "Ethereum",
                ADDRESS,
                DISPLAY_ADDRESS,
            ),
            (
                &[45 + HARDENED, 60, 0, 0, 0],
                1,
                "Ethereum",
                "0xB51950d0370e862c128c9A1cdF264a4e985Db203",
                "0x B519 50d0 370e 862c 128c 9A1c dF26 4a4e 985D b203",
            ),
            (
                &[45 + HARDENED, 1, 0, 0, 0],
                11155111,
                "Sepolia",
                "0x0B7Da1c495b03BF966596c6a1c3E7929bacFEB87",
                "0x 0B7D a1c4 95b0 3BF9 6659 6c6a 1c3E 7929 bacF EB87",
            ),
        ] {
            let mut request = pb::EthPubRequest {
                keypath: keypath.to_vec(),
                chain_id,
                ..request.clone()
            };

            // All good.
            mock_unlocked();
            let mut mock_hal = TestingHal::new();
            assert_eq!(
                process(&mut mock_hal, &request).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: expected_address.into()
                }))
            );
            assert!(mock_hal.ui.screens.is_empty());

            // All good, with display.
            mock_unlocked();
            let mut mock_hal = TestingHal::new();
            request.display = true;
            assert_eq!(
                process(&mut mock_hal, &request).await,
                Ok(Response::Pub(pb::PubResponse {
                    r#pub: expected_address.into()
                }))
            );
            assert_eq!(
                mock_hal.ui.screens,
                vec![Screen::Confirm {
                    title: name.into(),
                    body: expected_display_address.into(),
                    longtouch: false,
                }]
            );
            assert_eq!(
                mock_hal.ui.confirm_qr_codes,
                vec![Some(expected_address.into())]
            );
        }

        // All good, with display, unusual keypath.
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &pb::EthPubRequest {
                    output_type: OutputType::Address as _,
                    keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
                    coin: pb::EthCoin::Eth as _,
                    display: true,
                    contract_address: b"".to_vec(),
                    chain_id: 11155111,
                }
            )
            .await,
            Ok(Response::Pub(pb::PubResponse {
                r#pub: ADDRESS.into()
            }))
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![
                Screen::Confirm {
                    title: "Sepolia".into(),
                    body: "Warning: unusual keypath m/44'/60'/0'/0/0. Proceed only if you know what you are doing.".into(),
                    longtouch: false,
                },
                Screen::Confirm {
                    title: "Sepolia".into(),
                    body: DISPLAY_ADDRESS.into(),
                    longtouch: false,
                },
            ]
        );
        assert_eq!(
            mock_hal.ui.confirm_qr_codes,
            vec![None, Some(ADDRESS.into())]
        );

        // Keystore locked.
        keystore::lock();
        assert_eq!(
            process(
                &mut TestingHal::new(),
                &pb::EthPubRequest {
                    output_type: OutputType::Address as _,
                    keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
                    coin: pb::EthCoin::Eth as _,
                    display: true,
                    contract_address: b"".to_vec(),
                    chain_id: 0,
                }
            )
            .await,
            Err(Error::InvalidInput)
        );

        // Params not found.
        let mut invalid_request = request.clone();
        invalid_request.coin = 100;
        assert_eq!(
            process(&mut TestingHal::new(), &invalid_request).await,
            Err(Error::InvalidInput)
        );

        // Wrong keypath (wrong expected coin)
        let mut invalid_request = request.clone();
        invalid_request.keypath[1] = 61 + HARDENED;
        assert_eq!(
            process(&mut TestingHal::new(), &invalid_request).await,
            Err(Error::InvalidInput)
        );

        // Wrong keypath (account too high)
        assert_eq!(
            process(
                &mut TestingHal::new(),
                &pb::EthPubRequest {
                    output_type: OutputType::Address as _,
                    keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 100].to_vec(),
                    coin: pb::EthCoin::Eth as _,
                    display: false,
                    contract_address: b"".to_vec(),
                    chain_id: 0,
                }
            )
            .await,
            Err(Error::InvalidInput)
        );
    }

    #[async_test::test]
    pub async fn test_process_erc20_address() {
        const ADDRESS: &str = "0x773A77b9D32589be03f9132AF759e294f7851be9";
        const DISPLAY_ADDRESS: &str = "0x 773A 77b9 D325 89be 03f9 132A F759 e294 f785 1be9";
        const CONTRACT_ADDRESS: [u8; 20] = hex!("dac17f958d2ee523a2206206994597c13d831ec7");

        let request = pb::EthPubRequest {
            output_type: OutputType::Address as _,
            keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
            coin: pb::EthCoin::Eth as _,
            display: false,
            contract_address: CONTRACT_ADDRESS.to_vec(),
            chain_id: 0,
        };

        // All good.
        mock_unlocked();
        assert_eq!(
            process(&mut TestingHal::new(), &request).await,
            Ok(Response::Pub(pb::PubResponse {
                r#pub: ADDRESS.into()
            }))
        );

        // All good, with display.
        mock_unlocked();
        let mut mock_hal = TestingHal::new();
        assert_eq!(
            process(
                &mut mock_hal,
                &pb::EthPubRequest {
                    output_type: OutputType::Address as _,
                    keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
                    coin: pb::EthCoin::Eth as _,
                    display: true,
                    contract_address: CONTRACT_ADDRESS.to_vec(),
                    chain_id: 0,
                }
            )
            .await,
            Ok(Response::Pub(pb::PubResponse {
                r#pub: ADDRESS.into()
            }))
        );
        assert_eq!(
            mock_hal.ui.screens,
            vec![Screen::Confirm {
                title: "Ethereum\nUSDT".into(),
                body: DISPLAY_ADDRESS.into(),
                longtouch: false,
            }]
        );

        // ERC20 params not found / invalid contract address.
        assert_eq!(
            process(
                &mut TestingHal::new(),
                &pb::EthPubRequest {
                    output_type: OutputType::Address as _,
                    keypath: [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0, 0].to_vec(),
                    coin: pb::EthCoin::Eth as _,
                    display: false,
                    contract_address: b"aaaaaaaaaaaaaaaaaaaa".to_vec(),
                    chain_id: 0,
                }
            )
            .await,
            Err(Error::InvalidInput)
        );
    }
}
