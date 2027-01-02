// SPDX-License-Identifier: Apache-2.0

use super::Error;
use super::params::Params;
use super::pb;
use crate::hal::ui::ConfirmParams;
use crate::i18n::I18n as _;
use pb::BtcCoin;

use pb::btc_script_config::Policy;

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use core::str::FromStr;

use util::bip32::HARDENED;

use crate::bip32;
use crate::hal::{Memory, Ui};
use crate::workflow::confirm;
use crate::xpubcache::Bip32XpubCache;

use bitcoin::relative::{Height, LockTime, Time};
use bitcoin::taproot::{LeafVersion, TapLeafHash, TapTweakHash};

use digest::Digest;
use util::sha256::Sha256;

// Arbitrary limit of keys that can be present in a policy.
const MAX_KEYS: usize = 20;

// Conservative rather than exact stack threshold. Miniscript encoding uses relatively small
// synchronous recursion frames, so 64 preserves useful policy depth while bounding stack use.
const MAX_MINISCRIPT_ENCODE_DEPTH: usize = 64;

fn validate_miniscript<Pk, Ctx>(miniscript: &miniscript::Miniscript<Pk, Ctx>) -> Result<(), Error>
where
    Pk: miniscript::MiniscriptKey,
    Ctx: miniscript::ScriptContext,
{
    // tree_height counts edges, while encoding also creates a frame for the root.
    if miniscript.ext.tree_height >= MAX_MINISCRIPT_ENCODE_DEPTH {
        return Err(Error::InvalidInput);
    }
    if miniscript.iter().any(|fragment| match fragment.node {
        // Hash fragments and raw public-key hashes are not supported. Reject them before a policy
        // can be registered or used.
        miniscript::Terminal::Sha256(_)
        | miniscript::Terminal::Hash256(_)
        | miniscript::Terminal::Hash160(_)
        | miniscript::Terminal::Ripemd160(_)
        | miniscript::Terminal::RawPkH(_) => true,
        miniscript::Terminal::Older(locktime) => {
            // We display the raw older(n) operand. Reject reserved bits and zero durations
            // because a large n can suggest a long delay even when Bitcoin enforces none.
            // Decoding and re-encoding a BIP68 locktime drops any reserved bits.
            let decoded = LockTime::from(locktime);
            decoded.to_consensus_u32() != locktime.to_consensus_u32()
                || decoded.is_satisfied_by(Height::ZERO, Time::ZERO)
        }
        _ => false,
    }) {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

// We only support Bitcoin for now.
fn check_enabled(coin: BtcCoin) -> Result<(), Error> {
    if !matches!(coin, BtcCoin::Btc | BtcCoin::Tbtc) {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

/// Checks if the key is our key by comparing the root fingerprints
/// and deriving and comparing the xpub at the keypath.
async fn is_our_key(
    hal: &mut impl crate::hal::Hal,
    key: &pb::KeyOriginInfo,
    our_root_fingerprint: &[u8],
) -> Result<bool, Error> {
    match key {
        pb::KeyOriginInfo {
            root_fingerprint,
            keypath,
            xpub: Some(xpub),
            ..
        } if root_fingerprint.as_slice() == our_root_fingerprint => {
            if keypath.len() > super::MAX_KEYPATH_DEPTH {
                return Err(Error::InvalidInput);
            }
            let our_xpub = crate::keystore::get_xpub(hal, keypath, crate::keystore::Compute::Once)
                .await?
                .serialize(None)?;
            let maybe_our_xpub = bip32::Xpub::from(xpub).serialize(None)?;
            Ok(our_xpub == maybe_our_xpub)
        }
        _ => Ok(false),
    }
}

/// Parses a wallet policy of the form `@NUM1/<NUM2;NUM3>/*` into `(NUM1,NUM2,NUM3)`.
/// `@NUM/**` is equivalent o `@NUM/<0;1>/*`.
/// The derivation numbers are checked to be distinct and unhardened.
fn parse_wallet_policy_pk(pk: &str) -> Result<(usize, u32, u32), ()> {
    fn validate_decimal(num: &str) -> Result<(), ()> {
        if num.is_empty()
            || !num.bytes().all(|byte| byte.is_ascii_digit())
            || (num.len() > 1 && num.starts_with('0'))
        {
            Err(())
        } else {
            Ok(())
        }
    }
    let (left, right) = pk.strip_prefix('@').ok_or(())?.split_once('/').ok_or(())?;
    validate_decimal(left)?;
    let (receive_index, change_index): (u32, u32) = match right {
        "**" => (0, 1),
        right => {
            let (left_number_str, right_number_str) = right
                .strip_prefix('<')
                .ok_or(())?
                .strip_suffix(">/*")
                .ok_or(())?
                .split_once(';')
                .ok_or(())?;
            validate_decimal(left_number_str)?;
            validate_decimal(right_number_str)?;
            (
                left_number_str.parse().or(Err(()))?,
                right_number_str.parse().or(Err(()))?,
            )
        }
    };
    if receive_index == change_index || receive_index >= HARDENED || change_index >= HARDENED {
        return Err(());
    }
    Ok((left.parse().or(Err(()))?, receive_index, change_index))
}

/// Given policy pubkeys like `@0/<left;right>/*` and the keys list, determine if the given keypath
/// is valid and whether it points to a receive or change address. We also return the matched
/// pubkey.
///
/// Example: pubkeys "@0/<10;11>/*" and "@1/<20;21>/*", with our key [fp/48'/1'/0'/3']xpub...],
/// derived using keypath m/48'/1'/0'/3'/11/5 means that this is the address index 5 at the change
/// path.
fn get_change_and_address_index<R: core::convert::AsRef<str>, T: core::iter::Iterator<Item = R>>(
    pubkeys: T,
    keys: &[pb::KeyOriginInfo],
    is_our_key: &[bool],
    keypath: &[u32],
) -> Result<(bool, u32), Error> {
    for pk in pubkeys {
        let (key_index, multipath_index_left, multipath_index_right) =
            parse_wallet_policy_pk(pk.as_ref()).or(Err(Error::InvalidInput))?;

        match keys.get(key_index) {
            Some(pb::KeyOriginInfo {
                keypath: keypath_account,
                ..
            }) if is_our_key[key_index]
                && keypath.starts_with(keypath_account)
                && keypath.len() == keypath_account.len() + 2 =>
            {
                let keypath_change = keypath[keypath.len() - 2];
                let is_change = if keypath_change == multipath_index_left {
                    false
                } else if keypath_change == multipath_index_right {
                    true
                } else {
                    continue;
                };
                return Ok((is_change, keypath[keypath.len() - 1]));
            }
            _ => continue,
        }
    }
    Err(Error::InvalidInput)
}

struct WalletPolicyPkTranslator<'a> {
    keys: &'a [pb::KeyOriginInfo],
    is_change: bool,
    address_index: u32,
}

impl miniscript::Translator<String> for WalletPolicyPkTranslator<'_> {
    type TargetPk = bitcoin::secp256k1::PublicKey;
    type Error = Error;

    fn pk(&mut self, pk: &String) -> Result<bitcoin::secp256k1::PublicKey, Error> {
        let (key_index, multipath_index_left, multipath_index_right) =
            parse_wallet_policy_pk(pk).or(Err(Error::InvalidInput))?;

        match self.keys.get(key_index) {
            Some(pb::KeyOriginInfo {
                xpub: Some(xpub), ..
            }) => {
                let multipath_index = if self.is_change {
                    multipath_index_right
                } else {
                    multipath_index_left
                };
                let derived_xpub =
                    bip32::Xpub::from(xpub).derive(&[multipath_index, self.address_index])?;
                Ok(
                    bitcoin::secp256k1::PublicKey::from_slice(derived_xpub.public_key())
                        .or(Err(Error::Generic))?,
                )
            }
            _ => Err(Error::InvalidInput),
        }
    }

    // Miniscript hash fragments not supported.
    fn sha256(&mut self, _: &String) -> Result<bitcoin::hashes::sha256::Hash, Error> {
        Err(Error::InvalidInput)
    }

    fn hash256(&mut self, _: &String) -> Result<miniscript::hash256::Hash, Error> {
        Err(Error::InvalidInput)
    }

    fn hash160(&mut self, _: &String) -> Result<bitcoin::hashes::hash160::Hash, Error> {
        Err(Error::InvalidInput)
    }

    fn ripemd160(&mut self, _: &String) -> Result<bitcoin::hashes::ripemd160::Hash, Error> {
        Err(Error::InvalidInput)
    }
}

/// See `ParsedPolicy`.
#[derive(Debug)]
pub struct Wsh<T: miniscript::MiniscriptKey> {
    miniscript_expr: miniscript::Miniscript<T, miniscript::Segwitv0>,
}

impl Wsh<bitcoin::secp256k1::PublicKey> {
    /// Return the witness script of this concrete wsh() descriptor.
    pub fn witness_script(&self) -> Vec<u8> {
        self.miniscript_expr.encode().as_bytes().to_vec()
    }
}

impl Wsh<String> {
    /// Iterates over all pubkey placeholders in this wsh descriptor.
    /// Example: wsh(and_v(v:pk(A),pk(B))) iterates over A, B.
    /// This iterates the keys "left-to-right" in the descriptor.
    fn iter_pk(&self) -> impl Iterator<Item = String> + '_ {
        self.miniscript_expr.iter_pk()
    }
}

/// See `ParsedPolicy`.
#[derive(Debug)]
pub struct Tr<T: miniscript::MiniscriptKey> {
    inner: miniscript::descriptor::Tr<T>,
}

impl Tr<bitcoin::secp256k1::PublicKey> {
    /// Returns the serialized Taproot output key.
    pub fn output_key(&self) -> [u8; 32] {
        self.inner.spend_info().output_key().serialize()
    }

    /// Returns the tap leaf hash (as defined in BIP341) of the leaf whose script contains the given
    /// pubkey (serialized as a compressed pubkey). If the pubkey is not present in any leaf script,
    /// None is returned.
    ///
    /// Note that we assume that each pubkey is unique according to BIP-388 and validated by
    /// `validate_keys()`, so the leaf is unique.
    fn get_leaf_hash_by_pubkey(&self, pk: &[u8; 33]) -> Option<TapLeafHash> {
        for leaf in self.inner.leaves() {
            if leaf
                .miniscript()
                .iter_pk()
                .any(|pk2| *pk == pk2.serialize())
            {
                return Some(TapLeafHash::from_script(
                    &leaf.miniscript().encode(),
                    LeafVersion::TapScript,
                ));
            }
        }
        None
    }
}

impl Tr<String> {
    /// Iterates over the placeholder keys in the internal key and in each tapscript leaf,
    /// i.e. "left-to-right" in the descriptor.
    ///
    /// Example: `tr(A,{pk(B),pk(C)}` iterates over A,B,C.
    fn iter_pk(&self) -> impl Iterator<Item = String> + '_ {
        core::iter::once(self.inner.internal_key().clone()).chain(
            self.inner
                .leaves()
                .flat_map(|leaf| leaf.miniscript().iter_pk()),
        )
    }
}

