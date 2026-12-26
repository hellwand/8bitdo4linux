//! Extra functions: our own changes to 8BitDo's controller firmware 1.10 (no I/O).
//!
//! Each function is a [`Module`]: the places in the running image that it changes, with the bytes that are there in the
//! original and the new ones, and its entry in a small directory. [`build`] puts any set of them into 8BitDo's file. It
//! takes only that file, so the result is always the same, and [`builds`](crate::firmware::builds) has its checksums.
//!
//! The directory is for people who look at an image. It proves nothing about the rest: what runs is only recognised by
//! the checksums of all blocks. All three were installed on one controller. [`SWITCH_OFF`] and [`HOME_LED`] work with
//! the cable and over Bluetooth **[V]**. Over 2.4 GHz the switch-off time works too **[V]**; of [`HOME_LED`] only version 1
//! was tried there. Of [`RINGS`] version 1 works with the cable and over 2.4 GHz, version 2 with the cable and over Bluetooth,
//! and version 3 with the cable: the star button through all effects, and the breathing with rainbow and comet **[V]**.
//! The breathing over Bluetooth and 2.4 GHz was not tried. Version 4 only ran in emulators.

use crate::firmware::{BANK, Target};

use super::{FileError, HEADER_LEN, Known, VENDOR, crc32, known, sha256, sum, word};

mod home_led;
mod rings;

/// The only version that they fit into: every place in it is another one in 1.09.
pub const VERSION: u16 = 110;

const RINGS_TRIED: &str = "Version 4 of the ring light was not tried on a controller yet. Versions 1 to 3 were installed on \
                           one controller. With version 3 and the cable, the star button went through all effects, and the \
                           breathing worked with rainbow and comet. The breathing over Bluetooth and 2.4 GHz was not tried.";

/// How far a set of functions was tried.
pub fn tried(set: &[&Module]) -> String {
    let new: Vec<_> = ALL.iter().filter(|m| set.contains(m) && m.has_older()).map(|m| m.title).collect();
    if new.is_empty() {
        return "This was installed on one controller and works with the cable, over 2.4 GHz and over Bluetooth."
            .to_owned();
    }
    let what = if !set.contains(&&RINGS) {
        "This was installed on one controller and works with the cable and over Bluetooth."
    } else if set.iter().all(|m| **m == RINGS) {
        RINGS_TRIED
    } else {
        &format!("{RINGS_TRIED} The other functions work with the cable and over Bluetooth.")
    };
    format!("{what} Over 2.4 GHz only version 1 of these was tried: {}.", new.join(", "))
}

/// For everybody who is about to install them.
pub fn warning(set: &[&Module]) -> String {
    format!(
        "With extra functions it is not 8BitDo's firmware any more, but 8BitDo's with changes of this project in it. {} \
         If the controller does not start with it, the way back is \"8bitdo4linux firmware recover\" from its bootloader, \
         which was not tried on a controller yet.",
        tried(set)
    )
}

/// A place in the running image.
#[derive(Debug, PartialEq, Eq)]
struct Change {
    address: u32,
    /// Empty: code of 8BitDo's, which is not repeated here. That it is the right one follows from the SHA-256 of the file.
    old: &'static [u8],
    new: &'static [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Module {
    /// For the command line and the socket.
    pub name: &'static str,
    /// For people.
    pub title: &'static str,
    /// Number and version in the directory, and where the code is (its first part).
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
        // The call. The comparison behind it stays.
        Change { address: 0xF3D0, old: &[], new: &[0xFB, 0x97, 0x36, 0x9E] },
    ],
};

/// The brightness of the Home LED, see [`crate::home_led`].
pub static HOME_LED: Module = Module {
    name: "home-led",
    title: "Home LED",
    entry: (2, 2, 0xB100),
    changes: &[
        Change { address: 0xB100, old: &[0; 256], new: &home_led::CODE },
        // The call every 200 ms, and the one before the controller switches off.
        Change { address: 0xF736, old: &[], new: &[0xFB, 0x97, 0xE3, 0x9C] },
        Change { address: 0xFBAC, old: &[], new: &[0xFB, 0x97, 0x09, 0x9B] },
    ],
};

