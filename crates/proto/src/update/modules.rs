//! Extra functions: our own changes to 8BitDo's controller firmware 1.10 (no I/O).
//!
//! Each function is a [`Module`]: the places in the running image that it changes, with the bytes that are there in the
//! original and the new ones, and its entry in a small directory. [`build`] puts any set of them into 8BitDo's file. It
//! takes only that file, so the result is always the same, and [`builds`](crate::firmware::builds) has its checksums.
//!
//! The directory is for people who look at an image. It proves nothing about the rest: what runs is only recognised by
//! the checksums of all blocks. **[V code]**, run in an emulator. Not tried on a device yet.

use crate::firmware::{BANK, Target};

use super::{FileError, HEADER_LEN, Known, VENDOR, crc32, known, sum, word};

/// The only version that they fit into: every place in it is another one in 1.09.
pub const VERSION: u16 = 110;

/// For everybody who is about to install one.
pub const WARNING: &str = "With extra functions it is not 8BitDo's firmware any more, but 8BitDo's with changes of this \
     project in it. This was never tried on a controller, only in an emulator. If the controller does not start with \
     it, the way back is \"8bitdo4linux firmware recover\" from its bootloader, which was not tried on a controller \
     either.";

/// A place in the running image.
#[derive(Debug, PartialEq, Eq)]
struct Change {
    address: u32,
    old: &'static [u8],
    new: &'static [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Module {
    /// For the command line and the socket.
    pub name: &'static str,
    /// For people.
    pub title: &'static str,
    /// Number and version in the directory, and where the code is.
    entry: (u8, u8, u16),
    changes: &'static [Change],
}

/// The time after which the controller switches itself off, see [`crate::switch_off`].
pub static SWITCH_OFF: Module = Module {
    name: "switch-off",
    title: "switch-off time",
    entry: (1, 1, 0xB040),
    changes: &[
        // Called every 100 ms while the controller is linked. Above 1 minute without a button it reads the record at
        // 0x78000 and gives its limit, or 8999 (15 minutes) if there is no valid one.
        Change {
            address: 0xB040,
            old: &[0; 80],
            new: &[
                0x00, 0x65, // tpush {lr}
                0x82, 0x60, // tsub sp, #8
                0x2B, 0x28, // tloadrh r3, [r5, #0]    the counter
                0x0D, 0x09, // tloadr r1, 599
                0x8B, 0x02, // tcmp r3, r1
                0x13, 0xC9, // tjls standard
                0x0D, 0x08, // tloadr r0, 0x78000
                0x69, 0x06, // tmov r1, sp
                0x08, 0xA2, // tmovs r2, #8
                0x03, 0x90, 0xA3, 0x9C, // tjl 0xE99C    reads r2 bytes of flash from r0 to r1
                0x00, 0x38, // tloadr r0, [sp, #0]
                0x0B, 0x09, // tloadr r1, "OFF1"
                0x88, 0x02, // tcmp r0, r1
                0x0A, 0xC1, // tjne standard
                0x01, 0x38, // tloadr r0, [sp, #4]
                0x01, 0xFC, // tshftrs r1, r0, #16    the check
                0x00, 0xF4, // tshftls r0, r0, #16
                0x00, 0xFC, // tshftrs r0, r0, #16    the limit
                0x42, 0xE8, // tadds r2, r0, r1
                0x08, 0x09, // tloadr r1, 0xFFFF
                0x8A, 0x02, // tcmp r2, r1
                0x02, 0xC1, // tjne standard
                0x03, 0x09, // tloadr r1, 599
                0x88, 0x02, // tcmp r0, r1
                0x00, 0xC2, // tjcs done
                0x02, 0x08, // standard: tloadr r0, 8999
                0x2B, 0x28, // done: tloadrh r3, [r5, #0]
                0x02, 0x60, // tadd sp, #8
                0x00, 0x6D, // tpop {pc}
                0x57, 0x02, 0x00, 0x00, // 599
                0x27, 0x23, 0x00, 0x00, // 8999
                0x00, 0x80, 0x07, 0x00, // 0x78000
                0x4F, 0x46, 0x46, 0x31, // "OFF1"
                0xFF, 0xFF, 0x00, 0x00, // 0xFFFF
            ],
        },
        // The call. It was: load the counter, load 8999. The comparison behind it stays.
        Change { address: 0xF3D0, old: &[0x2B, 0x28, 0x3F, 0x08], new: &[0xFB, 0x97, 0x36, 0x9E] },
    ],
};