pub enum TaprootSpendInfo {
    KeySpend(TapTweakHash),
    ScriptSpend(TapLeafHash),
}

/// See `ParsedPolicy`.
///
/// We don't use `miniscript::descriptor::Descriptor` as it supports much more than what we want
/// (Bare, Sh, ...) and pulls in a lot of additional code to support them, their script generation,
/// etc., bloating the firmware binary size significantly (at least +50kB). By wrapping/parsing only
/// the descriptors we want to support, we avoid this binary bloat.
#[derive(Debug)]
pub enum Descriptor<T: miniscript::MiniscriptKey> {
    // `wsh(...)` policies
    Wsh(Wsh<T>),
    // `tr(...)` Taproot policies
    Tr(Tr<T>),
}

/// Result of `parse()`.
#[derive(Debug)]
pub struct ParsedPolicy<'a> {
    policy: &'a Policy,
    // Cached flags for which keys in `policy.keys` are ours.
    // is_our_key[i] is true if policy.keys[i] is our key.
    is_our_key: Vec<bool>,
    // String for pubkeys so we can parse and process the placeholder wallet policy keys like
    // `@0/**` etc.
    pub descriptor: Descriptor<String>,
}

impl ParsedPolicy<'_> {
    /// Get the name of a registered policy account.
    ///
    /// Returns the name of the registered policy account if it exists or None otherwise.
    pub fn name(
        &self,
        hal: &mut impl crate::hal::Hal,
        params: &Params,
    ) -> Result<Option<String>, ()> {
        get_name(hal, params.coin, self.policy)
    }

    /// Iterates over the placeholder keys in this descriptor. For tr() descriptors, this covers the
    /// internal key and every key in every leaf script.
    /// This iterates the keys "left-to-right" in the descriptor.
    fn iter_pk(&self) -> alloc::boxed::Box<dyn Iterator<Item = String> + '_> {
        match &self.descriptor {
            Descriptor::Wsh(wsh) => alloc::boxed::Box::new(wsh.iter_pk()),
            Descriptor::Tr(tr) => alloc::boxed::Box::new(tr.iter_pk()),
        }
    }

    /// Check that it is impossible to create a derivation with duplicate pubkeys, assuming all the
    /// keys in the key vector are distinct.
    ///
    /// Even though the rust-miniscript library checks for duplicate keys (per miniscript expr), it
    /// does so on the raw miniscript, which would not catch e.g. that
    /// `wsh(or_b(pk(@0/<0;1>/*),s:pk(@0/<2;1>/*)))` has a duplicate change derivation if we derive
    /// at the receive path.
    ///
    /// For tr() descriptors, technically one can have duplicate keys as long as they are not in the
    /// same leaf script, but BIP-388 prohibits duplicate keys across all parts for simplicity.
    ///
    /// Also checks that each key is used, e.g. if there are 3 keys in the key vector, @0, @1 and @2
    /// must be present.
    fn validate_keys(&self) -> Result<(), Error> {
        // in "@key_index/<left;right>", keeps track of (key_index,left) and
        // (key_index,right) to check for duplicates.
        let mut derivations_seen: Vec<(usize, u32)> = Vec::new();

        let mut keys_seen: Vec<bool> = vec![false; self.policy.keys.len()];

        for pk in self.iter_pk() {
            let (key_index, multipath_index_left, multipath_index_right) =
                parse_wallet_policy_pk(pk.as_ref()).or(Err(Error::InvalidInput))?;

            if derivations_seen.contains(&(key_index, multipath_index_left)) {
                return Err(Error::InvalidInput);
            }
            derivations_seen.push((key_index, multipath_index_left));
            if derivations_seen.contains(&(key_index, multipath_index_right)) {
                return Err(Error::InvalidInput);
            }
            derivations_seen.push((key_index, multipath_index_right));

            *keys_seen.get_mut(key_index).ok_or(Error::InvalidInput)? = true;
        }

        if !keys_seen.into_iter().all(|b| b) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }

    /// Validate a policy.
    /// - Coin is supported
    /// - Number of keys
    /// - At least one of the keys is ours
    /// - There are no duplicate or missing xpubs
    /// - No duplicate keys in the policy
    fn validate(&self) -> Result<(), Error> {
        let policy = self.policy;

        self.validate_keys()?;

        // Check that at least one key is ours.
        let has_our_key = self.is_our_key.iter().any(|&b| b);
        if !has_our_key {
            return Err(Error::InvalidInput);
        }

        // Check for duplicate xpubs and that all keys contain an xpub.
        // Extract all xpubs first.
        let xpubs: Vec<&pb::XPub> = policy
            .keys
            .iter()
            .map(|key| match key {
                pb::KeyOriginInfo {
                    xpub: Some(xpub), ..
                } => Ok(xpub),
                _ => Err(Error::InvalidInput),
            })
            .collect::<Result<Vec<&pb::XPub>, Error>>()?;
        // Xpub origin metadata does not affect child key derivation.
        if (1..xpubs.len()).any(|i| {
            xpubs[i..].iter().any(|xpub| {
                xpub.public_key == xpubs[i - 1].public_key
                    && xpub.chain_code == xpubs[i - 1].chain_code
            })
        }) {
            return Err(Error::InvalidInput);
        }

        Ok(())
    }

    /// Confirm the policy. In advanced mode, all details are shown. In basic mode, the advanced
    /// details are optional. Used to verify the policy during account registration (advanced mode),
    /// creating a receive address (basic mode) and signing a transaction (basic mode).
    pub async fn confirm(
        &self,
        hal: &mut impl crate::hal::Hal,
        title: &str,
        params: &Params,
        name: &str,
        mode: Mode,
    ) -> Result<(), Error> {
        let policy = self.policy;
        let body = crate::tr_format!(
            hal,
            "{}\npolicy with\n{} keys",
            &[params.name, &policy.keys.len().to_string()],
        );
        hal.ui()
            .confirm(&ConfirmParams {
                title,
                body: &body,
                accept_is_nextarrow: true,
                ..Default::default()
            })
            .await?;

        let name_title = crate::tr!(hal, "Name");
        confirm::confirm_value(
            hal,
            &ConfirmParams {
                title: &name_title,
                body: name,
                scrollable: true,
                accept_is_nextarrow: true,
                ..Default::default()
            },
        )
        .await?;

        if matches!(mode, Mode::Basic) {
            let body = crate::tr!(hal, "Show policy\ndetails?");
            if let Err(crate::hal::ui::UserAbort) = hal
                .ui()
                .confirm(&ConfirmParams {
                    body: &body,
                    accept_is_nextarrow: true,
                    ..Default::default()
                })
                .await
            {
                return Ok(());
            }
        }

        let policy_title = crate::tr!(hal, "Policy");
        confirm::confirm_value(
            hal,
            &ConfirmParams {
                title: &policy_title,
                body: &policy.policy,
                scrollable: true,
                accept_is_nextarrow: true,
                ..Default::default()
            },
        )
        .await?;

        let output_xpub_type = match params.coin {
            BtcCoin::Btc | BtcCoin::Ltc => bip32::XPubType::Xpub,
            BtcCoin::Tbtc | BtcCoin::Rbtc | BtcCoin::Tltc => bip32::XPubType::Tpub,
        };
        let num_keys = policy.keys.len();

        let taproot_unspendable_internal_key_index = self.taproot_is_unspendable_internal_key()?;

        for (i, key) in policy.keys.iter().enumerate() {
            let mut key_str = match key {
                pb::KeyOriginInfo {
                    root_fingerprint,
                    keypath,
                    xpub: Some(xpub),
                } => {
                    let xpub_str = bip32::Xpub::from(xpub)
                        .serialize_str(output_xpub_type)
                        .or(Err(Error::InvalidInput))?;
                    if root_fingerprint.is_empty() {
                        xpub_str
                    } else if root_fingerprint.len() != 4 {
                        return Err(Error::InvalidInput);
                    } else {
                        format!(
                            "[{}/{}]{}",
                            hex::encode(root_fingerprint),
                            util::bip32::to_string_no_prefix(keypath),
                            xpub_str
                        )
                    }
                }
                _ => return Err(Error::InvalidInput),
            };
            if self.is_our_key[i] {
                key_str = crate::tr_format!(hal, "This device: {}", &[&key_str])
            } else if Some(i) == taproot_unspendable_internal_key_index {
                key_str = crate::tr_format!(hal, "Provably unspendable: {}", &[&key_str])
            }
            if key_str.len() > confirm::MAX_CONFIRM_BODY_SIZE {
                return Err(Error::InvalidInput);
            }
            let key_title = crate::tr_format!(
                hal,
                "Key {}/{}",
                &[&(i + 1).to_string(), &num_keys.to_string()]
            );
            hal.ui()
                .confirm(&ConfirmParams {
                    title: &key_title,
                    body: key_str.as_str(),
                    scrollable: true,
                    longtouch: i == num_keys - 1 && matches!(mode, Mode::Advanced),
                    accept_is_nextarrow: true,
                    ..Default::default()
                })
                .await?;
        }
        Ok(())
    }

    /// Derive the descriptor of the policy at a receive or change path.
    /// This turns key placeholders into actual pubkeys.
    /// If is_change is false, the descriptor for the receive address is derived.
    /// If is_change is true, the descriptor for the change address is derived.
    /// Example: wsh(and_v(v:pk(@0/**),pk(@1/<20;21>/*))) derived using `is_change=false, address_index=5` derives
    /// wsh(and_v(v:pk(@0/0/5),pk(@1/20/5))).
    /// The same derived using `is_change=true` derives: wsh(and_v(v:pk(@0/1/5),pk(@1/21/5)))
    pub fn derive(
        &self,
        is_change: bool,
        address_index: u32,
    ) -> Result<Descriptor<bitcoin::secp256k1::PublicKey>, Error> {
        let mut translator = WalletPolicyPkTranslator {
            keys: self.policy.keys.as_ref(),
            is_change,
            address_index,
        };
        match &self.descriptor {
            Descriptor::Wsh(Wsh { miniscript_expr }) => {
                let miniscript_expr = match miniscript_expr.translate_pk(&mut translator) {
                    Ok(m) => m,
                    Err(miniscript::TranslateErr::TranslatorErr(e)) => return Err(e),
                    Err(miniscript::TranslateErr::OuterError(_)) => return Err(Error::Generic),
                };
                Ok(Descriptor::Wsh(Wsh { miniscript_expr }))
            }
            Descriptor::Tr(Tr { inner }) => {
                let derived = match inner.translate_pk(&mut translator) {
                    Ok(m) => m,
                    Err(miniscript::TranslateErr::TranslatorErr(e)) => return Err(e),
                    Err(miniscript::TranslateErr::OuterError(_)) => return Err(Error::Generic),
                };
                Ok(Descriptor::Tr(Tr { inner: derived }))
            }
        }
    }

    /// Derive the descriptor of the policy derived at the given full keypath.
    /// This turns key placeholders into actual pubkeys.
    /// Example: wsh(and_v(v:pk(@0/<10;11>/*),pk(@1/<20;21>/*))) with our key [fp/48'/1'/0'/3']xpub...]
    /// derived using keypath m/48'/1'/0'/3'/11/5 derives:
    /// wsh(and_v(v:pk(@0/11/5),pk(@1/21/5))).
    pub fn derive_at_keypath(
        &self,
        keypath: &[u32],
    ) -> Result<Descriptor<bitcoin::secp256k1::PublicKey>, Error> {
        let (is_change, address_index) = get_change_and_address_index(
            self.iter_pk(),
            &self.policy.keys,
            &self.is_our_key,
            keypath,
        )?;
        self.derive(is_change, address_index)
    }

    /// Returns true if the address-level keypath points to a change address.
    pub fn is_change_keypath(&self, keypath: &[u32]) -> Result<bool, Error> {
        let (is_change, _) = get_change_and_address_index(
            self.iter_pk(),
            &self.policy.keys,
            &self.is_our_key,
            keypath,
        )?;
        Ok(is_change)
    }

    /// Returns info needed to spend a Taproot UTXO at the given keypath.
    ///
    /// If the keypath points to the Taproot internal key, we return the necessary Taproot tweak to
    /// spend using the Taproot key path.
    ///
    /// If the keypath points to a key used in a tap leaf script, we return the tap leaf hash (as
    /// defined in BIP341), which is needed to in the sighash computation in the context of a
    /// Taproot leaf script.
    ///
    /// This works because all keypaths are distinct per BIP-388, and checked by `validate_keys()`,
    /// so they keypath alone is sufficient to figure out if we are using key path or script
    /// path, and if the latter, which leaf exactly.
    pub async fn taproot_spend_info(
        &self,
        hal: &mut impl crate::hal::Hal,
        xpub_cache: &mut Bip32XpubCache,
        keypath: &[u32],
    ) -> Result<TaprootSpendInfo, Error> {
        match self.derive_at_keypath(keypath)? {
            Descriptor::Tr(tr) => {
                let xpub = xpub_cache.get_xpub(hal, keypath).await?;
                let is_keypath_spend = xpub.public_key() == tr.inner.internal_key().serialize();

                if is_keypath_spend {
                    let spend_info = tr.inner.spend_info();
                    Ok(TaprootSpendInfo::KeySpend(
                        bitcoin::TapTweakHash::from_key_and_tweak(
                            spend_info.internal_key(),
                            spend_info.merkle_root(),
                        ),
                    ))
                } else {
                    let leaf_hash = tr
                        .get_leaf_hash_by_pubkey(xpub.public_key().try_into().unwrap())
                        .ok_or(Error::InvalidInput)?;
                    Ok(TaprootSpendInfo::ScriptSpend(leaf_hash))
                }
            }
            _ => Err(Error::Generic),
        }
    }

    /// Returns `Some(index of internal key)` if this is a Taproot policy and the Taproot internal
    /// key is provably unspendable, and `None` otherwise.
    ///
    /// We consider it provably unspendable if the internal xpub's public key is the NUMS point and
    /// the xpub's chain code is the sha256() of the concatenation of all the public keys (33 byte
    /// compressed) in the taptree left-to-right.
    ///
    /// See https://delvingbitcoin.org/t/unspendable-keys-in-descriptors/304/21
    ///
    /// This is not a standard yet, but it is provably unspendable in any case, so showing this info
    /// to the user can't hurt.
    fn taproot_is_unspendable_internal_key(&self) -> Result<Option<usize>, Error> {
        match &self.descriptor {
            Descriptor::Tr(tr) => {
                let (internal_key_index, _, _) = parse_wallet_policy_pk(tr.inner.internal_key())
                    .map_err(|_| Error::InvalidInput)?;
                let internal_xpub = self
                    .policy
                    .keys
                    .get(internal_key_index)
                    .ok_or(Error::InvalidInput)?
                    .xpub
                    .as_ref()
                    .ok_or(Error::InvalidInput)?;

                // See
                // https://github.com/bitcoin/bips/blob/master/bip-0341.mediawiki#constructing-and-spending-taproot-outputs:
                // > One example of such a point is H =
                // > lift_x(0x50929b74c1a04954b78b4b6035e97a5e078a5a0f28ec96d547bfee9ace803ac0) which is constructed
                // > by taking the hash of the standard uncompressed encoding of the secp256k1 base point G as X
                // > coordinate.
                const NUMS: [u8; 33] = [
                    0x02, 0x50, 0x92, 0x9b, 0x74, 0xc1, 0xa0, 0x49, 0x54, 0xb7, 0x8b, 0x4b, 0x60,
                    0x35, 0xe9, 0x7a, 0x5e, 0x07, 0x8a, 0x5a, 0x0f, 0x28, 0xec, 0x96, 0xd5, 0x47,
                    0xbf, 0xee, 0x9a, 0xce, 0x80, 0x3a, 0xc0,
                ];

                if internal_xpub.depth != [0u8; 1]
                    || internal_xpub.parent_fingerprint.as_slice() != [0u8; 4]
                    || internal_xpub.child_num != 0
                    || internal_xpub.public_key.as_slice() != NUMS
                {
                    return Ok(None);
                }

                let chain_code: [u8; 32] = {
                    let mut hasher = Sha256::new();
                    for pk in tr
                        .inner
                        .leaves()
                        .flat_map(|leaf| leaf.miniscript().iter_pk())
                    {
                        let (key_index, _, _) =
                            parse_wallet_policy_pk(&pk).map_err(|_| Error::InvalidInput)?;
                        let key_info =
                            self.policy.keys.get(key_index).ok_or(Error::InvalidInput)?;
                        hasher.update(
                            &key_info
                                .xpub
                                .as_ref()
                                .ok_or(Error::InvalidInput)?
                                .public_key,
                        );
                    }
                    hasher.finalize().into()
                };
                if chain_code != internal_xpub.chain_code.as_slice() {
                    return Ok(None);
                }
                Ok(Some(internal_key_index))
            }
            _ => Ok(None),
        }
    }
}