/// Effects for the lights around the sticks, see [`crate::rings`].
pub static RINGS: Module = Module {
    name: "rings",
    title: "ring light",
    entry: (8, 4, 0xC000),
    changes: &[
        Change { address: 0xC000, old: &[0; 1268], new: &rings::CODE },
        Change { address: 0xCC00, old: &[0; 468], new: &rings::STAR },
        // The call in the main loop, and the one before each message to the second chip.
        Change { address: 0xD986, old: &[], new: &[0xFE, 0x97, 0x3B, 0x9B] },
        Change { address: 0xFD92, old: &[], new: &[0xFC, 0x97, 0x3F, 0x9B] },
        // Those for the star button: before the message with the buttons, and when the PC sets a lighting effect.
        Change { address: 0xD99C, old: &[], new: &[0xFF, 0x97, 0x30, 0x99] },
        Change { address: 0x11C7C, old: &[], new: &[0xFB, 0x97, 0x80, 0x98] },
    ],
};

/// Sorted by their number.
pub static ALL: [&Module; 3] = [&SWITCH_OFF, &HOME_LED, &RINGS];

impl Module {
    /// Offset of its settings in the sector for them, see [`crate::extra`]: 32 bytes for each number from 1 on.
    pub(crate) fn slot(&self) -> u8 {
        (self.entry.0 - 1) * 32
    }

    /// Is there an older version of it, see [`BUILDS_1`] to [`BUILDS_3`]?
    fn has_older(&self) -> bool {
        self.entry.1 > 1
    }
}

/// A tested file, and how it is recognised in a controller.
pub(crate) struct Pinned {
    pub functions: &'static [&'static Module],
    /// Of the file.
    sha256: &'static str,
    /// Address, CRC-16 and byte sum of the blocks that differ from the original.
    pub blocks: &'static [BlockSums],
}
type BlockSums = (u32, (u16, u32));

/// In every set with [`RINGS`].
const RINGS_CODE: BlockSums = (0xC000, (0x2F8C, 0x2992F));
const RINGS_CALLS: BlockSums = (0xD000, (0x76AE, 0x65B94));
const RINGS_PC: BlockSums = (0x11000, (0x7F4E, 0x68D59));

