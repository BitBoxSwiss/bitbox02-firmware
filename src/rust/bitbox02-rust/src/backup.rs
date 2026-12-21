// SPDX-License-Identifier: Apache-2.0

use prost::Message;

use crate::pb_backup;

use crate::hal::Sd;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use digest::Digest;
use hmac::{KeyInit, Mac, SimpleHmac};
use util::sha256::Sha256;
use zeroize::Zeroizing;

#[derive(Debug)]
pub enum Error {
    Generic,
    Stale,
    SdList,
    SdRead,
    SdWrite,
    Check,
}

pub fn format_error(error: &Error) -> &'static str {
    match error {
        Error::Generic => "Generic",
        Error::Stale => "Stale",
        Error::SdList => "SdList",
        Error::SdRead => "SdRead",
        Error::SdWrite => "SdWrite",
        Error::Check => "Check",
    }
}

#[derive(Default)]
pub struct BackupData(pub Box<pb_backup::BackupData>);

impl BackupData {
    /// The seed field is always 32 bytes, a historical "accident" as it was easier to fix the size
    /// when using C (and nanopb protobuf), with the seed_length indicating the actual length.
    pub fn get_seed(&self) -> &[u8] {
        &self.0.seed[..self.0.seed_length as _]
    }
}

/// Pad a seed with zeroes to the right up to 32 bytes.  That the seed field in backups is always 32
/// bytes is a historical "accident" as it was easier to fix the size when using C (and nanopb
/// protobuf), with the seed_length indicating the actual length.
fn padded_seed(seed: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut result = Zeroizing::new([0u8; 32]);
    result[..seed.len()].copy_from_slice(seed);
    result
}

pub fn id(seed: &[u8]) -> String {
    let mut mac = SimpleHmac::<Sha256>::new_from_slice(b"backup").unwrap();
    mac.update(padded_seed(seed).as_ref());
    hex::encode(mac.finalize().into_bytes())
}

/// Replaces characters that cannot be displayed safely in legacy backup names with `?`.
pub(crate) fn sanitize_name(name: &str, mut has_glyph: impl FnMut(char) -> bool) -> String {
    name.chars()
        .map(
            |character| {
                if has_glyph(character) { character } else { '?' }
            },
        )
        .collect()
}

fn compute_checksum(
    metadata: &pb_backup::BackupMetaData,
    data: &pb_backup::BackupData,
    data_length: u32,
) -> Result<Vec<u8>, ()> {
    let mut hasher = Sha256::new();
    hasher.update(metadata.timestamp.to_le_bytes());
    let mode: u8 = metadata.mode as _;
    hasher.update(mode.to_le_bytes());
    let padded_name: [u8; 64] = {
        let mut result = [0u8; 64];
        let name = metadata.name.as_bytes();
        if name.len() > 64 {
            return Err(());
        }
        result[..name.len()].copy_from_slice(name);
        result
    };
    hasher.update(padded_name);
    hasher.update(data.seed_length.to_le_bytes());
    if data.seed.len() != 32 {
        return Err(());
    }
    hasher.update(padded_seed(&data.seed));
    hasher.update(data.birthdate.to_le_bytes());
    let padded_generator: [u8; 20] = {
        let mut result = [0u8; 20];
        let generator = data.generator.as_bytes();
        if generator.len() > 20 {
            return Err(());
        }
        result[..generator.len()].copy_from_slice(generator);
        result
    };
    hasher.update(padded_generator);
    hasher.update(data_length.to_le_bytes());
    Ok(hasher.finalize().to_vec())
}

fn load_from_buffer(buf: &[u8]) -> Result<(BackupData, pb_backup::BackupMetaData), ()> {
    let backup = pb_backup::Backup::decode(buf).or(Err(()))?;
    match backup.backup_version {
        Some(pb_backup::backup::BackupVersion::BackupV1(pb_backup::BackupV1 {
            content: Some(content),
        })) => {
            let backup_data = BackupData(Box::new(content.data.ok_or(())?));
            if !matches!(backup_data.0.seed_length, 16 | 24 | 32) {
                return Err(());
            }
            let metadata = content.metadata.ok_or(())?;
            let checksum = compute_checksum(&metadata, &backup_data.0, content.length)?;
            if checksum != content.checksum {
                Err(())
            } else {
                Ok((backup_data, metadata))
            }
        }
        _ => Err(()),
    }
}