/// Parses a policy as specified by 'Wallet policies': https://github.com/bitcoin/bips/pull/1389.
/// `wsh(<miniscript expression>)` and `tr(KEY)` and `tr(KEY,TREE)` descriptors are supported.
/// Example: `wsh(pk(@0/**))`.
///
/// The parsed output keeps the key strings as is (e.g. "@0/**"). They will be processed and
/// replaced with actual pubkeys in a later step.
pub async fn parse<'a>(
    hal: &mut impl crate::hal::Hal,
    policy: &'a Policy,
    coin: BtcCoin,
) -> Result<ParsedPolicy<'a>, Error> {
    check_enabled(coin)?;
    if policy.keys.len() > MAX_KEYS {
        return Err(Error::InvalidInput);
    }

    let desc = policy.policy.as_str();
    let our_root_fingerprint = crate::keystore::root_fingerprint()?;

    let mut is_our_key_result = Vec::with_capacity(policy.keys.len());
    for key in policy.keys.iter() {
        is_our_key_result.push(is_our_key(hal, key, &our_root_fingerprint).await?);
    }

    let parsed = match desc.as_bytes() {
        // Match wsh(...).
        [b'w', b's', b'h', b'(', .., b')'] => {
            // `Miniscript::from_str` includes the equivalent of `miniscript_expr.sanity_check()`.
            // We call it anyway below in case the miniscript library extends/changes the main
            // sanity_check function.
            let miniscript_expr: miniscript::Miniscript<String, miniscript::Segwitv0> =
                miniscript::Miniscript::from_str(&desc[4..desc.len() - 1])
                    .or(Err(Error::InvalidInput))?;
            validate_miniscript(&miniscript_expr)?;
            miniscript_expr
                .sanity_check()
                .map_err(|_| Error::InvalidInput)?;
            ParsedPolicy {
                policy,
                is_our_key: is_our_key_result.clone(),
                descriptor: Descriptor::Wsh(Wsh { miniscript_expr }),
            }
        }
        // Match tr(...).
        [b't', b'r', b'(', .., b')'] => {
            // Taproot parsing does not apply all Miniscript sanity checks. Validate every leaf
            // and check the descriptor explicitly.
            let tr = miniscript::descriptor::Tr::from_str(desc).map_err(|_| Error::InvalidInput)?;
            for leaf in tr.leaves() {
                validate_miniscript(leaf.miniscript())?;
            }
            tr.sanity_check().map_err(|_| Error::InvalidInput)?;

            ParsedPolicy {
                policy,
                is_our_key: is_our_key_result,
                descriptor: Descriptor::Tr(Tr { inner: tr }),
            }
        }
        _ => return Err(Error::InvalidInput),
    };
    parsed.validate()?;
    Ok(parsed)
}