/// Every set of modules.
pub(crate) static BUILDS: [Pinned; 7] = [
    Pinned {
        functions: &[&SWITCH_OFF],
        sha256: "6cf590bf4d4db75f00ef6ed29ca3786e9a87625cf2cac180e4f9e93ab4624172",
        blocks: &[(0xB000, (0xD1AC, 0x16DA)), (0xF000, (0x5A95, 0x5CA91)), (0x1C000, (0x6EE7, 0x41FC5))],
    },
    Pinned {
        functions: &[&HOME_LED],
        sha256: "bce0dd07bda514633e6babdb9c5373f7b0a0090f50c153110d4efbb00e804eec",
        blocks: &[(0xB000, (0xBE02, 0x4C82)), (0xF000, (0x8561, 0x5CCE5)), (0x1C000, (0xA2C3, 0x41F23))],
    },
    Pinned {
        functions: &[&RINGS],
        sha256: "0f6af1977d9ed4f8b5775f1a49b9d55c9914b8cab0767a9b27b67ca2f3467529",
        blocks: &[
            (0xB000, (0xA7A9, 0x292)),
            RINGS_CODE,
            RINGS_CALLS,
            (0xF000, (0x1739, 0x5CA15)),
            RINGS_PC,
            (0x1C000, (0x81B0, 0x41F11)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED],
        sha256: "8db6691a4f8604010b0e597c8df6375e6191a5f62ec70ee4b2ddc0e6d2a9bfb7",
        blocks: &[(0xB000, (0x0408, 0x6197)), (0xF000, (0xC8DA, 0x5CEB1)), (0x1C000, (0xA57B, 0x41EE2))],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &RINGS],
        sha256: "20197c99ca88ffb1d7fb951aea617f7c5bc9f193cd2781b88e3cb3e6655e1ab3",
        blocks: &[
            (0xB000, (0x6F2B, 0x17A7)),
            RINGS_CODE,
            RINGS_CALLS,
            (0xF000, (0x5A82, 0x5CBE1)),
            RINGS_PC,
            (0x1C000, (0xBAC1, 0x41FB1)),
        ],
    },
    Pinned {
        functions: &[&HOME_LED, &RINGS],
        sha256: "a40f777f622c2aef06bde9181373ee0dd88cbca0d3145d86fe8655c1b69208d1",
        blocks: &[
            (0xB000, (0x0085, 0x4D4F)),
            RINGS_CODE,
            RINGS_CALLS,
            (0xF000, (0x8576, 0x5CE35)),
            RINGS_PC,
            (0x1C000, (0x8319, 0x41FCF)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED, &RINGS],
        sha256: "2a75bac284185bbd51c0e285ae9869272ee49b866c2f34345cd1193f13b6f2f2",
        blocks: &[
            (0xB000, (0x4B92, 0x6264)),
            RINGS_CODE,
            RINGS_CALLS,
            (0xF000, (0xC8CD, 0x5D001)),
            RINGS_PC,
            (0x1C000, (0xBDBA, 0x41E34)),
        ],
    },
];

/// The call in version 1 and 2 of [`RINGS`], which had only that one in this block.
const RINGS_CALL: BlockSums = (0xD000, (0xD2AC, 0x65B65));
const RINGS_CODE_3: BlockSums = (0xC000, (0x1026, 0x292AD));
const RINGS_CODE_2: BlockSums = (0xC000, (0x7FF6, 0x1ABB5));
const RINGS_CODE_1: BlockSums = (0xC000, (0x8661, 0x139D2));

/// The sets with version 3 of [`RINGS`], and version 2 of [`HOME_LED`]. They run on a controller, so they have to be
/// recognised, but nothing here makes them any more.
pub(crate) static BUILDS_3: [Pinned; 4] = [
    Pinned {
        functions: &[&RINGS],
        sha256: "1711e98fc9d28c29a9511b2df4141fbfa0a065bc8f2933615594d21eab1c2194",
        blocks: &[
            (0xB000, (0xC708, 0x291)),
            RINGS_CODE_3,
            RINGS_CALLS,
            (0xF000, (0xF2AA, 0x5CA0D)),
            RINGS_PC,
            (0x1C000, (0xA869, 0x42069)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &RINGS],
        sha256: "df2a7c806dcb2b3c1459a32fe9632a1fbe4f021df3fee8a8ff2e1a6d7a574160",
        blocks: &[
            (0xB000, (0x2D2C, 0x17A6)),
            RINGS_CODE_3,
            RINGS_CALLS,
            (0xF000, (0xBF11, 0x5CBD9)),
            RINGS_PC,
            (0x1C000, (0xDE5D, 0x42061)),
        ],
    },
    Pinned {
        functions: &[&HOME_LED, &RINGS],
        sha256: "5e667d7f363390d7cd8a93f6a60381bab9677735cd9e5e07d7733a7a4bf77a81",
        blocks: &[
            (0xB000, (0x4282, 0x4D4E)),
            RINGS_CODE_3,
            RINGS_CALLS,
            (0xF000, (0x60E5, 0x5CE2D)),
            RINGS_PC,
            (0x1C000, (0x870F, 0x4206D)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED, &RINGS],
        sha256: "9988cd5dfe7c6f77f51dd8471052514c6d4b422d2b35dfd3869faf5fadb1383e",
        blocks: &[
            (0xB000, (0x2B8B, 0x6263)),
            RINGS_CODE_3,
            RINGS_CALLS,
            (0xF000, (0x2D5E, 0x5CFF9)),
            RINGS_PC,
            (0x1C000, (0x0AA1, 0x41F84)),
        ],
    },
];

/// The same with version 2 of [`RINGS`].
pub(crate) static BUILDS_2: [Pinned; 4] = [
    Pinned {
        functions: &[&RINGS],
        sha256: "ea607f79961d38da659ee1cf24c6123a5e0923753d088676cff974e806ff0fa8",
        blocks: &[
            (0xB000, (0x4A84, 0x290)),
            RINGS_CODE_2,
            RINGS_CALL,
            (0xF000, (0x2814, 0x5C9F3)),
            (0x1C000, (0x3936, 0x420E9)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &RINGS],
        sha256: "9c6ca4557bada90f20c61498eb312336bff539b146ce5c831e6efd1ac3bad0a3",
        blocks: &[
            (0xB000, (0x4040, 0x17A5)),
            RINGS_CODE_2,
            RINGS_CALL,
            (0xF000, (0x65AF, 0x5CBBF)),
            (0x1C000, (0xB78D, 0x41F36)),
        ],
    },
    Pinned {
        functions: &[&HOME_LED, &RINGS],
        sha256: "8bacd41d3685c8e71f1d18a72fc58819a8608634a91aa42a69f1b1ea376e90c2",
        blocks: &[
            (0xB000, (0x2FEE, 0x4D4D)),
            RINGS_CODE_2,
            RINGS_CALL,
            (0xF000, (0xBA5B, 0x5CE13)),
            (0x1C000, (0x0B09, 0x41FD4)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED, &RINGS],
        sha256: "97837cc634060f536d6cf303d6773c2f63904c1589642df9c71dc7b006c4436f",
        blocks: &[
            (0xB000, (0xD0E2, 0x6262)),
            RINGS_CODE_2,
            RINGS_CALL,
            (0xF000, (0xF7E0, 0x5CFDF)),
            (0x1C000, (0x4827, 0x41FD0)),
        ],
    },
];

/// The same for version 1 of both. No set has one of them in version 1 and the other in a later one.
pub(crate) static BUILDS_1: [Pinned; 6] = [
    Pinned {
        functions: &[&HOME_LED],
        sha256: "6ec8fcc6f9efadf2e88ca5607dbd93ee02090d9eb583e33017d950633af6658c",
        blocks: &[(0xB000, (0x7EA0, 0x40CE)), (0xF000, (0x2D88, 0x5CDD6)), (0x1C000, (0x1E20, 0x42027))],
    },
    Pinned {
        functions: &[&RINGS],
        sha256: "d94c943ba7ce5ddf0944a2fecaa46ec14eb88a7233c7079f25be36c5099d9d1b",
        blocks: &[
            (0xB000, (0x9C13, 0x28F)),
            RINGS_CODE_1,
            RINGS_CALL,
            (0xF000, (0xE94A, 0x5CA76)),
            (0x1C000, (0x59A9, 0x42021)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED],
        sha256: "fbdf89cbced71af7181a9084b03ee143f1a0022c2d383b090a8b2b0ec5421fe4",
        blocks: &[(0xB000, (0xA589, 0x55E3)), (0xF000, (0x6033, 0x5CFA2)), (0x1C000, (0x82EA, 0x4206B))],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &RINGS],
        sha256: "82b3dedeb1046b964bf58911ce70ff550206bd23fc7f01b08f4a26dd5147687a",
        blocks: &[
            (0xB000, (0xF7F4, 0x17A4)),
            RINGS_CODE_1,
            RINGS_CALL,
            (0xF000, (0xA4F1, 0x5CC42)),
            (0x1C000, (0x2A60, 0x4207C)),
        ],
    },
    Pinned {
        functions: &[&HOME_LED, &RINGS],
        sha256: "d56d3cd50e1429f61c90105cc40b272ffcd76031a608d2e316a0fc9e0c471f0d",
        blocks: &[
            (0xB000, (0x58F8, 0x4198)),
            RINGS_CODE_1,
            RINGS_CALL,
            (0xF000, (0xD3EC, 0x5CF87)),
            (0x1C000, (0x2EDD, 0x41F4C)),
        ],
    },
    Pinned {
        functions: &[&SWITCH_OFF, &HOME_LED, &RINGS],
        sha256: "93da69c9c2634aa5dba6f948b8a865344c7068bc7327f761147d45e3c04c9636",
        blocks: &[
            (0xB000, (0x3CDB, 0x56AD)),
            RINGS_CODE_1,
            RINGS_CALL,
            (0xF000, (0x9E57, 0x5D153)),
            (0x1C000, (0x960E, 0x41ED9)),
        ],
    },
];

/// The sets with the versions that [`build`] puts in, see [`Contents::release`].
pub const RELEASE: u8 = 4;

/// All sets that are known, with their release, the current ones first.
pub(crate) fn releases() -> impl Iterator<Item = (u8, &'static Pinned)> {
    let of = |release, sets: &'static [Pinned]| sets.iter().map(move |p| (release, p));
    of(RELEASE, &BUILDS).chain(of(3, &BUILDS_3)).chain(of(2, &BUILDS_2)).chain(of(1, &BUILDS_1))
}

/// What is in a firmware that we know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Contents {
    /// None in the original.
    pub functions: &'static [&'static Module],
    /// The functions were released together. Each is there in the newest version that it had up to this release, and its
    /// versions are counted the same way: in release 2, [`SWITCH_OFF`] is in version 1 and the others in version 2.
    pub release: u8,
}

impl Contents {
    /// What [`build`] makes of `functions`.
    pub fn current(functions: &'static [&'static Module]) -> Contents {
        Contents { functions, release: if functions.is_empty() { 0 } else { RELEASE } }
    }

    /// The version in which `m` is there, 0 if it is not.
    pub fn version(self, m: &Module) -> u8 {
        if self.functions.contains(&m) { m.entry.1.min(self.release) } else { 0 }
    }

    /// The functions that are there in an older version than the one that [`build`] puts in.
    pub fn outdated(self) -> impl Iterator<Item = &'static Module> {
        self.functions.iter().copied().filter(move |m| self.version(m) < m.entry.1)
    }

    pub fn is_outdated(self) -> bool {
        self.outdated().next().is_some()
    }

    /// As the function [`suffix`], and which of them are older.
    pub fn suffix(self) -> String {
        let old: Vec<_> = self.outdated().collect();
        titles(self.functions.iter().map(|m| m.title.to_owned() + if old.contains(m) { OLDER } else { "" }))
    }
}

/// Behind the title of a function that is there in an older version.
pub const OLDER: &str = " (older version)";

pub fn by_name(name: &str) -> Option<&'static Module> {
    ALL.into_iter().find(|m| m.name == name)
}