fn load_from_buffer_for_dir(
    buf: &[u8],
    dir: &str,
) -> Result<(BackupData, pb_backup::BackupMetaData), ()> {
    let (backup_data, metadata) = load_from_buffer(buf)?;
    if id(backup_data.get_seed()) != dir {
        return Err(());
    }
    Ok((backup_data, metadata))
}

/// Does a bitwise majority vote to recover the contents of potentially corrupted data. All three
/// buffers be of the same length.
fn bitwise_recovery(buf1: &[u8], buf2: &[u8], buf3: &[u8]) -> Result<Zeroizing<Vec<u8>>, ()> {
    let len = buf1.len();
    if len != buf2.len() || len != buf3.len() {
        return Err(());
    }
    let mut recovered_contents = Zeroizing::new(vec![0u8; len]);
    for i in 0..len {
        for bit in 0..8 {
            let bit1 = buf1[i] & (1 << bit);
            let bit2 = buf2[i] & (1 << bit);
            let bit3 = buf3[i] & (1 << bit);
            let winner = if bit1 == bit2 || bit1 == bit3 {
                bit1
            } else {
                bit2
            };
            recovered_contents[i] |= winner;
        }
    }
    Ok(recovered_contents)
}

pub async fn load(
    hal: &mut impl crate::hal::Hal,
    dir: &str,
) -> Result<(BackupData, pb_backup::BackupMetaData), ()> {
    let files = hal.sd().list_subdir(Some(dir)).await?;
    if files.len() != 3 {
        return Err(());
    }
    let file_contents: [Zeroizing<Vec<u8>>; 3] = [
        hal.sd().load_bin(&files[0], dir).await?,
        hal.sd().load_bin(&files[1], dir).await?,
        hal.sd().load_bin(&files[2], dir).await?,
    ];
    for contents in file_contents.iter() {
        if let o @ Ok(_) = load_from_buffer_for_dir(contents, dir) {
            return o;
        }
    }
    // If we arrived here, it means all three copies of the backup are corrupted (couldn't decode or
    // failed the checksum verification). We try to recover with a bit-wise majority vote using the
    // three copies of the backup. This only works if all three files have the same size.
    load_from_buffer_for_dir(
        &bitwise_recovery(&file_contents[0], &file_contents[1], &file_contents[2])?,
        dir,
    )
}