/// Confirmation mode.
pub enum Mode {
    /// Confirm coin, number of keys and account name and optionally the advanced details.
    Basic,
    /// Confirm coin, number of keys, account name, the policy string, and the key origin infos.
    Advanced,
}

/// Creates a hash of this policy config, useful for registration and identification.
/// Returns an error if any key is missing its xpub or the xpub cannot be serialized.
pub fn get_hash(coin: BtcCoin, policy: &Policy) -> Result<[u8; 32], ()> {
    let mut hasher = Sha256::new();
    {
        // 1. Type of registration: policy.
        // It is chosen to never conflict with multisig hashes which start with the coin (0x00-0x03).
        hasher.update([0xff]);
    }
    {
        // 2. coin
        let byte: u8 = match coin {
            BtcCoin::Btc => 0x00,
            BtcCoin::Tbtc => 0x01,
            BtcCoin::Ltc => 0x02,
            BtcCoin::Tltc => 0x03,
            BtcCoin::Rbtc => 0x04,
        };
        hasher.update(byte.to_le_bytes());
    }
    {
        // 3. policy
        let len: u32 = policy.policy.len() as _;
        hasher.update(len.to_le_bytes());
        hasher.update(policy.policy.as_bytes());
    }
    {
        // 4. keys
        let num: u32 = policy.keys.len() as _;
        hasher.update(num.to_le_bytes());
        for key in policy.keys.iter() {
            let xpub = key.xpub.as_ref().ok_or(())?;
            hasher.update(&bip32::Xpub::from(xpub).serialize(None)?);
        }
    }
    Ok(hasher.finalize().into())
}

