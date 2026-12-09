// SPDX-License-Identifier: Apache-2.0

use super::Error;
use super::params::Params;
use crate::hal::Ui;
use crate::hal::ui::ConfirmParams;
use crate::i18n::I18n as _;
use util::bip32::HARDENED;

const ACCOUNT_MAX: u32 = 99; // 100 accounts

pub fn is_valid_keypath_coin(keypath: &[u32], coin_type: u32) -> bool {
    if coin_type >= HARDENED {
        return false;
    }
    match keypath {
        [purpose, coin, ..] if *purpose == 44 + HARDENED => *coin == coin_type + HARDENED,
        [purpose, coin, ..] if *purpose == 45 + HARDENED => *coin == coin_type,
        _ => false,
    }
}

/// If the second element of `keypath` does not match the expected bip44 coin value for the given
/// coin, we warn the user about an unusual keypath.
///
/// The keypath is already assumed to be validated and that the second element is one of the
/// Ethereum bip44 values, e.g. `60'` or `1'`, or their unhardened equivalents for Casa.
///
/// A warning suffices so the user does not accidentally send e.g. mainnet coins to a testnet path
/// (m/44'/1'/...). It is safe to make a transaction on the 'wrong' keypath as the chain id is
/// unique and part of the transaction sighash.
pub async fn warn_unusual_keypath(
    hal: &mut impl crate::hal::Hal,
    params: &Params,
    title: &str,
    keypath: &[u32],
) -> Result<(), Error> {
    if keypath.len() < 2 {
        return Err(Error::InvalidInput);
    }
    if !is_valid_keypath_coin(keypath, params.slip44()) {
        let body = crate::tr_format!(
            hal,
            "Warning: unusual keypath {}. Proceed only if you know what you are doing.",
            &[&util::bip32::to_string(keypath)],
        );
        return Ok(hal
            .ui()
            .confirm(&ConfirmParams {
                title,
                body: &body,
                title_autowrap: true,
                scrollable: true,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?);
    }
    Ok(())
}

/// Does limit checks the keypath, whitelisting bip44 purpose, account and change.
/// Allows the well-known xpubs of m/44'/60'/0'/0 and m/44'/1'/0'/0,
/// as well m/44'/60'/0' and m/44'/1'/0' (same but only the hardened prefix).
/// Since ethereum doesn't use the "change" path part it is always 0 and have become part of the
/// xpub keypath.
/// Also allows m/45', used/exported by Casa.
/// Returns true if the keypath is valid, false if it is invalid.
pub fn is_valid_keypath_xpub(keypath: &[u32]) -> bool {
    keypath == [44 + HARDENED, 60 + HARDENED, 0 + HARDENED, 0]
        || keypath == [44 + HARDENED, 1 + HARDENED, 0 + HARDENED, 0]
        || keypath == [44 + HARDENED, 60 + HARDENED, 0 + HARDENED]
        || keypath == [44 + HARDENED, 1 + HARDENED, 0 + HARDENED]
        || keypath == [45 + HARDENED]
}

/// Does limit checks the keypath, whitelisting bip44 purpose, account and change.
/// Also allows Casa's m/45'/{1,60}/0/0/0, with 1 for testnets and 60 for mainnets.
/// Returns true if the keypath is valid, false if it is invalid.
pub fn is_valid_keypath_address(keypath: &[u32]) -> bool {
    if keypath == [45 + HARDENED, 1, 0, 0, 0] || keypath == [45 + HARDENED, 60, 0, 0, 0] {
        return true;
    }
    if keypath.len() != 5 {
        return false;
    }
    if !is_valid_keypath_xpub(&keypath[..4]) {
        return false;
    }
    if keypath[4] > ACCOUNT_MAX {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::testing::{Screen, TestingHal};

    #[test]
    fn test_is_valid_keypath_coin() {
        for coin_type in [1, 60] {
            for keypath in [
                [44 + HARDENED, coin_type + HARDENED, HARDENED, 0, 0],
                [45 + HARDENED, coin_type, 0, 0, 0],
            ] {
                assert!(is_valid_keypath_coin(&keypath, coin_type));
                assert!(!is_valid_keypath_coin(&keypath, coin_type + 1));
                assert!(!is_valid_keypath_coin(&keypath, coin_type + HARDENED));
                let mut invalid = keypath;
                invalid[1] ^= HARDENED;
                assert!(!is_valid_keypath_coin(&invalid, coin_type));
            }
        }
        for keypath in [&[][..], &[45 + HARDENED], &[46 + HARDENED, 60]] {
            assert!(!is_valid_keypath_coin(keypath, 60));
        }
    }

    #[async_test::test]
    async fn test_warn_unusual_keypath() {
        for chain_id in [1, 11155111] {
            let params =
                super::super::params::get_and_warn_unknown(&mut TestingHal::new(), None, chain_id)
                    .await
                    .unwrap();
            for coin in [1, 60] {
                for keypath in [
                    [44 + HARDENED, coin + HARDENED, HARDENED, 0, 0],
                    [45 + HARDENED, coin, 0, 0, 0],
                ] {
                    let mut hal = TestingHal::new();
                    assert_eq!(
                        warn_unusual_keypath(&mut hal, &params, params.name, &keypath).await,
                        Ok(())
                    );
                    if coin == params.slip44() {
                        assert!(hal.ui.screens.is_empty());
                    } else {
                        assert_eq!(
                            hal.ui.screens,
                            vec![Screen::Confirm {
                                title: params.name.into(),
                                body: format!(
                                    "Warning: unusual keypath {}. Proceed only if you know what you are doing.",
                                    util::bip32::to_string(&keypath),
                                ),
                                longtouch: false,
                            }],
                        );
                        let mut hal = TestingHal::new();
                        hal.ui.abort_nth(0);
                        assert_eq!(
                            warn_unusual_keypath(&mut hal, &params, params.name, &keypath).await,
                            Err(Error::UserAbort)
                        );
                    }
                }
            }
            for keypath in [&[][..], &[45 + HARDENED]] {
                assert_eq!(
                    warn_unusual_keypath(&mut TestingHal::new(), &params, params.name, keypath)
                        .await,
                    Err(Error::InvalidInput)
                );
            }
        }
    }

    #[test]
    fn test_is_valid_keypath_xpub() {
        for keypath in [
            &[44 + HARDENED, 60 + HARDENED, HARDENED, 0][..],
            &[44 + HARDENED, 60 + HARDENED, HARDENED],
            &[44 + HARDENED, 1 + HARDENED, HARDENED, 0],
            &[44 + HARDENED, 1 + HARDENED, HARDENED],
            &[45 + HARDENED],
        ] {
            assert!(is_valid_keypath_xpub(keypath));
        }
        for keypath in [
            // wrong coin.
            &[44 + HARDENED, HARDENED, HARDENED, 0][..],
            &[44 + HARDENED, HARDENED, HARDENED],
            // too short
            &[44 + HARDENED, 60 + HARDENED],
            &[],
            &[45],
            &[46 + HARDENED],
            // too long
            &[44 + HARDENED, 60 + HARDENED, HARDENED, 0, 0],
        ] {
            assert!(!is_valid_keypath_xpub(keypath));
        }
        for coin in [1, 60] {
            let keypath = [45 + HARDENED, coin, 0, 0, 0];
            for depth in 2..=keypath.len() {
                assert!(!is_valid_keypath_xpub(&keypath[..depth]));
            }
        }
    }

    #[test]
    fn test_is_valid_keypath_address() {
        // 100 good paths.
        for account in 0..100 {
            for coin in [1, 60] {
                assert!(is_valid_keypath_address(&[
                    44 + HARDENED,
                    coin + HARDENED,
                    HARDENED,
                    0,
                    account
                ]));
            }
            // wrong coin
            assert!(!is_valid_keypath_address(&[
                44 + HARDENED,
                0 + HARDENED,
                0 + HARDENED,
                0,
                account
            ]));
        }
        for (keypath, account_max) in [
            ([44 + HARDENED, 60 + HARDENED, HARDENED, 0, 0], 99),
            ([44 + HARDENED, 1 + HARDENED, HARDENED, 0, 0], 99),
            ([45 + HARDENED, 60, 0, 0, 0], 0),
            ([45 + HARDENED, 1, 0, 0, 0], 0),
        ] {
            assert!(is_valid_keypath_address(&keypath));

            // account too high
            let mut invalid = keypath;
            invalid[4] = account_max + 1;
            assert!(!is_valid_keypath_address(&invalid));

            // too short
            for depth in 0..keypath.len() {
                assert!(!is_valid_keypath_address(&keypath[..depth]));
            }
            // too long
            let mut invalid = keypath.to_vec();
            invalid.push(0);
            assert!(!is_valid_keypath_address(&invalid));

            // tweak keypath elements
            for index in 0..4 {
                let mut invalid = keypath;
                invalid[index] += 1;
                assert!(!is_valid_keypath_address(&invalid));
                invalid = keypath;
                invalid[index] ^= HARDENED;
                assert!(!is_valid_keypath_address(&invalid));
            }
            let mut invalid = keypath;
            invalid[4] ^= HARDENED;
            assert!(!is_valid_keypath_address(&invalid));
        }
    }
}