pub async fn create(
    hal: &mut impl crate::hal::Hal,
    seed: &[u8],
    name: &str,
    backup_create_timestamp: u32,
    seed_birthdate_timestamp: u32,
) -> Result<(), Error> {
    let backup_data = pb_backup::BackupData {
        seed_length: seed.len() as _,
        seed: padded_seed(seed).to_vec(),
        birthdate: seed_birthdate_timestamp,
        generator: crate::version::FIRMWARE_VERSION_SHORT.into(),
    };
    let length: u32 = {
        // See the documentation in the backup.proto file - the length field is obsolete, but for
        // backwards compatbility still set, as it is part of the checksum.
        0
    };
    let metadata = pb_backup::BackupMetaData {
        timestamp: backup_create_timestamp,
        name: name.into(),
        mode: pb_backup::BackupMode::Plaintext as _,
    };

    // We cap at 19/63 because the previous implementation in C/nanopb used null terminated strings
    // with a buffer of 20/64 bytes when decoding the protobuf message. This allows the backup to be
    // restored on older firmware.
    if backup_data.generator.len() > 19 || metadata.name.len() > 63 {
        return Err(Error::Generic);
    }

    let checksum = compute_checksum(&metadata, &backup_data, length).or(Err(Error::Generic))?;
    let backup = pb_backup::Backup {
        backup_version: Some(pb_backup::backup::BackupVersion::BackupV1(
            pb_backup::BackupV1 {
                content: Some(pb_backup::BackupContent {
                    checksum,
                    metadata: Some(metadata),
                    length,
                    data: Some(backup_data),
                }),
            },
        )),
    };
    let backup_encoded = Zeroizing::new(backup.encode_to_vec());
    // Wipe the seed-bearing message before any SD operation can suspend or return early.
    drop(backup);
    let dir = id(seed);
    let files = hal
        .sd()
        .list_subdir(Some(&dir))
        .await
        .or(Err(Error::SdList))?;

    let filename_datetime = {
        let tm =
            util::datetime::get_datetime(backup_create_timestamp).map_err(|_| Error::Generic)?;
        format!(
            "{}_{}T{}-{}-{}Z",
            tm.weekday(),
            tm.date(),
            tm.hour(),
            tm.minute(),
            tm.second()
        )
    };

    for i in 0..3 {
        let filename = format!("backup_{}_{}.bin", filename_datetime, i,);
        // Timestamp must be different from an existing backup when recreating a backup, otherwise
        // we might end up corrupting the existing backup.
        if files.contains(&filename) {
            return Err(Error::Generic);
        }
        hal.sd()
            .write_bin(&filename, &dir, &backup_encoded)
            .await
            .or(Err(Error::SdWrite))?;
        if hal
            .sd()
            .load_bin(&filename, &dir)
            .await
            .or(Err(Error::SdRead))?
            .as_slice()
            != backup_encoded.as_slice()
        {
            return Err(Error::Check);
        }
    }
    let mut stale = false;
    for file in files {
        if hal.sd().erase_file_in_subdir(&file, &dir).await.is_err() {
            stale = true
        }
    }
    if stale {
        return Err(Error::Stale);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::hal::testing::TestingHal;
    use core::convert::TryInto;

    // The former backup representation, with an independently serialized message in field 4.
    #[derive(Clone, PartialEq, Message)]
    struct LegacyBackupContent {
        #[prost(bytes = "vec", tag = "1")]
        checksum: Vec<u8>,
        #[prost(message, optional, tag = "2")]
        metadata: Option<pb_backup::BackupMetaData>,
        #[prost(uint32, tag = "3")]
        length: u32,
        #[prost(bytes = "vec", tag = "4")]
        data: Vec<u8>,
    }

    #[derive(Clone, PartialEq, Message)]
    struct LegacyBackupV1 {
        #[prost(message, optional, tag = "1")]
        content: Option<LegacyBackupContent>,
    }

    #[derive(Clone, PartialEq, Message)]
    struct LegacyBackup {
        #[prost(message, optional, tag = "1")]
        backup_v1: Option<LegacyBackupV1>,
    }

    #[async_test::test]
    async fn test_create_load_wire_compatibility() {
        let seed_bytes =
            hex_lit::hex!("5220a4e9ceeac6805df23609f6b478bb28ca69b51695ed7c03bf743aa5dee37e");
        for seed_length in [16, 24, 32] {
            let seed = &seed_bytes[..seed_length];
            for (name, timestamp, birthdate) in [
                (String::new(), 0, 0),
                (String::from("test backup"), 1601281809, 1601249409),
                ("a".repeat(63), u32::MAX, u32::MAX),
            ] {
                let data = pb_backup::BackupData {
                    seed_length: seed_length as _,
                    seed: padded_seed(seed).to_vec(),
                    birthdate,
                    generator: crate::version::FIRMWARE_VERSION_SHORT.into(),
                };
                let metadata = pb_backup::BackupMetaData {
                    timestamp,
                    name: name.clone(),
                    mode: pb_backup::BackupMode::Plaintext as _,
                };
                let mut legacy = LegacyBackup {
                    backup_v1: Some(LegacyBackupV1 {
                        content: Some(LegacyBackupContent {
                            checksum: compute_checksum(&metadata, &data, 0).unwrap(),
                            metadata: Some(metadata.clone()),
                            length: 0,
                            data: data.encode_to_vec(),
                        }),
                    }),
                };
                let legacy_bytes = legacy.encode_to_vec();
                let dir = id(seed);
                let (loaded, loaded_metadata) =
                    load_from_buffer_for_dir(&legacy_bytes, &dir).unwrap();
                assert_eq!(loaded.0.as_ref(), &data);
                assert_eq!(loaded_metadata, metadata);

                let mut hal = TestingHal::new();
                create(&mut hal, seed, &name, timestamp, birthdate)
                    .await
                    .unwrap();
                for file in hal.sd.list_subdir(Some(&dir)).await.unwrap() {
                    let bytes = hal.sd.load_bin(&file, &dir).await.unwrap();
                    assert_eq!(bytes.as_slice(), legacy_bytes.as_slice());
                    assert_eq!(LegacyBackup::decode(bytes.as_slice()).unwrap(), legacy);
                }

                // Legacy nonzero length values remain checksum input, not a parsing boundary.
                let content = legacy.backup_v1.as_mut().unwrap().content.as_mut().unwrap();
                content.length = 71;
                assert!(load_from_buffer(&legacy.encode_to_vec()).is_err());
                let content = legacy.backup_v1.as_mut().unwrap().content.as_mut().unwrap();
                content.checksum = compute_checksum(&metadata, &data, content.length).unwrap();
                let (loaded, loaded_metadata) =
                    load_from_buffer_for_dir(&legacy.encode_to_vec(), &dir).unwrap();
                assert_eq!(loaded.0.as_ref(), &data);
                assert_eq!(loaded_metadata, metadata);
            }
        }
    }

    #[test]
    fn test_id() {
        // Seeds of different lengths (16, 24, 32 bytes)
        let seed_16 = [1u8; 16];
        let seed_24 = [2u8; 24];
        let seed_32 = [3u8; 32];

        // Expected outputs for each seed length
        let expected_output_16 = "2ca3c18f988437806217db3bbee04913cbfaaa7152d4a9c00c80cf3802d0ef6f";
        let expected_output_24 = "57c24fa271ba9c6f4d5f2519c26f52dae8f491423daffb87d1c1002ca8a2b172";
        let expected_output_32 = "89910bac6d7f82e4e97ea2b6449e201dfd793adb75b342a90314d178866c89eb";

        // Assert that id function produces expected outputs
        assert_eq!(id(&seed_16), expected_output_16);
        assert_eq!(id(&seed_24), expected_output_24);
        assert_eq!(id(&seed_32), expected_output_32);
    }

    #[test]
    fn test_load_from_buffer_invalid_seed_length() {
        for seed_length in 0..=33 {
            if matches!(seed_length, 16 | 24 | 32) {
                continue;
            }
            let data = pb_backup::BackupData {
                seed_length,
                seed: vec![0; 32],
                birthdate: 0,
                generator: String::new(),
            };
            let metadata = pb_backup::BackupMetaData {
                timestamp: 0,
                name: String::new(),
                mode: pb_backup::BackupMode::Plaintext as _,
            };
            let length = 0;
            let checksum = compute_checksum(&metadata, &data, length).unwrap();
            let backup = pb_backup::Backup {
                backup_version: Some(pb_backup::backup::BackupVersion::BackupV1(
                    pb_backup::BackupV1 {
                        content: Some(pb_backup::BackupContent {
                            checksum,
                            metadata: Some(metadata),
                            length,
                            data: Some(data),
                        }),
                    },
                )),
            };

            assert!(load_from_buffer(&backup.encode_to_vec()).is_err());
        }
    }

    #[test]
    fn test_load_from_buffer_missing_metadata() {
        let data = pb_backup::BackupData {
            seed_length: 16,
            seed: vec![0; 32],
            birthdate: 0,
            generator: String::new(),
        };
        let backup = pb_backup::Backup {
            backup_version: Some(pb_backup::backup::BackupVersion::BackupV1(
                pb_backup::BackupV1 {
                    content: Some(pb_backup::BackupContent {
                        checksum: vec![],
                        metadata: None,
                        length: 0,
                        data: Some(data),
                    }),
                },
            )),
        };

        assert!(load_from_buffer(&backup.encode_to_vec()).is_err());
    }

    async fn _test_create_load(seed: &[u8]) {
        let mut mock_hal = TestingHal::new();
        let timestamp = 1601281809;
        let birthdate = timestamp - 32400;
        assert!(
            create(&mut mock_hal, seed, "test name", timestamp, birthdate)
                .await
                .is_ok()
        );
        let dir = id(seed);
        assert_eq!(mock_hal.sd.list_subdir(None).await, Ok(vec![dir.clone()]));
        assert_eq!(
            mock_hal.sd.list_subdir(Some(&dir)).await,
            Ok(vec![
                "backup_Mon_2020-09-28T08-30-09Z_0.bin".into(),
                "backup_Mon_2020-09-28T08-30-09Z_1.bin".into(),
                "backup_Mon_2020-09-28T08-30-09Z_2.bin".into()
            ])
        );

        // Recreating using same timestamp is not allowed and doesn't change the backups.
        assert!(
            create(&mut mock_hal, seed, "new name", timestamp, birthdate)
                .await
                .is_err()
        );
        assert_eq!(
            mock_hal.sd.list_subdir(Some(&dir)).await,
            Ok(vec![
                "backup_Mon_2020-09-28T08-30-09Z_0.bin".into(),
                "backup_Mon_2020-09-28T08-30-09Z_1.bin".into(),
                "backup_Mon_2020-09-28T08-30-09Z_2.bin".into()
            ])
        );

        let files = mock_hal.sd.list_subdir(Some(&dir)).await.unwrap();
        let mut contents = alloc::vec::Vec::with_capacity(files.len());
        for file in files.iter() {
            contents.push(mock_hal.sd.load_bin(file, &dir).await.unwrap());
        }
        let contents: [zeroize::Zeroizing<Vec<u8>>; 3] = contents.try_into().unwrap();
        assert!(
            contents[0].as_slice() == contents[1].as_slice()
                && contents[0].as_slice() == contents[2].as_slice()
        );

        let wrong_dir = "0000000000000000000000000000000000000000000000000000000000000000";
        for (file, contents) in files.iter().zip(contents.iter()) {
            mock_hal
                .sd
                .write_bin(file, wrong_dir, contents)
                .await
                .unwrap();
        }
        assert!(load(&mut mock_hal, wrong_dir).await.is_err());

        // Recreating the backup removes the previous files.
        assert!(
            create(&mut mock_hal, seed, "new name", timestamp + 1, birthdate)
                .await
                .is_ok()
        );
        assert_eq!(
            mock_hal.sd.list_subdir(Some(&dir)).await,
            Ok(vec![
                "backup_Mon_2020-09-28T08-30-10Z_0.bin".into(),
                "backup_Mon_2020-09-28T08-30-10Z_1.bin".into(),
                "backup_Mon_2020-09-28T08-30-10Z_2.bin".into()
            ])
        );

        let (backup_data, metadata) = load(&mut mock_hal, &dir).await.unwrap();
        assert_eq!(backup_data.get_seed(), seed);
        assert_eq!(backup_data.0.birthdate, birthdate);
        assert_eq!(metadata.name.as_str(), "new name");
        assert_eq!(metadata.timestamp, timestamp + 1);
    }

    #[async_test::test]
    async fn test_create_load() {
        // Test for seeds of different size.
        _test_create_load(&b"\x52\x20\xa4\xe9\xce\xea\xc6\x80\x5d\xf2\x36\x09\xf6\xb4\x78\xbb\x28\xca\x69\xb5\x16\x95\xed\x7c\x03\xbf\x74\x3a\xa5\xde\xe3\x7e"[..]).await;
        _test_create_load(&b"\x52\x20\xa4\xe9\xce\xea\xc6\x80\x5d\xf2\x36\x09\xf6\xb4\x78\xbb\x28\xca\x69\xb5\x16\x95\xed\x7c"[..]).await;
        _test_create_load(&b"\x52\x20\xa4\xe9\xce\xea\xc6\x80\x5d\xf2\x36\x09\xf6\xb4\x78\xbb"[..])
            .await;
    }

    #[test]
    fn test_sanitize_name() {
        assert_eq!(
            sanitize_name("Bït\nBox\t東京", |c| matches!(c, ' '..='~' | 'ï')),
            "Bït?Box???"
        );
        assert_eq!(sanitize_name("東京", |_| true), "東京");
        assert_eq!(sanitize_name("BïtBox", |c| c != 'ï'), "B?tBox");
    }

    #[test]
    fn test_bitwise_recovery() {
        assert!(bitwise_recovery(&[1], &[], &[]).is_err());
        assert!(bitwise_recovery(&[], &[1], &[]).is_err());
        assert!(bitwise_recovery(&[], &[], &[1]).is_err());
        assert!(bitwise_recovery(&[1], &[1], &[]).is_err());
        assert!(bitwise_recovery(&[1], &[], &[1]).is_err());
        assert!(bitwise_recovery(&[], &[1], &[1]).is_err());

        assert_eq!(
            bitwise_recovery(&[], &[], &[]).unwrap().as_slice(),
            &[] as &[u8]
        );
        assert_eq!(
            bitwise_recovery(
                &[
                    0b10101010, 0b00001111, 0b00001111, 0b10101010, 0b11111111, 0b11110000
                ],
                &[
                    0b10101010, 0b11110000, 0b10101010, 0b00001111, 0b11110101, 0b11110101
                ],
                &[
                    0b10101010, 0b10101010, 0b11110000, 0b11110000, 0b11111111, 0b11110000
                ],
            )
            .unwrap()
            .as_slice(),
            &[
                0b10101010, 0b10101010, 0b10101010, 0b10101010, 0b11111111, 0b11110000
            ]
        );
    }
}