/// Get the name of a registered policy account. The policy itself is not validated.
///
/// Returns the name of the registered policy account if it exists or None otherwise, or an error
/// if any key is missing its xpub or the xpub cannot be serialized.
pub fn get_name(
    hal: &mut impl crate::hal::Hal,
    coin: BtcCoin,
    policy: &Policy,
) -> Result<Option<String>, ()> {
    let hash = get_hash(coin, policy)?;
    Ok(hal.memory().multisig_get_by_hash(&hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::bip32::parse_xpub;
    use crate::keystore::testing::{mock_unlocked, mock_unlocked_using_mnemonic};
    use bitcoin::hashes::Hash as _;
    use hex_lit::hex;

    const SOME_XPUB_1: &str = "tpubDFj9SBQssRHA5EB1ox58mcgF9sB61br9RGz6UrBukcNKmFe4fPgskZ4wigxQ1jSUzLdjnvvDHL8Z6L3ey5Ev5FNNqrDrePxwXsNHiLZhBTc";
    const SOME_XPUB_2: &str = "tpubDCmDXtvJLH9yHLNLnGVRoXBvvacvWskjV4hq4WAmGXcRbfa5uaiybZ7kjGRAFbLaoiw1LcwV56H88avibGh7GC7nqqz2Jcs1dWu33cRKYm4";

    const KEYPATH_ACCOUNT: &[u32] = &[48 + HARDENED, 1 + HARDENED, 0 + HARDENED, 3 + HARDENED];

    // Creates a policy key without fingerprint/keypath from an xpub string.
    fn make_key(xpub: &str) -> pb::KeyOriginInfo {
        pb::KeyOriginInfo {
            root_fingerprint: vec![],
            keypath: vec![],
            xpub: Some(parse_xpub(xpub).unwrap()),
        }
    }

    // Creates a policy for one of our own keys at keypath.
    async fn make_our_key(keypath: &[u32]) -> pb::KeyOriginInfo {
        let our_xpub = crate::keystore::get_xpub(
            &mut crate::hal::testing::TestingHal::new(),
            keypath,
            crate::keystore::Compute::Once,
        )
        .await
        .unwrap();
        pb::KeyOriginInfo {
            root_fingerprint: crate::keystore::root_fingerprint().unwrap(),
            keypath: keypath.to_vec(),
            xpub: Some(our_xpub.into()),
        }
    }

    fn make_policy(policy: &str, keys: &[pb::KeyOriginInfo]) -> Policy {
        Policy {
            policy: policy.into(),
            keys: keys.to_vec(),
        }
    }

    #[async_test::test]
    async fn test_parse_keypath_depth() {
        mock_unlocked();
        let keypath = vec![u32::MAX; 15];
        let key = make_our_key(&keypath).await;
        let mut address_keypath = keypath;
        address_keypath.extend([0, 0]);
        for policy_str in ["wsh(pk(@0/**))", "tr(@0/**)"] {
            let policy = make_policy(policy_str, core::slice::from_ref(&key));
            let mut hal = crate::hal::testing::TestingHal::new();
            let parsed = parse(&mut hal, &policy, BtcCoin::Tbtc).await.unwrap();
            parsed
                .confirm(
                    &mut hal,
                    "Register",
                    super::super::params::get(BtcCoin::Tbtc),
                    "Test",
                    Mode::Advanced,
                )
                .await
                .unwrap();
            parsed.derive_at_keypath(&address_keypath).unwrap();
        }

        for depth in [16, 255] {
            let mut invalid_key = key.clone();
            invalid_key.keypath.resize(depth, HARDENED);
            let policy = make_policy("wsh(pk(@0/**))", &[invalid_key]);
            let mut hal = crate::hal::testing::TestingHal::new();
            assert!(matches!(
                parse(&mut hal, &policy, BtcCoin::Tbtc).await,
                Err(Error::InvalidInput),
            ));
            assert_eq!(hal.securechip.get_event_counter(), 0);
            assert!(hal.ui.screens.is_empty());
        }
    }

    #[test]
    fn test_parse_wallet_policy_pk() {
        assert_eq!(parse_wallet_policy_pk("@0/**"), Ok((0, 0, 1)));
        assert_eq!(parse_wallet_policy_pk("@1/**"), Ok((1, 0, 1)));
        assert_eq!(parse_wallet_policy_pk("@100/**"), Ok((100, 0, 1)));

        assert_eq!(parse_wallet_policy_pk("@0/<0;1>/*"), Ok((0, 0, 1)));
        assert_eq!(parse_wallet_policy_pk("@0/<1;2>/*"), Ok((0, 1, 2)));
        assert_eq!(parse_wallet_policy_pk("@0/<100;101>/*"), Ok((0, 100, 101)));
        assert_eq!(
            parse_wallet_policy_pk("@50/<100;101>/*"),
            Ok((50, 100, 101))
        );
        assert_eq!(
            parse_wallet_policy_pk("@0/<0;2147483647>/*"),
            Ok((0, 0, HARDENED - 1))
        );

        for invalid in [
            "", "+0", "+1", "+01", "00", "01", "-1", " 1", "1 ", "１", "a",
        ] {
            assert!(parse_wallet_policy_pk(&format!("@{invalid}/**")).is_err());
            assert!(parse_wallet_policy_pk(&format!("@0/<{invalid};2>/*")).is_err());
            assert!(parse_wallet_policy_pk(&format!("@0/<2;{invalid}>/*")).is_err());
        }

        assert!(parse_wallet_policy_pk("@00/**").is_err());
        assert!(parse_wallet_policy_pk("@01/**").is_err());
        assert!(parse_wallet_policy_pk("@0").is_err());
        assert!(parse_wallet_policy_pk("@0/").is_err());
        assert!(parse_wallet_policy_pk("@0/*").is_err());
        assert!(parse_wallet_policy_pk("0/**").is_err());
        assert!(parse_wallet_policy_pk("@-1/**").is_err());
        assert!(parse_wallet_policy_pk("@0/<0;1>/*/*").is_err());
        assert!(parse_wallet_policy_pk("@0/<0;1>").is_err());
        assert!(parse_wallet_policy_pk("@0/<0;1>/").is_err());
        assert!(parse_wallet_policy_pk("@0/<100;100>/*").is_err());
        // 2147483648 = HARDENED offset.
        assert!(parse_wallet_policy_pk("@0/<100;2147483648>/*").is_err());
        assert!(parse_wallet_policy_pk("@0/<2147483648;100>/*").is_err());
    }

    // Tests that iter_pk() iterates the pubkeys from left to right as they appear in the
    // descriptor.
    #[async_test::test]
    async fn test_iter_pk_left_to_right() {
        mock_unlocked();
        struct Test {
            policy: &'static str,
            expected_pks: &'static [&'static str],
        }
        let tests = &[
            Test {
                policy: "wsh(andor(pk(@0/**),or_d(pk(@1/**),older(12960)),pk(@2/**)))",
                expected_pks: &["@0/**", "@1/**", "@2/**"],
            },
            Test {
                policy: "tr(@0/<0;1>/*,{and_v(v:multi_a(1,@1/<2;3>/*,@2/<2;3>/*),older(2)),multi_a(2,@1/<0;1>/*,@2/<0;1>/*)})",
                expected_pks: &[
                    "@0/<0;1>/*",
                    "@1/<2;3>/*",
                    "@2/<2;3>/*",
                    "@1/<0;1>/*",
                    "@2/<0;1>/*",
                ],
            },
        ];
        for test in tests {
            let policy = make_policy(
                test.policy,
                &[
                    make_key(SOME_XPUB_1),
                    make_key(SOME_XPUB_2),
                    make_our_key(KEYPATH_ACCOUNT).await,
                ],
            );
            let pks: Vec<String> = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &policy,
                BtcCoin::Tbtc,
            )
            .await
            .unwrap()
            .iter_pk()
            .collect();
            assert_eq!(pks.as_slice(), test.expected_pks);
        }
    }

    #[test]
    fn test_validate_miniscript_depth() {
        let miniscript: miniscript::Miniscript<String, miniscript::Segwitv0> =
            miniscript::Miniscript::from_str(&format!(
                "{}:pk(A)",
                "n".repeat(MAX_MINISCRIPT_ENCODE_DEPTH - 2)
            ))
            .unwrap();
        assert_eq!(miniscript.ext.tree_height + 1, MAX_MINISCRIPT_ENCODE_DEPTH);
        assert_eq!(validate_miniscript(&miniscript), Ok(()));

        let miniscript: miniscript::Miniscript<String, miniscript::Segwitv0> =
            miniscript::Miniscript::from_str(&format!(
                "{}:pk(A)",
                "n".repeat(MAX_MINISCRIPT_ENCODE_DEPTH - 1)
            ))
            .unwrap();
        assert_eq!(
            miniscript.ext.tree_height + 1,
            MAX_MINISCRIPT_ENCODE_DEPTH + 1
        );
        assert_eq!(validate_miniscript(&miniscript), Err(Error::InvalidInput));
    }

    #[async_test::test]
    async fn test_parse_rejects_deep_miniscript() {
        mock_unlocked();
        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let accepted_leaf = format!("{}:pk(@1/**)", "n".repeat(MAX_MINISCRIPT_ENCODE_DEPTH - 2));
        let rejected_leaf = format!("{}:pk(@1/**)", "n".repeat(MAX_MINISCRIPT_ENCODE_DEPTH - 1));

        for (descriptor, keys) in [
            (
                format!("wsh({})", accepted_leaf.replace("@1", "@0")),
                vec![our_key.clone()],
            ),
            (
                format!("tr(@0/**,{accepted_leaf})"),
                vec![our_key.clone(), make_key(SOME_XPUB_1)],
            ),
        ] {
            let policy = make_policy(&descriptor, &keys);
            assert!(
                parse(&mut crate::hal::testing::TestingHal::new(), &policy, coin)
                    .await
                    .is_ok()
            );
        }

        for (descriptor, keys) in [
            (
                format!("wsh({})", rejected_leaf.replace("@1", "@0")),
                vec![our_key.clone()],
            ),
            (
                format!("tr(@0/**,{rejected_leaf})"),
                vec![our_key.clone(), make_key(SOME_XPUB_1)],
            ),
        ] {
            let policy = make_policy(&descriptor, &keys);
            assert!(
                parse(&mut crate::hal::testing::TestingHal::new(), &policy, coin)
                    .await
                    .is_err()
            );
        }

        let deep_policy = format!("wsh({}{}:pk(@0/**))", "n".repeat(155), "tv".repeat(45));
        let deep_miniscript: miniscript::Miniscript<String, miniscript::Segwitv0> =
            miniscript::Miniscript::from_str(&deep_policy[4..deep_policy.len() - 1]).unwrap();
        assert!(deep_miniscript.sanity_check().is_ok());
        assert_eq!(
            validate_miniscript(&deep_miniscript),
            Err(Error::InvalidInput)
        );
        let policy = make_policy(&deep_policy, &[our_key]);
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &policy, coin)
                .await
                .is_err()
        );
    }

    #[async_test::test]
    async fn test_parse_timelocks() {
        mock_unlocked();
        let keys = [make_our_key(KEYPATH_ACCOUNT).await];
        let mut hal = crate::hal::testing::TestingHal::new();
        for (fragment, expected) in [
            ("older(1)", Ok(())),
            ("older(65535)", Ok(())),
            ("older(4194305)", Ok(())),
            ("older(4259839)", Ok(())),
            ("after(65536)", Ok(())),
            ("older(0)", Err(Error::InvalidInput)),
            ("older(65536)", Err(Error::InvalidInput)),
            ("older(65537)", Err(Error::InvalidInput)),
            ("older(4194304)", Err(Error::InvalidInput)),
            ("older(12582913)", Err(Error::InvalidInput)),
        ] {
            let leaf = format!("and_v(v:pk(@0/<2;3>/*),{fragment})");
            for descriptor in [
                format!("wsh({leaf})"),
                format!("tr(@0/**,{{pk(@0/<4;5>/*),{leaf}}})"),
            ] {
                let policy = make_policy(&descriptor, &keys);
                assert_eq!(
                    parse(&mut hal, &policy, BtcCoin::Tbtc).await.map(|_| ()),
                    expected,
                    "{descriptor}"
                );
            }
        }
    }

    #[async_test::test]
    async fn test_parse_rejects_hash_fragments() {
        mock_unlocked();
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        for (fragment, hash_len) in [
            ("sha256", 32),
            ("hash256", 32),
            ("hash160", 20),
            ("ripemd160", 20),
        ] {
            let leaf = format!(
                "and_v(v:pk(@0/<2;3>/*),{fragment}({}))",
                "42".repeat(hash_len)
            );
            // The library accepts these fragments in both script contexts; firmware does not.
            assert!(
                miniscript::Miniscript::<String, miniscript::Segwitv0>::from_str(&leaf).is_ok()
            );
            assert!(miniscript::Miniscript::<String, miniscript::Tap>::from_str(&leaf).is_ok());
            for descriptor in [
                format!("wsh({leaf})"),
                format!("tr(@0/**,{leaf})"),
                format!("tr(@0/**,{{pk(@0/<4;5>/*),{leaf}}})"),
            ] {
                let policy = make_policy(&descriptor, core::slice::from_ref(&our_key));
                assert_eq!(
                    parse(
                        &mut crate::hal::testing::TestingHal::new(),
                        &policy,
                        BtcCoin::Tbtc,
                    )
                    .await
                    .unwrap_err(),
                    Error::InvalidInput,
                );
            }
        }
    }

    #[async_test::test]
    async fn test_parse_rejects_raw_pkh() {
        mock_unlocked();
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let raw_pkh = format!("c:expr_raw_pkh({})", "11".repeat(20));
        for descriptor in [
            format!("tr(@0/**,{raw_pkh})"),
            format!("tr(@0/**,and_v(v:pk(@0/<2;3>/*),{raw_pkh}))"),
            format!("tr(@0/**,{{pk(@0/<2;3>/*),{raw_pkh}}})"),
        ] {
            let policy = make_policy(&descriptor, core::slice::from_ref(&our_key));
            assert_eq!(
                parse(
                    &mut crate::hal::testing::TestingHal::new(),
                    &policy,
                    BtcCoin::Tbtc,
                )
                .await
                .unwrap_err(),
                Error::InvalidInput,
            );
        }
    }

    #[test]
    fn test_wallet_policy_pk_translator_rejects_hashes() {
        use miniscript::Translator;

        let mut translator = WalletPolicyPkTranslator {
            keys: &[],
            is_change: false,
            address_index: 0,
        };
        let hash = String::new();
        assert_eq!(translator.sha256(&hash), Err(Error::InvalidInput));
        assert_eq!(translator.hash256(&hash), Err(Error::InvalidInput));
        assert_eq!(translator.hash160(&hash), Err(Error::InvalidInput));
        assert_eq!(translator.ripemd160(&hash), Err(Error::InvalidInput));
    }

    #[async_test::test]
    async fn test_parse_wsh_miniscript() {
        let coin = BtcCoin::Tbtc;
        let mut mock_hal = crate::hal::testing::TestingHal::new();
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        // Parse a valid example and check that the keys are collected as is as strings.
        let policy = make_policy("wsh(pk(@0/**))", core::slice::from_ref(&our_key));
        match &parse(&mut mock_hal, &policy, coin)
            .await
            .unwrap()
            .descriptor
        {
            Descriptor::Wsh(Wsh {
                miniscript_expr, ..
            }) => {
                assert_eq!(
                    miniscript_expr.iter_pk().collect::<Vec<String>>(),
                    vec!["@0/**"]
                );
            }
            _ => panic!("expected wsh"),
        }

        // Parse another valid example and check that the keys are collected as is as strings.
        let policy = make_policy(
            "wsh(or_b(pk(@0/**),s:pk(@1/**)))",
            &[our_key.clone(), make_key(SOME_XPUB_1)],
        );
        match &parse(&mut mock_hal, &policy, coin)
            .await
            .unwrap()
            .descriptor
        {
            Descriptor::Wsh(Wsh {
                miniscript_expr, ..
            }) => {
                assert_eq!(
                    miniscript_expr.iter_pk().collect::<Vec<String>>(),
                    vec!["@0/**", "@1/**"]
                );
            }
            _ => panic!("expected wsh"),
        }

        // Unknown top-level fragment.
        assert_eq!(
            parse(
                &mut mock_hal,
                &make_policy("unknown(pk(@0/**))", core::slice::from_ref(&our_key)),
                coin
            )
            .await
            .unwrap_err(),
            Error::InvalidInput,
        );

        // Unknown script fragment.
        assert_eq!(
            parse(
                &mut mock_hal,
                &make_policy("wsh(unknown(@0/**))", core::slice::from_ref(&our_key)),
                coin
            )
            .await
            .unwrap_err(),
            Error::InvalidInput,
        );

        // Miniscript type-check fails (should be `or_b(pk(@0/**),s:pk(@1/**))`).
        assert_eq!(
            parse(
                &mut mock_hal,
                &make_policy(
                    "wsh(or_b(pk(@0/**),pk(@1/**)))",
                    &[our_key.clone(), make_key(SOME_XPUB_1)]
                ),
                coin
            )
            .await
            .unwrap_err(),
            Error::InvalidInput,
        );
    }

    #[async_test::test]
    async fn test_parse() {
        mock_unlocked();

        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let coin = BtcCoin::Tbtc;

        // All good.
        assert!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@0/**))", core::slice::from_ref(&our_key)),
                coin
            )
            .await
            .is_ok()
        );

        // All good, all keys are used across internal key & leaf scripts.
        assert!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(
                    "tr(@0/**,{pk(@1/**),pk(@2/**)})",
                    &[
                        our_key.clone(),
                        make_key(SOME_XPUB_1),
                        make_key(SOME_XPUB_2)
                    ],
                ),
                coin
            )
            .await
            .is_ok()
        );

        // Unsupported coins
        for coin in [BtcCoin::Ltc, BtcCoin::Tltc] {
            assert!(matches!(
                parse(
                    &mut crate::hal::testing::TestingHal::new(),
                    &make_policy("wsh(pk(@0/**))", core::slice::from_ref(&our_key)),
                    coin
                )
                .await,
                Err(Error::InvalidInput)
            ));
        }

        // Too many keys.
        let mut many_keys = Vec::new();
        for i in 0..=20 {
            many_keys.push(
                make_our_key(&[48 + HARDENED, 1 + HARDENED, i + HARDENED, 3 + HARDENED]).await,
            );
        }
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@0/**))", &many_keys),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Our key is not present - fingerprint missing.
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@0/**))", &[make_key(SOME_XPUB_1)]),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Our key is not present - fingerprint and keypath exist but xpub does not match.
        let mut wrong_key = our_key.clone();
        wrong_key.xpub = Some(parse_xpub(SOME_XPUB_1).unwrap());
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@0/**))", &[wrong_key]),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Contains duplicate keys.
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(
                    "wsh(multi(2,@0/**,@1/**,@2/**))",
                    &[
                        make_key(SOME_XPUB_1),
                        our_key.clone(),
                        make_key(SOME_XPUB_1)
                    ]
                ),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        let mut alias = make_key(SOME_XPUB_1);
        alias.xpub.as_mut().unwrap().parent_fingerprint[0] ^= 1;
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(
                    "wsh(multi(2,@0/**,@1/**,@2/**))",
                    &[make_key(SOME_XPUB_1), our_key.clone(), alias]
                ),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Contains a key with missing xpub.
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(
                    "wsh(multi(2,@0/**,@1/**))",
                    &[
                        our_key.clone(),
                        pb::KeyOriginInfo {
                            root_fingerprint: vec![],
                            keypath: vec![],
                            xpub: None // missing
                        }
                    ]
                ),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Not all keys are used.
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@0/**))", &[our_key.clone(), make_key(SOME_XPUB_1)]),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));

        // Referenced key does not exist
        assert!(matches!(
            parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy("wsh(pk(@1/**))", core::slice::from_ref(&our_key)),
                coin
            )
            .await,
            Err(Error::InvalidInput)
        ));
    }

    #[async_test::test]
    async fn test_parse_check_dups_in_policy_wsh() {
        mock_unlocked();

        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;

        // Ok, one key.
        let pol = make_policy("wsh(pk(@0/**))", core::slice::from_ref(&our_key));
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Ok, two keys.
        let pol = make_policy(
            "wsh(or_b(pk(@0/**),s:pk(@1/**)))",
            &[our_key.clone(), make_key(SOME_XPUB_1)],
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Ok, one key with different derivations
        let pol = make_policy(
            "wsh(or_b(pk(@0/<0;1>/*),s:pk(@0/<2;3>/*)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Duplicate path, one time in change, one time in receive. While the keys technically are
        // never duplicate in the final miniscript with the pubkeys inserted, we still prohibit it,
        // as it does not look like there would be a sane use case for this and would likely be an
        // accident.
        let pol = make_policy(
            "wsh(or_b(pk(@0/<0;1>/*),s:pk(@0/<1;2>/*)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside policy.
        let pol = make_policy(
            "wsh(or_b(pk(@0/**),s:pk(@0/**)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside policy (same change and receive).
        let pol = make_policy("wsh(pk(@0/<0;0>/*))", core::slice::from_ref(&our_key));
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside policy, using different notations for the same thing.
        let pol = make_policy(
            "wsh(or_b(pk(@0/**),s:pk(@0/<0;1>/*)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside policy, using same receive but different change.
        let pol = make_policy(
            "wsh(or_b(pk(@0/<0;1>/*),s:pk(@0/<0;2>/*)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside policy, using same change but different receive.
        let pol = make_policy(
            "wsh(or_b(pk(@0/<0;1>/*),s:pk(@0/<2;1>/*)))",
            core::slice::from_ref(&our_key),
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );
    }

    #[async_test::test]
    async fn test_confirm_rejects_oversized_key() {
        mock_unlocked();

        let coin = BtcCoin::Tbtc;
        let params = super::super::params::get(coin);
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;

        for (last_path_element, expected_len, expected_ok) in [
            (HARDENED, confirm::MAX_CONFIRM_BODY_SIZE, true),
            (HARDENED + 10, confirm::MAX_CONFIRM_BODY_SIZE + 1, false),
        ] {
            let mut external_key = make_key(SOME_XPUB_1);
            external_key.root_fingerprint = vec![0x12, 0x34, 0x56, 0x78];
            external_key.keypath = vec![u32::MAX; 43];
            external_key.keypath.push(last_path_element);
            let key_str = format!(
                "[{}/{}]{}",
                hex::encode(&external_key.root_fingerprint),
                util::bip32::to_string_no_prefix(&external_key.keypath),
                bip32::Xpub::from(external_key.xpub.as_ref().unwrap())
                    .serialize_str(bip32::XPubType::Tpub)
                    .unwrap(),
            );
            assert_eq!(key_str.len(), expected_len);
            let policy = make_policy(
                "wsh(or_b(pk(@0/**),s:pk(@1/**)))",
                &[external_key, our_key.clone()],
            );
            let mut hal = crate::hal::testing::TestingHal::new();
            let parsed = parse(&mut hal, &policy, coin).await.unwrap();

            let result = parsed
                .confirm(&mut hal, "Register", params, "Test", Mode::Advanced)
                .await;
            assert_eq!(result.is_ok(), expected_ok);
            assert_eq!(hal.ui.screens.len(), if expected_ok { 5 } else { 3 });
        }
    }

    #[async_test::test]
    async fn test_parse_check_dups_in_policy_tr() {
        mock_unlocked();

        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;

        // Ok, only internal key.
        let pol = make_policy("tr(@0/**)", core::slice::from_ref(&our_key));
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Ok, one leaf with one key.
        let pol = make_policy(
            "tr(@0/**,pk(@1/**))",
            &[our_key.clone(), make_key(SOME_XPUB_1)],
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Ok, one leaf with two keys.
        let pol = make_policy(
            "tr(@0/**,or_b(pk(@1/**),s:pk(@2/**)))",
            &[
                our_key.clone(),
                make_key(SOME_XPUB_1),
                make_key(SOME_XPUB_2),
            ],
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_ok()
        );

        // Duplicate keys across internal key and multiple leafs. Technically okay, but prohibited
        // by BIP-388.
        let pol = make_policy("tr(@0/**,pk(@0/**))", core::slice::from_ref(&our_key));
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key in one leaf script.
        let pol = make_policy(
            "tr(@0/**,or_b(pk(@1/**),s:pk(@1/**)))",
            &[our_key.clone(), make_key(SOME_XPUB_1)],
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );

        // Duplicate key inside one leaf script, using same receive but different change.
        let pol = make_policy(
            "tr(@0/**,or_b(pk(@1/<0;1>/*),s:pk(@1/<0;2>/*)))",
            &[our_key.clone(), make_key(SOME_XPUB_1)],
        );
        assert!(
            parse(&mut crate::hal::testing::TestingHal::new(), &pol, coin)
                .await
                .is_err()
        );
    }

    #[async_test::test]
    async fn test_get_change_and_address_index() {
        mock_unlocked();
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let some_key = make_key(SOME_XPUB_1);

        assert_eq!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    10,
                    0,
                ],
            ),
            Ok((false, 0))
        );

        assert_eq!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@0/<20;21>/*"].iter(),
                core::slice::from_ref(&our_key),
                &[true],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    20,
                    0,
                ],
            ),
            Ok((false, 0))
        );

        assert_eq!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    11,
                    5,
                ],
            ),
            Ok((true, 5))
        );

        // Account keypath does not match.
        assert!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    0 + HARDENED,
                    11,
                    5,
                ],
            )
            .is_err()
        );

        // Keypath change/receive element does not match.
        assert!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    30,
                    5,
                ],
            )
            .is_err()
        );

        // Keypath too long
        assert!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[
                    48 + HARDENED,
                    1 + HARDENED,
                    0 + HARDENED,
                    3 + HARDENED,
                    10,
                    5,
                    0,
                ],
            )
            .is_err()
        );

        // Keypath too short
        assert!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[our_key.clone(), some_key.clone()],
                &[true, false],
                &[48 + HARDENED, 1 + HARDENED, 0 + HARDENED, 3 + HARDENED, 10,],
            )
            .is_err()
        );

        // Keypath is valid but uses a key in the policy that is not ours.
        assert!(
            get_change_and_address_index(
                ["@0/<10;11>/*", "@1/<20;21>/*"].iter(),
                &[
                    our_key.clone(),
                    pb::KeyOriginInfo {
                        root_fingerprint: b"aaaa".to_vec(),
                        keypath: vec![99 + HARDENED],
                        xpub: Some(parse_xpub(SOME_XPUB_1).unwrap()),
                    }
                ],
                &[true, false],
                &[99 + HARDENED, 20, 0],
            )
            .is_err()
        );
    }

    #[async_test::test]
    async fn test_wsh_witness_script() {
        mock_unlocked_using_mnemonic(
            "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
            "",
        );

        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let our_xpub = bip32::Xpub::from(our_key.xpub.as_ref().unwrap());

        let some_key = make_key(SOME_XPUB_1);
        let some_xpub = bip32::Xpub::from(some_key.xpub.as_ref().unwrap());
        let address_index = 5;
        let coin = BtcCoin::Tbtc;

        async fn witness_script(
            pol: &str,
            keys: &[pb::KeyOriginInfo],
            is_change: bool,
            address_index: u32,
            coin: BtcCoin,
        ) -> String {
            let derived = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(pol, keys),
                coin,
            )
            .await
            .unwrap()
            .derive(is_change, address_index)
            .unwrap();
            match derived {
                Descriptor::Wsh(wsh) => hex::encode(wsh.witness_script()),
                _ => panic!("expected wsh"),
            }
        }
        async fn witness_script_at_keypath(
            pol: &str,
            keys: &[pb::KeyOriginInfo],
            keypath: &[u32],
            coin: BtcCoin,
        ) -> String {
            let derived = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(pol, keys),
                coin,
            )
            .await
            .unwrap()
            .derive_at_keypath(keypath)
            .unwrap();
            match derived {
                Descriptor::Wsh(wsh) => hex::encode(wsh.witness_script()),
                _ => panic!("expected wsh"),
            }
        }

        // pk(key) => <key> OP_CHECKSIG
        let result = witness_script(
            "wsh(pk(@0/**))",
            core::slice::from_ref(&our_key),
            false,
            address_index,
            coin,
        )
        .await;
        let expected_derived_pubkey =
            "039d626054b8fd7e8371ee7341549846cc7703b5530d6b7ddc08dc8a3b78455924";
        assert_eq!(
            hex::encode(our_xpub.derive(&[0, address_index]).unwrap().public_key()).as_str(),
            expected_derived_pubkey
        );
        assert_eq!(result, format!("21{}ac", expected_derived_pubkey));

        // multi(2,key1,key2) => OP_1 <key1> <key2> OP_2 CHECKMULTISIGVERIFY OP_1 = 0x51, OP_2 =
        // 0x52 Use <10;11> and <20;21> for receive/change instead of the usual <0;1> to test these
        // derivations.
        {
            // 1. Test the receive path
            let result = witness_script(
                "wsh(multi(1,@0/<10;11>/*,@1/<20;21>/*))",
                &[our_key.clone(), some_key.clone()],
                false,
                address_index,
                coin,
            )
            .await;
            let expected_derived_pubkey1 =
                "0290ad738002018d6e9551603f1913983bd52145e3a026b79b133b9d36bacc7f25";
            let expected_derived_pubkey2 =
                "02d56a3aeb73509ddaea764d2af3094092a80ab5d282ac35c7c42a03c397302a1b";
            assert_eq!(
                hex::encode(our_xpub.derive(&[10, address_index]).unwrap().public_key()).as_str(),
                expected_derived_pubkey1
            );
            assert_eq!(
                hex::encode(some_xpub.derive(&[20, address_index]).unwrap().public_key()).as_str(),
                expected_derived_pubkey2
            );
            let expected_witness_script = format!(
                "5121{}21{}52ae",
                expected_derived_pubkey1, expected_derived_pubkey2
            );
            assert_eq!(result, expected_witness_script);

            // Test the same using a full keypath.
            assert_eq!(
                witness_script_at_keypath(
                    "wsh(multi(1,@0/<10;11>/*,@1/<20;21>/*))",
                    &[our_key.clone(), some_key.clone()],
                    &[
                        48 + HARDENED,
                        1 + HARDENED,
                        0 + HARDENED,
                        3 + HARDENED,
                        10,
                        address_index,
                    ],
                    coin,
                )
                .await,
                expected_witness_script,
            );
        }
        {
            // 2. Test the change path
            let result = witness_script(
                "wsh(multi(1,@0/<10;11>/*,@1/<20;21>/*))",
                &[our_key.clone(), some_key.clone()],
                true,
                address_index,
                coin,
            )
            .await;
            let expected_derived_pubkey1 =
                "038294e6b0f046e869c3211b8c937ccb19ab0913e3170b7ec32d07d241d97d0e07";
            let expected_derived_pubkey2 =
                "029684141cf8eb01224cbe0470cca0ad4dae482c70d8e5c1601686f9b2b69f3d0f";
            assert_eq!(
                hex::encode(our_xpub.derive(&[11, address_index]).unwrap().public_key()).as_str(),
                expected_derived_pubkey1
            );
            assert_eq!(
                hex::encode(some_xpub.derive(&[21, address_index]).unwrap().public_key()).as_str(),
                expected_derived_pubkey2
            );
            let expected_witness_script = format!(
                "5121{}21{}52ae",
                expected_derived_pubkey1, expected_derived_pubkey2
            );
            assert_eq!(result, expected_witness_script);

            // Test the same using a full keypath.
            assert_eq!(
                witness_script_at_keypath(
                    "wsh(multi(1,@0/<10;11>/*,@1/<20;21>/*))",
                    &[our_key.clone(), some_key.clone()],
                    &[
                        48 + HARDENED,
                        1 + HARDENED,
                        0 + HARDENED,
                        3 + HARDENED,
                        11,
                        address_index,
                    ],
                    coin,
                )
                .await,
                expected_witness_script,
            );
        }
    }

    // Test BIP-86 first test vector:
    // https://github.com/bitcoin/bips/blob/85cda4e225b4d5fd7aff403f69d827f23f6afbbc/bip-0086.mediawiki#test-vectors
    #[async_test::test]
    async fn test_tr_bip86() {
        mock_unlocked_using_mnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            "",
        );
        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(&[86 + HARDENED, HARDENED, HARDENED]).await;

        let (is_change, address_index) = (false, 0);
        let derived = parse(
            &mut crate::hal::testing::TestingHal::new(),
            &make_policy("tr(@0/**)", core::slice::from_ref(&our_key)),
            coin,
        )
        .await
        .unwrap()
        .derive(is_change, address_index)
        .unwrap();
        match derived {
            Descriptor::Tr(tr) => {
                assert_eq!(
                    hex::encode(tr.output_key()),
                    "a60869f0dbcf1dc659c9cecbaf8050135ea9e8cdc487053f1dc6880949dc684c"
                );
            }
            _ => panic!("expected tr"),
        }
    }

    #[async_test::test]
    async fn test_tr_output_key() {
        mock_unlocked_using_mnemonic(
            "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
            "",
        );

        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;

        async fn output_key(
            pol: &str,
            keys: &[pb::KeyOriginInfo],
            is_change: bool,
            address_index: u32,
            coin: BtcCoin,
        ) -> String {
            let derived = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(pol, keys),
                coin,
            )
            .await
            .unwrap()
            .derive(is_change, address_index)
            .unwrap();
            match derived {
                Descriptor::Tr(tr) => hex::encode(tr.output_key()),
                _ => panic!("expected tr"),
            }
        }
        async fn output_key_at_keypath(
            pol: &str,
            keys: &[pb::KeyOriginInfo],
            keypath: &[u32],
            coin: BtcCoin,
        ) -> String {
            let derived = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &make_policy(pol, keys),
                coin,
            )
            .await
            .unwrap()
            .derive_at_keypath(keypath)
            .unwrap();
            match derived {
                Descriptor::Tr(tr) => hex::encode(tr.output_key()),
                _ => panic!("expected tr"),
            }
        }

        // Test receive path and change path using relative and full keypaths.
        {
            const ADDRESS_INDEX: u32 = 5;
            let expected_receive =
                "7c8e93a04f41ee302ff08fd4f7348d600431cae1eabe170f287d903771a87395";
            let expected_change =
                "b014ba52b642976b952dd028a763a05d039199e87e0c8e9559aa215793b77bd9";
            let desc = "tr(@0/<10;11>/*,{pk(@0/<20;21>/*),pk(@0/<30;31>/*)})";
            assert_eq!(
                output_key(
                    desc,
                    core::slice::from_ref(&our_key),
                    false,
                    ADDRESS_INDEX,
                    coin,
                )
                .await,
                expected_receive
            );
            assert_eq!(
                output_key(
                    desc,
                    core::slice::from_ref(&our_key),
                    true,
                    ADDRESS_INDEX,
                    coin,
                )
                .await,
                expected_change
            );
            for receive in [10, 20, 30] {
                assert_eq!(
                    output_key_at_keypath(
                        desc,
                        core::slice::from_ref(&our_key),
                        &[
                            48 + HARDENED,
                            1 + HARDENED,
                            0 + HARDENED,
                            3 + HARDENED,
                            receive,
                            ADDRESS_INDEX,
                        ],
                        coin,
                    )
                    .await,
                    expected_receive,
                );
            }
            for change in [11, 21, 31] {
                assert_eq!(
                    output_key_at_keypath(
                        desc,
                        core::slice::from_ref(&our_key),
                        &[
                            48 + HARDENED,
                            1 + HARDENED,
                            0 + HARDENED,
                            3 + HARDENED,
                            change,
                            ADDRESS_INDEX,
                        ],
                        coin,
                    )
                    .await,
                    expected_change,
                );
            }
        }
    }

    #[async_test::test]
    async fn test_get_leaf_hash_by_pubkey() {
        mock_unlocked();

        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let policy = make_policy(
            "tr(@0/**,{pk(@1/**),pk(@2/**)})",
            &[
                our_key.clone(),
                make_key(SOME_XPUB_1),
                make_key(SOME_XPUB_2),
            ],
        );
        let derived = parse(&mut crate::hal::testing::TestingHal::new(), &policy, coin)
            .await
            .unwrap()
            .derive(false, 0)
            .unwrap();

        let Descriptor::Tr(tr) = derived else {
            panic!("expected tr");
        };

        // Internal key not present in any leaf script.
        let internal_key_bytes: [u8; 33] = tr.inner.internal_key().serialize();
        assert_eq!(tr.get_leaf_hash_by_pubkey(&internal_key_bytes), None);

        // There are exactly two leaf pubkeys (@1 and @2).
        let leaf_pks: Vec<[u8; 33]> = tr
            .inner
            .leaves()
            .flat_map(|leaf| leaf.miniscript().iter_pk())
            .map(|pk| pk.serialize())
            .collect();
        assert_eq!(leaf_pks.len(), 2);

        assert_eq!(
            tr.get_leaf_hash_by_pubkey(&leaf_pks[0])
                .unwrap()
                .to_byte_array(),
            hex!("1cc0a4cb1521ffd7aa07e1a30076d57a6daa78289e98545cd69189a56d7a3fba"),
        );
        assert_eq!(
            tr.get_leaf_hash_by_pubkey(&leaf_pks[1])
                .unwrap()
                .to_byte_array(),
            hex!("bd50326268960afb06207a0683f5c3161d295eba424dc28a89e72278d8926b40"),
        );

        let mut unknown_pk = leaf_pks[0];
        unknown_pk[32] ^= 1;
        assert_eq!(tr.get_leaf_hash_by_pubkey(&unknown_pk), None);
    }

    #[async_test::test]
    async fn test_taproot_spend_info() {
        mock_unlocked();

        let coin = BtcCoin::Tbtc;
        let our_key = make_our_key(KEYPATH_ACCOUNT).await;
        let policy = make_policy(
            "tr(@0/<0;1>/*,pk(@0/<2;3>/*))",
            core::slice::from_ref(&our_key),
        );

        let mut hal = crate::hal::testing::TestingHal::new();
        let parsed_policy = parse(&mut hal, &policy, coin).await.unwrap();

        const ADDRESS_INDEX: u32 = 5;
        let mut xpub_cache = Bip32XpubCache::new(crate::keystore::Compute::Once);

        // Internal key results in a key path spend. The internal key is ` @0/<0;1>/*`, so `/0/5`
        // selects that one as `0` matches the first multipath index of that key.
        let keypath_internal: Vec<u32> = KEYPATH_ACCOUNT
            .iter()
            .copied()
            .chain([0, ADDRESS_INDEX])
            .collect();
        match parsed_policy
            .taproot_spend_info(&mut hal, &mut xpub_cache, &keypath_internal)
            .await
            .unwrap()
        {
            TaprootSpendInfo::KeySpend(tweak) => {
                assert_eq!(
                    tweak.to_byte_array(),
                    hex!("369416353930adfe3345578e43fc31a8c222905d9d134f3511ea4f3a4ac041a5"),
                );
            }
            _ => panic!("expected key spend"),
        }

        // Leaf key results in a script path spend. The leaf key is ` @0/<2;3>/*`, so `/2/5`
        // selects that one as `2` matches the first multipath index of that key.
        let keypath_leaf: Vec<u32> = KEYPATH_ACCOUNT
            .iter()
            .copied()
            .chain([2, ADDRESS_INDEX])
            .collect();
        match parsed_policy
            .taproot_spend_info(&mut hal, &mut xpub_cache, &keypath_leaf)
            .await
            .unwrap()
        {
            TaprootSpendInfo::ScriptSpend(leaf_hash) => {
                assert_eq!(
                    leaf_hash.to_byte_array(),
                    hex!("00c525c5b70a01ab5fab849dd5a156ea906c75073d15fc5f2f98227b2bb0f5e9"),
                );
            }
            _ => panic!("expected script spend"),
        }

        // Invalid keypath results in error.
        let keypath_invalid: Vec<u32> = KEYPATH_ACCOUNT
            .iter()
            .copied()
            .chain([4, ADDRESS_INDEX])
            .collect();
        assert!(matches!(
            parsed_policy
                .taproot_spend_info(&mut hal, &mut xpub_cache, &keypath_invalid)
                .await,
            Err(Error::InvalidInput)
        ));
    }

    #[test]
    fn test_get_hash_missing_xpub() {
        let valid_keys = [make_key(SOME_XPUB_1), make_key(SOME_XPUB_2)];
        for missing_index in 0..valid_keys.len() {
            let mut keys = valid_keys.clone();
            keys[missing_index].xpub = None;
            let policy = make_policy("wsh(multi(2,@0/**,@1/**))", &keys);
            assert_eq!(get_hash(BtcCoin::Btc, &policy), Err(()));
        }
    }

    #[async_test::test]
    async fn test_get_hash() {
        // Fixture below verified with:
        // import hashlib
        // import base58
        //
        // xpubs = [
        //     "xpub6EMfjyGVUvwhqh719Z4b9j4hxgWwZg9NrNRhs4s4QHP4qMkYfkxD3i3fcQuE51i99G1AhSyoSymjbEZMfa1bcPJK281gPNCS7VPQ7YmovG4",
        //     "xpub6FMWuwbCA9KhoRzAMm63ZhLspk5S2DM5sePo8J8mQhcS1xyMbAqnc7Q7UescVEVFCS6qBMQLkEJWQ9Z3aDPgBov5nFUYxsJhwumsxM4npSo",
        // ]
        //
        // policy = b'wsh(multi(2,@0/**,@1/**))'
        //
        // i32 = lambda i: i.to_bytes(4, 'little')
        //
        // msg = []
        // msg.append(b'\xff') # registration type
        // msg.append(b'\x00') # coin
        // msg.append(i32(len(policy)))
        // msg.append(policy) # script config type
        // msg.append(i32(len(xpubs)))
        // msg.extend(base58.b58decode_check(xpub)[4:] for xpub in xpubs)
        // print(hashlib.sha256(b''.join(msg)).hexdigest())

        mock_unlocked_using_mnemonic(
            "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
            "",
        );

        let pol = make_policy(
            "wsh(multi(2,@0/**,@1/**))",
            &[make_our_key(KEYPATH_ACCOUNT).await, make_key(SOME_XPUB_1)],
        );

        assert_eq!(
            hex::encode(get_hash(BtcCoin::Btc, &pol).unwrap()).as_str(),
            "26b4cd47ee808288cebf95b77b31cafa2ab88ec377eb94f01aa8860abf67b6d6",
        );
        assert_eq!(
            hex::encode(get_hash(BtcCoin::Tbtc, &pol).unwrap()).as_str(),
            "3c2e1194a9c5ebe0703f580e1493818b2af3eb30368f1dddcaddb2b4a93fbcf3",
        );
        assert_eq!(
            hex::encode(get_hash(BtcCoin::Ltc, &pol).unwrap()).as_str(),
            "7538418014c911a2812afabca3f725d32a076fb756a867d0a2f7bf23879bd474",
        );
        assert_eq!(
            hex::encode(get_hash(BtcCoin::Tltc, &pol).unwrap()).as_str(),
            "6160dc5cf72b79380e9e715c75ae54573b81dcb4ed8ab2e90fde5d661e443781",
        );
    }

    #[async_test::test]
    async fn test_tr_unspendable_internal_key() {
        mock_unlocked_using_mnemonic(
            "sudden tenant fault inject concert weather maid people chunk youth stumble grit",
            "",
        );

        let k0 = pb::KeyOriginInfo {
            root_fingerprint: vec![],
            keypath: vec![],
            xpub: Some(parse_xpub("tpubD6NzVbkrYhZ4WNrreqKvZr3qeJR7meg2BgaGP9upLkt7bp5SY6AAhY8vaN8ThfCjVcK6ZzE6kZbinszppNoGKvypeTmhyQ6uvUptXEXqknv").unwrap()),
        };
        let k1 = pb::KeyOriginInfo {
            root_fingerprint: hex::decode("ffd63c8d").unwrap(),
            keypath: vec![48 + HARDENED, 1 + HARDENED, 0 + HARDENED, 2 + HARDENED],
            xpub: Some(parse_xpub("tpubDExA3EC3iAsPxPhFn4j6gMiVup6V2eH3qKyk69RcTc9TTNRfFYVPad8bJD5FCHVQxyBT4izKsvr7Btd2R4xmQ1hZkvsqGBaeE82J71uTK4N").unwrap()),
        };
        let k2 = make_our_key(KEYPATH_ACCOUNT).await;

        {
            let policy_str = "tr(@0/<0;1>/*,{and_v(v:multi_a(1,@1/<2;3>/*,@2/<2;3>/*),older(2)),multi_a(2,@1/<0;1>/*,@2/<0;1>/*)})";
            let policy = make_policy(policy_str, &[k0.clone(), k1.clone(), k2.clone()]);
            let parsed_policy = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &policy,
                BtcCoin::Tbtc,
            )
            .await
            .unwrap();
            assert_eq!(
                parsed_policy.taproot_is_unspendable_internal_key(),
                Ok(Some(0))
            );
        }

        {
            // Different order is allowed, BIP-388 merely says "should" enforce ordered keys, not
            // "must".
            // See https://github.com/bitcoin/bips/blob/master/bip-0388.mediawiki#additional-rules
            let policy_str = "tr(@1/<0;1>/*,{and_v(v:multi_a(1,@0/<2;3>/*,@2/<2;3>/*),older(2)),multi_a(2,@0/<0;1>/*,@2/<0;1>/*)})";

            let policy = make_policy(policy_str, &[k1.clone(), k0.clone(), k2.clone()]);
            let parsed_policy = parse(
                &mut crate::hal::testing::TestingHal::new(),
                &policy,
                BtcCoin::Tbtc,
            )
            .await
            .unwrap();
            assert_eq!(
                parsed_policy.taproot_is_unspendable_internal_key(),
                Ok(Some(1))
            );
        }
    }
}