pub static ALL: [&Module; 1] = [&SWITCH_OFF];

type BlockSums = (u32, (u16, u32));
/// Every set of modules, with address, CRC-16 and byte sum of the blocks that differ from the original.
pub(crate) static BUILDS: [(&[&Module], &[BlockSums]); 1] =
    [(&[&SWITCH_OFF], &[(0xB000, (0xD1AC, 0x16DA)), (0xF000, (0x5A95, 0x5CA91)), (0x1C000, (0x6EE7, 0x41FC5))])];

pub fn by_name(name: &str) -> Option<&'static Module> {
    ALL.into_iter().find(|m| m.name == name)
}

/// What to say behind the version: " with extra functions: switch-off time", or nothing without any.
pub fn suffix(functions: &[&Module]) -> String {
    let titles: Vec<_> = functions.iter().map(|m| m.title).collect();
    if titles.is_empty() { String::new() } else { format!(" with extra functions: {}", titles.join(", ")) }
}

/// Where the directory is: "8B4L-FW", 0, its version, the number of entries, 0, 0, then 4 bytes for each module.
const DIRECTORY: u32 = 0xB000;

fn directory(set: &[&Module]) -> Vec<u8> {
    let mut d = b"8B4L-FW\0\x01".to_vec();
    d.extend([set.len() as u8, 0, 0]);
    for (id, version, address) in set.iter().map(|m| m.entry) {
        d.extend([id, version]);
        d.extend(address.to_le_bytes());
    }
    d
}