/// What to say behind the version: " with extra functions: switch-off time", or nothing without any.
pub fn suffix(functions: &[&Module]) -> String {
    titles(functions.iter().map(|m| m.title.to_owned()))
}

fn titles(titles: impl Iterator<Item = String>) -> String {
    let titles: Vec<_> = titles.collect();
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
/// is the file as it is, of every version. Nothing comes out that is not one of the tested files.
pub fn build(file: &[u8], set: &[&'static Module]) -> Result<Vec<u8>, FileError> {
    let new = build_as(file, &VENDOR, set)?;
    let of_set = |b: &&Pinned| ALL.iter().all(|m| set.contains(m) == b.functions.contains(m));
    let tested = BUILDS.iter().find(of_set).is_none_or(|b| b.sha256 == sha256(&new));
    if tested { Ok(new) } else { Err(FileError::NotTested) }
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
        let place = image.get_mut(at..at + new.len()).filter(|p| old.is_empty() || *p == old);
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
    fn the_bytes_are_the_tested_ones() {
        let all: Vec<u8> =
            SWITCH_OFF.changes.iter().flat_map(|c| [&c.address.to_le_bytes(), c.old, c.new].concat()).collect();
        assert_eq!(sha256(&all), "3c44780e3f89c9da936ac9d5b61c4c6db12b69a7ab19067baa6cc8d36e283ade");
        assert_eq!(directory(&[&SWITCH_OFF]), *b"8B4L-FW\0\x01\x01\0\0\x01\x01\x40\xB0");
        let all = b"8B4L-FW\0\x01\x03\0\0\x01\x01\x40\xB0\x02\x02\x00\xB1\x08\x04\x00\xC0";
        assert_eq!(directory(&ALL), *all);
        // The code of the others, as the assembler gave it.
        assert_eq!(sha256(&home_led::CODE), "b6a05aa7ad44a131917009e66f797cea6f281b0026b3ad8098ddf867a32d6404");
        assert_eq!(sha256(&rings::CODE), "5201588ff0853a4bcc66c87a8bd04fb8c2e5b9fe7598f177dd33d50efab703f6");
        assert_eq!(sha256(&rings::STAR), "36d0345dec5f5e719687cc2c3828ce84509e81c172e12121b44a01ab9e38fb79");
    }

    /// Why: the code has the standard of each effect too, for one that the star button chose. If the two differ, the app shows
    /// other colours than the controller.
    #[test]
    fn the_code_has_the_same_standards() {
        use crate::rings::{Kind, Rings};
        let records = Kind::ALL.map(|k| Rings::standard(k).record());
        // Both colours, the speed and 0.
        let looks: Vec<u8> = records.iter().flat_map(|r| [&r[8..14], &[r[5], 0]].concat()).collect();
        assert_eq!(rings::CODE.windows(looks.len()).filter(|w| *w == looks).count(), 1);
    }

    /// Two in one place would break each other, and one in the place of a sum or of the directory the whole image.
    #[test]
    fn no_two_modules_share_a_place() {
        let (file, _) = made_up(VERSION);
        let len = word(&file[HEADER_LEN..], 0x18).unwrap() + BANK;
        // The header, the whole directory with 8 entries, the two sums, and all that is not the main image.
        let mut taken = vec![(0, BANK + 0x40), (DIRECTORY, DIRECTORY + 44), (len - 4, u32::MAX)];
        for m in ALL {
            assert!(
                m.changes.iter().all(|c| [0, c.new.len()].contains(&c.old.len()) && !c.new.is_empty()),
                "{}",
                m.name
            );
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
        let sets = (1usize..1 << ALL.len()).map(|bits| {
            ALL.into_iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, m)| m).collect::<Vec<_>>()
        });
        // The older ones run on a controller: called modified, they could only be replaced by force.
        let with = |which: fn(&Module) -> bool| sets.clone().filter(move |s| s.iter().any(|m| which(m)));
        let older = with(|m| m.entry.1 >= 4).map(|s| (s, &BUILDS_3[..]));
        let older = older.chain(with(|m| m.entry.1 >= 3).map(|s| (s, &BUILDS_2[..])));
        let older = older.chain(with(Module::has_older).map(|s| (s, &BUILDS_1[..])));
        assert_eq!(BUILDS_1.len() + BUILDS_2.len() + BUILDS_3.len(), older.clone().count());
        for (set, list) in sets.clone().map(|s| (s, &BUILDS[..])).chain(older) {
            let Pinned { blocks, .. } = list.iter().find(|b| b.functions == set).expect("a build for every set");
            let original = original(CABLE, VERSION).unwrap();
            // A block that is changed but has no other checksums would never be missed. Version 1 and 2 had less in it.
            let current = [&BUILDS[..], &BUILDS_3].iter().any(|l| std::ptr::eq(list, *l));
            let places = set.iter().flat_map(|m| m.changes).map(|c| c.address & !0xFFF);
            let places = places.filter(|at| current || *at != 0x11000);
            for at in places.chain([DIRECTORY]) {
                assert!(blocks.iter().any(|(a, _)| *a == at), "{at:#x}");
            }
            for (at, sums) in *blocks {
                assert!(original.iter().any(|b| b.address == *at && b.sums != *sums), "{at:#x}");
            }
        }
        let all = builds(CABLE, VERSION);
        assert!(all.len() == 22 && all[0].has == Contents::default());
        // Two with the same checksums could not be told apart.
        assert!(all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| a.blocks != b.blocks && a.has != b.has)));
        assert!(all[0].blocks == original(CABLE, VERSION).unwrap());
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

    /// The directory is the same whoever names the functions in whatever order, or the checksums would differ. And every
    /// set is only the sum of its functions: none of them changes a byte of another one.
    #[test]
    fn every_set_is_the_sum_of_its_functions_in_any_order() {
        let (file, known) = made_up(VERSION);
        let make = |set: &[&'static Module]| build_as(&file, &known, set).unwrap();
        let new = make(&[&RINGS, &HOME_LED, &SWITCH_OFF]);
        assert_eq!(new, make(&[&SWITCH_OFF, &HOME_LED, &RINGS, &HOME_LED]));
        assert_eq!(make(&[&RINGS, &HOME_LED]), make(&[&HOME_LED, &RINGS]));
        let len = word(&file[HEADER_LEN..], 0x18).unwrap() + BANK;
        let own = |at: u32| (DIRECTORY..DIRECTORY + 44).contains(&at) || (len - 4..len + 4).contains(&at);
        for Pinned { functions, .. } in &BUILDS {
            let alone: Vec<_> = functions.iter().flat_map(|m| changed(&file, &make(&[m]))).collect();
            let mut alone: Vec<_> = alone.into_iter().filter(|at| !own(*at)).collect();
            alone.sort_unstable();
            let together: Vec<_> = changed(&file, &make(functions)).into_iter().filter(|at| !own(*at)).collect();
            assert_eq!(alone, together, "{functions:?}");
        }
    }

    /// Why: only what is newer in the file is an update, and version 2 of the Home LED is not older because the ring light
    /// next to it is.
    #[test]
    fn only_a_function_with_a_newer_version_is_older() {
        let titles = |release| {
            let has = Contents { functions: &ALL, release };
            (ALL.map(|m| has.version(m)), has.outdated().map(|m| m.name).collect::<Vec<_>>())
        };
        assert_eq!(titles(1), ([1, 1, 1], vec!["home-led", "rings"]));
        assert_eq!(titles(2), ([1, 2, 2], vec!["rings"]));
        assert_eq!(titles(3), ([1, 2, 3], vec!["rings"]));
        assert_eq!(titles(4), ([1, 2, 4], vec![]));
        assert_eq!(Contents { functions: &ALL, release: 4 }, Contents::current(&ALL));
        assert_eq!(Contents::current(BUILDS[1].functions).version(&RINGS), 0);
        let text = Contents { functions: &ALL, release: 2 }.suffix();
        assert_eq!(text, " with extra functions: switch-off time, Home LED, ring light (older version)");
    }

    /// Who installs it has to hear what was not tried, also if it is only one of several.
    #[test]
    fn what_was_not_tried_is_said() {
        assert!(!tried(&[&SWITCH_OFF]).contains("version 1"), "its bytes are the ones that were installed");
        for Pinned { functions, .. } in &BUILDS[1..] {
            let text = warning(functions);
            let (_, only) = text.split_once("Over 2.4 GHz only version 1 of these was tried").expect(&text);
            assert!(functions.iter().all(|m| only.contains(m.title) == m.has_older()), "{text}");
            let rings = functions.contains(&&RINGS);
            assert_eq!(text.contains("Version 4 of the ring light was not tried on a controller yet"), rings, "{text}");
            assert_eq!(text.contains("breathing over Bluetooth and 2.4 GHz was not tried"), rings, "{text}");
            assert_eq!(text.contains("The other functions work"), rings && functions.len() > 1, "{text}");
        }
        assert!(
            BUILDS.iter().all(|b| warning(b.functions).contains("recover\" from its bootloader, which was not tried"))
        );
        // Named in any order and twice, as `--with` allows it.
        assert_eq!(tried(&[&RINGS, &HOME_LED, &SWITCH_OFF, &RINGS]), tried(&ALL));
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
        // Behind the hash: one wrong byte in any place that has to be empty.
        for (address, len) in [(0xB000, 16), (0xB040, 80)] {
            for at in address..address + len {
                let mut bad = file.clone();
                bad[(at - BANK) as usize + HEADER_LEN] ^= 1;
                let known = [Known { target: CABLE, version: VERSION, sha256: sha256(&bad).leak() }];
                assert!(matches!(build_as(&bad, &known, &[&SWITCH_OFF]), Err(FileError::Invalid(_))), "{at:#x}");
            }
        }
    }

    /// With the vendor's file, which is not part of this project: the images that were checked in the emulator, bit for
    /// bit, and the checksums by which they are recognised.
    #[test]
    fn the_vendors_file_gives_the_tested_images() {
        let Some(dir) = std::env::var_os("EIGHTBITDO4LINUX_FIRMWARE_DIR") else {
            eprintln!("skipped: EIGHTBITDO4LINUX_FIRMWARE_DIR is not set");
            return;
        };
        let files = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path());
        let files = files.filter(|p| p.extension().is_some_and(|e| e == "dat")).map(|p| std::fs::read(p).unwrap());
        let file = files.into_iter().find(|f| sha256(f) == VENDOR[1].sha256).expect("controller 1.10");
        for Pinned { functions, sha256, .. } in &BUILDS {
            let new = build(&file, functions).unwrap();
            assert_eq!(super::sha256(&new), *sha256, "{functions:?}");
            assert_eq!(UpdateFile::parse(&new), Err(FileError::Unknown));
            let sums: Vec<_> =
                UpdateFile::parse_with(&file, functions).unwrap().blocks().iter().map(|b| b.sums).collect();
            let has = Contents::current(functions);
            let build = builds(CABLE, VERSION).into_iter().find(|b| b.has == has).unwrap();
            assert!(build.blocks[..sums.len()].iter().map(|b| b.sums).eq(sums));
        }
        // Those of the older versions, which only an older state of this project makes, in folders of their own. They are
        // refused as a file.
        for (release, sets) in [(1, &BUILDS_1[..]), (2, &BUILDS_2), (3, &BUILDS_3)] {
            let old = std::fs::read_dir(std::path::Path::new(&dir).join(format!("version-{release}")));
            let files: Vec<_> = old.into_iter().flatten().map(|e| std::fs::read(e.unwrap().path()).unwrap()).collect();
            let mut seen = 0;
            for Pinned { functions, sha256, .. } in sets {
                let Some(old) = files.iter().find(|f| super::sha256(f) == *sha256) else { continue };
                assert_eq!(UpdateFile::parse(old), Err(FileError::Unknown));
                let has = Contents { functions, release };
                let build = builds(CABLE, VERSION).into_iter().find(|b| b.has == has).unwrap();
                for b in &build.blocks[..build.blocks.len() - 1] {
                    let at = (b.address - BANK) as usize + HEADER_LEN;
                    let data = &old[at..at + b.len as usize];
                    assert_eq!((crate::crc16_modbus(data), sum(data)), b.sums, "{functions:?}: {:#x}", b.address);
                }
                seen += 1;
            }
            eprintln!("{seen} of {} files of version {release} were there and checked", sets.len());
        }
    }
}