/// 8BitDo's file of controller 1.10 with the modules of `set` in it, in whatever order they are named. Without any it
/// is the file as it is, of every version.
pub fn build(file: &[u8], set: &[&'static Module]) -> Result<Vec<u8>, FileError> {
    build_as(file, &VENDOR, set)
}

/// With another list than [`VENDOR`], for tests.
pub(super) fn build_as(file: &[u8], list: &[Known], set: &[&'static Module]) -> Result<Vec<u8>, FileError> {
    let known = known(file, list)?;
    let mut new = file.to_vec();
    if set.is_empty() {
        return Ok(new);
    }
    if (known.target, known.version) != (Target::ControllerOnCable, VERSION) {
        return Err(FileError::NoFunctions);
    }
    let mut set = set.to_vec();
    set.sort_by_key(|m| m.entry.0);
    set.dedup_by_key(|m| m.entry.0);
    let image = &mut new[HEADER_LEN..];
    let directory = directory(&set);
    let mut places = vec![(DIRECTORY, &[0; 64][..directory.len()], &directory[..])];
    places.extend(set.iter().flat_map(|m| m.changes).map(|c| (c.address, c.old, c.new)));
    for (address, old, new) in places {
        let at = (address - BANK) as usize;
        let place = image.get_mut(at..at + new.len()).filter(|p| *p == old);
        place.ok_or(FileError::Invalid("an extra function does not fit"))?.copy_from_slice(new);
    }
    // CRC-32 and byte sum of the image, its last word and the one behind it. The bootloader looks at the second only.
    let len = word(image, 0x18).map_or(0, |n| n as usize);
    let main = len.checked_sub(4).and_then(|end| image.get(..end)).ok_or(FileError::Invalid("wrong length"))?;
    let sums = [crc32(main).to_le_bytes(), sum(main).to_le_bytes()].concat();
    image.get_mut(len - 4..len + 4).ok_or(FileError::Invalid("wrong length"))?.copy_from_slice(&sums);
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::super::{UpdateFile, sha256, synthetic};
    use super::*;
    use crate::firmware::{builds, original};

    const CABLE: Target = Target::ControllerOnCable;

    fn made_up(version: u16) -> (Vec<u8>, [Known; 1]) {
        let file = synthetic::file(0x6012, version, 1);
        let known = [Known { target: CABLE, version, sha256: sha256(&file).leak() }];
        (file, known)
    }

    /// The addresses that a set changes in the file, with those of the two sums.
    fn changed(old: &[u8], new: &[u8]) -> Vec<u32> {
        assert_eq!(old.len(), new.len());
        (0..old.len()).filter(|&i| old[i] != new[i]).map(|i| (i - HEADER_LEN) as u32 + BANK).collect()
    }

    /// What was checked in the emulator are exactly these bytes.
    #[test]
    fn the_bytes_of_the_switch_off_time_are_the_tested_ones() {
        let all: Vec<u8> =
            SWITCH_OFF.changes.iter().flat_map(|c| [&c.address.to_le_bytes(), c.old, c.new].concat()).collect();
        assert_eq!(sha256(&all), "324a8aa0c88146fc9bd0fe29bd31ceb806acfac2834309371c8cf08ba10e450d");
        assert_eq!(directory(&[&SWITCH_OFF]), *b"8B4L-FW\0\x01\x01\0\0\x01\x01\x40\xB0");
    }

    /// Two in one place would break each other, and one in the place of a sum or of the directory the whole image.
    #[test]
    fn no_two_modules_share_a_place() {
        let (file, _) = made_up(VERSION);
        let len = word(&file[HEADER_LEN..], 0x18).unwrap() + BANK;
        // The header, the whole directory with 8 entries, the two sums, and all that is not the main image.
        let mut taken = vec![(0, BANK + 0x40), (DIRECTORY, DIRECTORY + 44), (len - 4, u32::MAX)];
        for m in ALL {
            assert!(m.changes.iter().all(|c| c.old.len() == c.new.len() && !c.new.is_empty()), "{}", m.name);
            assert!(
                m.changes.iter().any(|c| c.address == u32::from(m.entry.2)),
                "{}: its entry points nowhere",
                m.name
            );
            taken.extend(m.changes.iter().map(|c| (c.address, c.address + c.new.len() as u32)));
        }
        taken.sort_unstable();
        assert!(taken.windows(2).all(|w| w[0].1 <= w[1].0), "{taken:x?}");
        for (i, a) in ALL.iter().enumerate() {
            assert!(ALL[..i].iter().all(|b| a.name != b.name && a.entry.0 != b.entry.0));
        }
    }

    /// A set without its checksums could be installed, and the result would then be called modified.
    #[test]
    fn every_set_of_modules_has_its_checksums() {
        assert_eq!(BUILDS.len(), (1 << ALL.len()) - 1);
        for bits in 1usize..1 << ALL.len() {
            let set: Vec<_> = ALL.into_iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, m)| m).collect();
            let (_, blocks) = BUILDS.iter().find(|(s, _)| *s == set).expect("a build for every set");
            let original = original(CABLE, VERSION).unwrap();
            // A block that is changed but has no other checksums would never be missed.
            let places = set.iter().flat_map(|m| m.changes).map(|c| c.address & !0xFFF);
            for at in places.chain([DIRECTORY]) {
                assert!(blocks.iter().any(|(a, _)| *a == at), "{at:#x}");
            }
            for (at, sums) in *blocks {
                assert!(original.iter().any(|b| b.address == *at && b.sums != *sums), "{at:#x}");
            }
        }
        let all = builds(CABLE, VERSION);
        assert!(all.len() == 2 && all[0].functions.is_empty() && all[0].blocks == original(CABLE, VERSION).unwrap());
        assert_eq!((builds(CABLE, 109).len(), builds(Target::Dongle, 106).len(), builds(CABLE, 108).len()), (1, 1, 0));
    }

    #[test]
    fn a_build_changes_only_its_places_and_is_a_valid_file() {
        let (file, known) = made_up(VERSION);
        let new = build_as(&file, &known, &[&SWITCH_OFF]).unwrap();
        assert_eq!(new, build_as(&file, &known, &[&SWITCH_OFF, &SWITCH_OFF]).unwrap(), "always the same");
        assert_eq!(build_as(&file, &known, &[]).unwrap(), file, "without any it is the original");
        let len = word(&file[HEADER_LEN..], 0x18).unwrap() + BANK;
        let allowed = [(0xB000, 16), (0xB040, 80), (0xF3D0, 4), (len - 4, 8)];
        for at in changed(&file, &new) {
            assert!(allowed.iter().any(|(a, n)| (*a..a + n).contains(&at)), "{at:#x}");
        }
        // The sums by other means than those of the builder.
        let (image, end) = (&new[HEADER_LEN..], (len - BANK) as usize);
        assert_eq!(word(image, end - 4), Some(synthetic::crc32(&image[..end - 4])));
        assert_eq!(word(image, end), Some(image[..end - 4].iter().map(|&b| u32::from(b)).sum()));
        let parsed = UpdateFile::parse_as_with(&file, &known, &[&SWITCH_OFF]).unwrap();
        assert!(parsed.functions() == [&SWITCH_OFF] && parsed.version() == VERSION);
        assert_ne!(parsed.blocks(), UpdateFile::parse_as(&file, &known).unwrap().blocks());
    }

    /// The directory is the same whoever names the functions in whatever order, or the checksums would differ.
    #[test]
    fn the_order_of_the_names_does_not_matter() {
        static OTHER: Module = Module {
            name: "other",
            title: "other",
            entry: (2, 1, 0xB100),
            changes: &[Change { address: 0xB100, old: &[0; 2], new: &[1, 2] }],
        };
        let (file, known) = made_up(VERSION);
        let new = build_as(&file, &known, &[&OTHER, &SWITCH_OFF]).unwrap();
        assert_eq!(new, build_as(&file, &known, &[&SWITCH_OFF, &OTHER, &SWITCH_OFF]).unwrap());
        assert_eq!(new[HEADER_LEN + 0x6000..][..20], *b"8B4L-FW\0\x01\x02\0\0\x01\x01\x40\xB0\x02\x01\x00\xB1");
    }

    /// The same bytes mean something else in any other image, and a client must not bring a finished one.
    #[test]
    fn only_the_original_1_10_is_changed() {
        let (file, known) = made_up(109);
        assert_eq!(build_as(&file, &known, &[&SWITCH_OFF]), Err(FileError::NoFunctions));
        let dongle = synthetic::file(0x6013, VERSION, 1);
        let known = [Known { target: Target::Dongle, version: VERSION, sha256: sha256(&dongle).leak() }];
        assert_eq!(build_as(&dongle, &known, &[&SWITCH_OFF]), Err(FileError::NoFunctions));

        let (file, known) = made_up(VERSION);
        assert_eq!(build(&file, &[&SWITCH_OFF]), Err(FileError::Unknown), "not the vendor's");
        let new = build_as(&file, &known, &[&SWITCH_OFF]).unwrap();
        for set in [&[][..], &[&SWITCH_OFF]] {
            assert_eq!(build_as(&new, &known, set), Err(FileError::Unknown), "a finished one");
        }
        // Behind the hash: one wrong byte in any place that is replaced.
        for (address, len) in [(0xB000, 16), (0xB040, 80), (0xF3D0, 4)] {
            for at in address..address + len {
                let mut bad = file.clone();
                bad[(at - BANK) as usize + HEADER_LEN] ^= 1;
                let known = [Known { target: CABLE, version: VERSION, sha256: sha256(&bad).leak() }];
                assert!(matches!(build_as(&bad, &known, &[&SWITCH_OFF]), Err(FileError::Invalid(_))), "{at:#x}");
            }
        }
    }

    /// With the vendor's file, which is not part of this project: the image that was checked in the emulator, bit for
    /// bit, and the checksums by which it is recognised.
    #[test]
    fn the_vendors_file_gives_the_tested_image() {
        let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
            eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
            return;
        };
        let files = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        let files = files.filter(|p| p.extension().is_some_and(|e| e == "dat")).map(|p| std::fs::read(p).unwrap());
        let file = files.into_iter().find(|f| sha256(f) == VENDOR[1].sha256).expect("controller 1.10");
        let new = build(&file, &[&SWITCH_OFF]).unwrap();
        assert_eq!(sha256(&new), "6cf590bf4d4db75f00ef6ed29ca3786e9a87625cf2cac180e4f9e93ab4624172");
        assert_eq!(UpdateFile::parse(&new), Err(FileError::Unknown));
        for (set, _) in BUILDS {
            let sums: Vec<_> = UpdateFile::parse_with(&file, set).unwrap().blocks().iter().map(|b| b.sums).collect();
            let build = builds(CABLE, VERSION).into_iter().find(|b| b.functions == set).unwrap();
            assert!(build.blocks[..sums.len()].iter().map(|b| b.sums).eq(sums));
        }
    }
}
