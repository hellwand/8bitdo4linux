//! Typed model of the Ultimate 2 configuration object (1592 bytes, three profile slots).
//!
//! Layout source: `protocol-from-code.md` section 2 (struct `custom_config_record_t_u2`),
//! verified against five real device images. Labels: **[V]** verified in code and/or images,
//! **[H]** hypothesis, **[?]** unknown.
//!
//! Lossless by construction: [`Config`] keeps the raw image and [`Config::to_bytes`] writes the
//! typed fields over it, so padding and bytes with unknown meaning survive a parse/serialize
//! round trip unchanged (also for the 0xFF areas of never-written slots).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Size of the whole object in bytes (0x638).
pub const OBJECT_LEN: usize = 1592;
/// Number of profile slots stored in the object.
pub const SLOT_COUNT: usize = 3;
/// Macro binding records per slot.
pub const MACROS_PER_SLOT: usize = 4;
/// Mapping entries per slot (indices 0..=21 are used by the Ultimate 2).
pub const BUTTON_COUNT: usize = 22;
/// Per-LED colours in the "custom" LED record.
pub const LED_COUNT: usize = 24;

/// `flag` value of a valid record (bytes `11 09 20 20`). [V]
pub const ENABLE_FLAG: u32 = 0x2020_0911;
/// `flag` value of a record that exists but is switched off (bytes `00 00 19 20`). [V]
pub const NOT_ENABLE_FLAG: u32 = 0x2019_0000;

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().expect("2 bytes"))
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

/// Defines a lossless enum over a raw integer: known values get names, everything else is
/// kept in `Other(raw)` so unknown values survive a round trip.
macro_rules! raw_enum {
    ($(#[$m:meta])* $name:ident : $ty:ty { $($(#[$vm:meta])* $var:ident = $val:expr),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vm])* $var,)+
            /// A value without a known name.
            Other($ty),
        }
        impl $name {
            /// Maps a raw value to its name (or `Other`).
            pub fn from_raw(v: $ty) -> Self {
                match v { $($val => Self::$var,)+ _ => Self::Other(v) }
            }
            /// The raw value written to the device.
            pub const fn raw(self) -> $ty {
                match self { $(Self::$var => $val,)+ Self::Other(v) => v }
            }
        }
    };
}

raw_enum! {
    /// Platform bank (`gamepad_mode`, header offset 16; selected with command `14`). [V]
    GamepadMode: u16 {
        Switch = 0,
        /// Bank 1: transport switch on Bluetooth. The Vibration tab is hidden in this bank.
        Android = 1,
        /// Bank 3: transport switch on 2.4 GHz/USB.
        Windows = 3,
    }
}

raw_enum! {
    /// Output mask of a mapping entry (what a physical input is mapped to). [V values from
    /// `BasicAdvanceUIData.cs`; names follow the app]. `0` disables the input.
    ///
    /// The names are the ones printed on the controller: `0x2000` comes out as A, `0x1000` as B,
    /// `0x10` as X, `0x20` as Y, in mappings and in macro steps [V, evdev]. (The vendor app's
    /// table for deleted profiles has them crossed.)
    /// **[?]** Turbo and Swap targets: values are known, firmware behaviour is not.
    Output: u32 {
        Disabled = 0,
        Start = 0x1,
        L3 = 0x2,
        R3 = 0x4,
        Select = 0x8,
        X = 0x10,
        Y = 0x20,
        Right = 0x40,
        Left = 0x80,
        Down = 0x100,
        Up = 0x200,
        Lb = 0x400,
        Rb = 0x800,
        B = 0x1000,
        A = 0x2000,
        Lt = 0x4000,
        Rt = 0x8000,
        Share = 0x1_0000,
        Home = 0x2_0000,
        /// [?] Bluetooth connect button.
        BtCon = 0x4_0000,
        LeftStickLeft = 0x8_0000,
        /// Also named "P5" in the app. [?]
        LeftStickUp = 0x10_0000,
        /// Back button P3 (L4).
        P3 = 0x20_0000,
        Screenshot = 0x40_0000,
        /// Single turbo. [H]
        TurboSingle = 0x80_0000,
        /// Auto turbo. [H]
        TurboAuto = 0x100_0000,
        /// Right back paddle.
        P1 = 0x200_0000,
        /// Left back paddle.
        P2 = 0x400_0000,
        /// [?]
        Swap = 0x800_0000,
        RightStickUp = 0x0800_0001,
        RightStickDown = 0x0800_0002,
        RightStickLeft = 0x0800_0004,
        RightStickRight = 0x0800_0008,
        LeftStickRight = 0x1000_0000,
        LeftStickDown = 0x2000_0000,
        /// [H] R4.
        P4 = 0x4000_0000,
    }
}

impl Output {
    /// The outputs with a bit of their own, in the order in which a combination is shown.
    const BITS: [Output; 31] = [
        Output::A,
        Output::B,
        Output::X,
        Output::Y,
        Output::Lb,
        Output::Rb,
        Output::Lt,
        Output::Rt,
        Output::L3,
        Output::R3,
        Output::Select,
        Output::Start,
        Output::Share,
        Output::Home,
        Output::Up,
        Output::Down,
        Output::Left,
        Output::Right,
        Output::P1,
        Output::P2,
        Output::P3,
        Output::P4,
        Output::Screenshot,
        Output::TurboSingle,
        Output::TurboAuto,
        Output::LeftStickUp,
        Output::LeftStickDown,
        Output::LeftStickLeft,
        Output::LeftStickRight,
        Output::Swap,
        Output::BtCon,
    ];

    /// What a value is made of. One with a name is itself; a combination, which is stored as `Other`,
    /// gives the output of each bit, and what is left without a name as a last `Other`. A button with a
    /// combination presses all of them [V code, firmware 1.10].
    pub fn parts(self) -> Vec<Output> {
        let raw = match Output::from_raw(self.raw()) {
            Output::Other(v) => v,
            named => return vec![named],
        };
        let mut parts: Vec<Output> = Self::BITS.into_iter().filter(|o| raw & o.raw() != 0).collect();
        let rest = parts.iter().fold(raw, |r, o| r & !o.raw());
        if rest != 0 {
            parts.push(Output::Other(rest));
        }
        parts
    }
}

raw_enum! {
    /// Motion (six-axis) target. [V]
    MotionTarget: u8 {
        Off = 0,
        RightStick = 1,
        LeftStick = 2,
    }
}

raw_enum! {
    /// How the motion enable button acts. [V]
    MotionMethod: u8 {
        None = 0,
        Hold = 1,
        /// Press once to toggle.
        Toggle = 2,
    }
}

raw_enum! {
    /// LED effect (command `40`/`41`). [V from the app code; Hotwheel confirmed by capture as 3]
    LedEffect: u8 {
        Dynamic = 2,
        /// The app's "Fire Ring".
        Hotwheel = 3,
        /// Per-LED colours (`single` record).
        Custom = 4,
        /// Off, as the vendor app stores it. Written as 6, see `commands::led_effect_set`; both are read as `Off`.
        Off = 5,
    }
}

/// The 22 physical inputs of the mapping table, index order of the app. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Button {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    L3,
    R3,
    Select,
    Start,
    Share,
    Home,
    Up,
    Down,
    Left,
    Right,
    /// Right back paddle ("PR" in the capture). [V]
    P1,
    /// Left back paddle ("PL" in the capture). [V]
    P2,
    /// L4. [H] (motion button "L4" stores the P3 mask)
    P3,
    /// R4. [H]
    P4,
}

impl Button {
    /// All inputs in table order.
    pub const ALL: [Button; BUTTON_COUNT] = [
        Button::A,
        Button::B,
        Button::X,
        Button::Y,
        Button::Lb,
        Button::Rb,
        Button::Lt,
        Button::Rt,
        Button::L3,
        Button::R3,
        Button::Select,
        Button::Start,
        Button::Share,
        Button::Home,
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
        Button::P1,
        Button::P2,
        Button::P3,
        Button::P4,
    ];

    /// Index into the mapping table.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&b| b == self).expect("in ALL")
    }
}

/// A record or slot marker: [`ENABLE_FLAG`], [`NOT_ENABLE_FLAG`], 0 (deleted) or 0xFFFFFFFF (never written).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Marker(pub u32);

/// Interpretation of a [`Marker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerState {
    Enabled,
    NotEnabled,
    /// Written as 0 by "delete slot".
    Deleted,
    /// 0xFFFFFFFF: never written.
    Blank,
    Other(u32),
}

impl Marker {
    pub const ENABLED: Marker = Marker(ENABLE_FLAG);
    pub const NOT_ENABLED: Marker = Marker(NOT_ENABLE_FLAG);
    pub const DELETED: Marker = Marker(0);
    pub const BLANK: Marker = Marker(0xFFFF_FFFF);

    pub fn state(self) -> MarkerState {
        match self.0 {
            ENABLE_FLAG => MarkerState::Enabled,
            NOT_ENABLE_FLAG => MarkerState::NotEnabled,
            0 => MarkerState::Deleted,
            0xFFFF_FFFF => MarkerState::Blank,
            v => MarkerState::Other(v),
        }
    }
    pub fn is_enabled(self) -> bool {
        self.0 == ENABLE_FLAG
    }
}

/// Colour as stored: u32 `0x00RRGGBB` little-endian, i.e. wire bytes `BB GG RR 00`. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Colour(pub u32);

impl Colour {
    pub fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Colour(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
    }
    pub fn rgb(self) -> (u8, u8, u8) {
        ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8)
    }
}

/// UTF-16BE name field of 32 bytes (max 16 characters, zero padded). Never-written slots hold 0xFF.
/// Serialises as `Option<String>` (`None` = no valid text).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Name(pub [u8; 32]);

/// The name does not fit the 32-byte field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameTooLong;

impl fmt::Display for NameTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "name longer than 16 UTF-16 code units")
    }
}
impl std::error::Error for NameTooLong {}

impl Name {
    /// Blank field (all 0xFF, as in a never-written slot).
    pub const BLANK: Name = Name([0xFF; 32]);

    /// Encodes `s` (at most 16 UTF-16 units).
    pub fn new(s: &str) -> Result<Name, NameTooLong> {
        let units: Vec<u16> = s.encode_utf16().collect();
        if units.len() > 16 {
            return Err(NameTooLong);
        }
        let mut b = [0u8; 32];
        for (i, u) in units.iter().enumerate() {
            b[2 * i..2 * i + 2].copy_from_slice(&u.to_be_bytes());
        }
        Ok(Name(b))
    }

    /// Text up to the first NUL unit; `None` if the field holds no valid UTF-16 (e.g. blank 0xFF).
    pub fn text(&self) -> Option<String> {
        let units: Vec<u16> =
            self.0.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).take_while(|&u| u != 0).collect();
        // 0xFFFF is the blank fill of a never-written slot, not text.
        if units.contains(&0xFFFF) {
            return None;
        }
        String::from_utf16(&units).ok()
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.text() {
            Some(t) => write!(f, "Name({t:?})"),
            None => write!(f, "Name(<invalid>)"),
        }
    }
}

impl Serialize for Name {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.text().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Option::<String>::deserialize(d)? {
            Some(t) => Name::new(&t).map_err(serde::de::Error::custom),
            None => Ok(Name::BLANK),
        }
    }
}

/// Offsets of the per-slot records inside the object. Slot `s` of a record sits at
/// `base + s * size`. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecordKind {
    /// 32-byte name at 20 + 32s (the slot marker is separate, at 4s).
    Name,
    Rumble,
    Sticks,
    Triggers,
    Special,
    MapKey,
    MacroFun,
    XRumble,
    Motion,
    Dynamic,
    Hotwheel,
    Single,
}

impl RecordKind {
    pub fn base(self) -> usize {
        match self {
            Self::Name => 20,
            Self::Rumble => 116,
            Self::Sticks => 152,
            Self::Triggers => 176,
            Self::Special => 200,
            Self::MapKey => 224,
            Self::MacroFun => 500,
            Self::XRumble => 1148,
            Self::Motion => 1172,
            Self::Dynamic => 1208,
            Self::Hotwheel => 1244,
            Self::Single => 1292,
        }
    }
    pub fn size(self) -> usize {
        match self {
            Self::Name => 32,
            Self::Rumble => 12,
            Self::Sticks | Self::Triggers | Self::Special | Self::XRumble => 8,
            Self::MapKey => 92,
            Self::MacroFun => 216,
            Self::Motion | Self::Dynamic => 12,
            Self::Hotwheel => 16,
            Self::Single => 100,
        }
    }
    /// Byte offset of this record for `slot` (0..3).
    pub fn offset(self, slot: usize) -> usize {
        self.base() + slot * self.size()
    }
}

/// Offset of the slot marker `flag[s]`.
pub fn slot_marker_offset(slot: usize) -> usize {
    4 * slot
}
/// Offset of `crc_value` (app-side CRC; the firmware does not check it [H strong]).
pub const CRC_OFFSET: usize = 12;
/// Offset of `gamepad_mode`.
pub const MODE_OFFSET: usize = 16;
/// Offset of `cur_slot`.
pub const CUR_SLOT_OFFSET: usize = 18;

/// Vibration motors of the legacy rumble record (offset 116+12s). Values are `level / 5`. [V]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rumble {
    pub marker: Marker,
    /// Left motor, 0.0..=1.0 (UI level 0..=5).
    pub left: f32,
    /// Right motor, 0.0..=1.0.
    pub right: f32,
}

impl Rumble {
    /// UI level (0..=5) to the stored float.
    pub fn level_to_value(level: u8) -> f32 {
        f32::from(level.min(5)) / 5.0
    }
    /// Stored float to UI level (0..=5).
    pub fn value_to_level(v: f32) -> u8 {
        (v * 5.0).round().clamp(0.0, 5.0) as u8
    }
}

/// Stick ranges (offset 152+8s). Scale 0..=128 = 0..100 % of the radius. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sticks {
    pub marker: Marker,
    /// Inner dead zone of the left stick.
    pub left_start: u8,
    /// Outer limit of the left stick.
    pub left_end: u8,
    pub right_start: u8,
    pub right_end: u8,
}

/// Trigger ranges (offset 176+8s), 0..=255. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Triggers {
    pub marker: Marker,
    pub lt_start: u8,
    pub lt_end: u8,
    pub rt_start: u8,
    pub rt_end: u8,
}

/// Bits of [`Special::features`].
pub mod feature {
    /// Invert left stick X. [V capture]
    pub const INVERT_LEFT_X: u32 = 0x1;
    /// Invert left stick Y. [H]
    pub const INVERT_LEFT_Y: u32 = 0x2;
    /// Invert right stick X. [H]
    pub const INVERT_RIGHT_X: u32 = 0x4;
    /// Invert right stick Y. [V capture]
    pub const INVERT_RIGHT_Y: u32 = 0x8;
    /// Swap left/right stick. [V code]
    pub const SWAP_STICKS: u32 = 0x10;
    /// Swap LT/RT. [V capture]
    pub const SWAP_TRIGGERS: u32 = 0x80;
    /// Exchanges the left stick and the D-pad. [V] The vendor app switches [`SWAP_STICKS`] and the inversion
    /// of the left stick off with it, and the other way round. [V code, firmware 1.10]
    pub const STICK_AS_DPAD: u32 = 0x100;
    /// Trigger "Android" mode. [H]
    pub const ANDROID_TRIGGER: u32 = 0x200;
    /// Right stick as triggers. [H]
    pub const RS_AS_TRIGGERS: u32 = 0x400;
    /// [?] motion enhance.
    pub const MOTION_ENHANCE: u32 = 0x800;
    /// [?] dead-zone option.
    pub const DEADZONE: u32 = 0x1000;
    /// [H] four-way stick.
    pub const FOUR_WAY: u32 = 0x2000;
    /// [?] trigger sleep.
    pub const TRIGGER_SLEEP: u32 = 0x4000;
    /// Vibration option; cleared by "clear rumble". The firmware (1.10) never looks at it. [V code]
    pub const VIBRATION: u32 = 0x8000;
}

/// Feature switches (offset 200+8s); bit meanings in [`feature`]. Unknown bits are preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Special {
    pub marker: Marker,
    pub features: u32,
}

impl Special {
    pub fn has(&self, mask: u32) -> bool {
        self.features & mask == mask
    }
    pub fn set(&mut self, mask: u32, on: bool) {
        if on {
            self.features |= mask;
        } else {
            self.features &= !mask;
        }
    }
}

/// Button mapping (offset 224+92s): one output per physical input. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonMap {
    pub marker: Marker,
    pub outputs: [Output; BUTTON_COUNT],
}

impl ButtonMap {
    pub fn get(&self, b: Button) -> Output {
        self.outputs[b.index()]
    }
    pub fn set(&mut self, b: Button, o: Output) {
        self.outputs[b.index()] = o;
    }
    /// Byte offset of entry `b` for `slot` inside the object (the unit of the per-entry partial write).
    pub fn entry_offset(slot: usize, b: Button) -> usize {
        RecordKind::MapKey.offset(slot) + 4 + 4 * b.index()
    }
}

/// Macro binding (52 bytes at 508+216s+52j). The steps live in a separate flash area. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroRecord {
    pub name: Name,
    /// Equals the profile `gamepad_mode`.
    pub gamepad_mode: u8,
    pub special_flag: u8,
    /// Number of 10-byte steps (app limit 200).
    pub max_steps: u16,
    /// `j * 4096`, address of the step block.
    pub offset: u16,
    /// Button that triggers the macro (output mask); `Disabled`: kept, but nothing starts it.
    pub key_map: Output,
    /// How often it plays per press, or without end ([`is_endless`]).
    pub cycles_num: u32,
    pub interval_ms: u32,
}

/// [`MacroRecord::cycles_num`] of a macro that repeats without end, as the vendor app writes it.
pub const ENDLESS: u32 = u32::MAX;

/// Whether a macro with this number of cycles repeats without end. The firmware counts in one byte, so
/// that is every number but 1..=255. [V code, firmware 1.10]
pub fn is_endless(cycles: u32) -> bool {
    !(1..=255).contains(&cycles)
}

/// To be shown before profiles are written while [`MacroBindings::any_endless`]: the macro may be playing.
pub const STOP_ENDLESS: &str =
    "One of the macros repeats without end. If it is playing now, press its button again to stop it first.";

impl MacroRecord {
    /// A record without a macro.
    pub const UNUSED: MacroRecord = MacroRecord {
        name: Name([0; 32]),
        gamepad_mode: 0,
        special_flag: 0,
        max_steps: 0,
        offset: 0,
        key_map: Output::Disabled,
        cycles_num: 0,
        interval_ms: 0,
    };

    pub fn is_used(&self) -> bool {
        self.max_steps > 0 && self.max_steps != 0xFFFF
    }

    /// Stands in for a macro while its steps are written, and stays there if that breaks off (see
    /// [`crate::macros::upload_plan`]). Without a button and without steps the firmware never plays it;
    /// a record that was cleared has no cycles either. If hiding a macro broke off between two packets, its
    /// button is still there, and does nothing.
    pub fn is_incomplete(&self) -> bool {
        self.max_steps == 0 && (self.key_map != Output::Disabled || self.cycles_num != 0)
    }

    /// The same macro without steps and without a button: [`MacroRecord::is_incomplete`].
    pub fn hidden(self) -> MacroRecord {
        // 0 cycles would make this look like a cleared record. It must stay a macro without end: if this
        // record is what is left, the macro is written again with its number.
        let cycles_num = if self.cycles_num == 0 { ENDLESS } else { self.cycles_num };
        MacroRecord { max_steps: 0, key_map: Output::Disabled, cycles_num, ..self }
    }
}

/// Size of one [`MacroRecord`] on the wire.
pub const MACRO_RECORD_LEN: usize = 52;

/// Macro binding table (offset 500+216s). The app only reads macros if `marker` is enabled. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroBindings {
    pub marker: Marker,
    /// The firmware looks at this many records from the first one, so it has to reach the last used
    /// one ([`MacroBindings::tidy`]). Not the number of macros: that is [`MacroBindings::used`].
    pub total_cnt: u8,
    pub records: [MacroRecord; MACROS_PER_SLOT],
}

impl MacroBindings {
    /// Byte offset of the name of record `j` for `slot` (unit of the macro-name partial write, 32 bytes).
    pub fn name_offset(slot: usize, j: usize) -> usize {
        RecordKind::MacroFun.offset(slot) + 8 + MACRO_RECORD_LEN * j
    }

    /// The macros with their index.
    pub fn used(&self) -> Vec<(usize, &MacroRecord)> {
        if !self.marker.is_enabled() {
            return Vec::new();
        }
        self.records.iter().enumerate().filter(|(_, r)| r.is_used()).collect()
    }

    /// Whether one of the macros repeats without end.
    pub fn any_endless(&self) -> bool {
        self.used().iter().any(|(_, r)| is_endless(r.cycles_num))
    }

    /// Macros whose saving broke off, with their index.
    pub fn incomplete(&self) -> Vec<(usize, &MacroRecord)> {
        if !self.marker.is_enabled() {
            return Vec::new();
        }
        self.records.iter().enumerate().filter(|(_, r)| r.is_incomplete()).collect()
    }

    /// Makes the firmware find every macro: `total_cnt` reaches the last used record. The unused ones
    /// before it are looked at as well, so they are cleared: a button left in one would be dead. An
    /// incomplete one counts as used: else half a write that hides the last macro would leave its button dead.
    pub fn tidy(&mut self) {
        let keep = |r: &MacroRecord| r.is_used() || r.is_incomplete();
        self.records.iter_mut().filter(|r| !keep(r)).for_each(|r| *r = MacroRecord::UNUSED);
        self.records.iter_mut().filter(|r| r.is_incomplete()).for_each(|r| *r = r.hidden());
        self.total_cnt = self.records.iter().rposition(keep).map_or(0, |i| i as u8 + 1);
    }
}

/// X-input vibration range in percent (offset 1148+8s), default 1/100. [V layout, H use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct XRumble {
    pub marker: Marker,
    pub left_start: u8,
    pub left_end: u8,
    pub right_start: u8,
    pub right_end: u8,
}

/// Motion / six-axis (offset 1172+12s). `marker` is the on/off switch. [V]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Motion {
    pub marker: Marker,
    /// Activation button (output mask); default after enabling: R2 for right stick, L2 for left stick.
    pub button: Output,
    pub method: MotionMethod,
    /// 1..=10 (default 10).
    pub sensitivity: u8,
    /// 0..=100 (default 40).
    pub dead_zone: u8,
    pub target: MotionTarget,
}

impl Motion {
    pub fn enabled(&self) -> bool {
        self.marker.is_enabled()
    }
}

/// LED "dynamic" theme (offset 1208+12s). [V layout]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dynamic {
    pub marker: Marker,
    pub colour: Colour,
    pub background: Colour,
}

/// LED "hotwheel" theme (offset 1244+16s). [V layout; colour order confirmed by capture]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotwheel {
    pub marker: Marker,
    pub colour: Colour,
    pub background: Colour,
    /// 1..=15, default 7. [H range]
    pub speed: u8,
}

/// Per-LED colours (offset 1292+100s). [V layout; H: entries 12..24 mirror 0..12 (two rings)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Single {
    pub marker: Marker,
    pub colours: [Colour; LED_COUNT],
}

/// One of the three profile slots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// `flag[s]` in the header: slot valid.
    pub marker: Marker,
    pub name: Name,
    pub rumble: Rumble,
    pub sticks: Sticks,
    pub triggers: Triggers,
    pub special: Special,
    pub map: ButtonMap,
    pub macros: MacroBindings,
    pub x_rumble: XRumble,
    pub motion: Motion,
    pub dynamic: Dynamic,
    pub hotwheel: Hotwheel,
    pub single: Single,
}

fn read_macro_record(b: &[u8]) -> MacroRecord {
    MacroRecord {
        name: Name(b[0..32].try_into().expect("32 bytes")),
        gamepad_mode: b[32],
        special_flag: b[33],
        max_steps: u16_at(b, 34),
        offset: u16_at(b, 36),
        key_map: Output::from_raw(u32_at(b, 40)),
        cycles_num: u32_at(b, 44),
        interval_ms: u32_at(b, 48),
    }
}

fn write_macro_record(r: &MacroRecord, b: &mut [u8]) {
    b[0..32].copy_from_slice(&r.name.0);
    b[32] = r.gamepad_mode;
    b[33] = r.special_flag;
    put_u16(b, 34, r.max_steps);
    put_u16(b, 36, r.offset);
    put_u32(b, 40, r.key_map.raw());
    put_u32(b, 44, r.cycles_num);
    put_u32(b, 48, r.interval_ms);
}

impl Slot {
    fn read(raw: &[u8; OBJECT_LEN], s: usize) -> Slot {
        let at = |k: RecordKind| k.offset(s);
        let b = |k: RecordKind| &raw[at(k)..at(k) + k.size()];
        let m = |x: &[u8]| Marker(u32_at(x, 0));

        let rumble = b(RecordKind::Rumble);
        let sticks = b(RecordKind::Sticks);
        let trig = b(RecordKind::Triggers);
        let spec = b(RecordKind::Special);
        let map = b(RecordKind::MapKey);
        let mac = b(RecordKind::MacroFun);
        let xr = b(RecordKind::XRumble);
        let mo = b(RecordKind::Motion);
        let dy = b(RecordKind::Dynamic);
        let hw = b(RecordKind::Hotwheel);
        let si = b(RecordKind::Single);

        Slot {
            marker: Marker(u32_at(raw, slot_marker_offset(s))),
            name: Name(b(RecordKind::Name).try_into().expect("32 bytes")),
            rumble: Rumble {
                marker: m(rumble),
                left: f32::from_bits(u32_at(rumble, 4)),
                right: f32::from_bits(u32_at(rumble, 8)),
            },
            sticks: Sticks {
                marker: m(sticks),
                left_start: sticks[4],
                left_end: sticks[5],
                right_start: sticks[6],
                right_end: sticks[7],
            },
            triggers: Triggers {
                marker: m(trig),
                lt_start: trig[4],
                lt_end: trig[5],
                rt_start: trig[6],
                rt_end: trig[7],
            },
            special: Special { marker: m(spec), features: u32_at(spec, 4) },
            map: ButtonMap {
                marker: m(map),
                outputs: std::array::from_fn(|i| Output::from_raw(u32_at(map, 4 + 4 * i))),
            },
            macros: MacroBindings {
                marker: m(mac),
                total_cnt: mac[4],
                records: std::array::from_fn(|j| {
                    read_macro_record(&mac[8 + MACRO_RECORD_LEN * j..8 + MACRO_RECORD_LEN * (j + 1)])
                }),
            },
            x_rumble: XRumble {
                marker: m(xr),
                left_start: xr[4],
                left_end: xr[5],
                right_start: xr[6],
                right_end: xr[7],
            },
            motion: Motion {
                marker: m(mo),
                button: Output::from_raw(u32_at(mo, 4)),
                method: MotionMethod::from_raw(mo[8]),
                sensitivity: mo[9],
                dead_zone: mo[10],
                target: MotionTarget::from_raw(mo[11]),
            },
            dynamic: Dynamic { marker: m(dy), colour: Colour(u32_at(dy, 4)), background: Colour(u32_at(dy, 8)) },
            hotwheel: Hotwheel {
                marker: m(hw),
                colour: Colour(u32_at(hw, 4)),
                background: Colour(u32_at(hw, 8)),
                speed: hw[12],
            },
            single: Single { marker: m(si), colours: std::array::from_fn(|i| Colour(u32_at(si, 4 + 4 * i))) },
        }
    }

    fn write(&self, raw: &mut [u8; OBJECT_LEN], s: usize) {
        let at = |k: RecordKind| k.offset(s);
        put_u32(raw, slot_marker_offset(s), self.marker.0);
        raw[at(RecordKind::Name)..at(RecordKind::Name) + 32].copy_from_slice(&self.name.0);

        let o = at(RecordKind::Rumble);
        put_u32(raw, o, self.rumble.marker.0);
        put_u32(raw, o + 4, self.rumble.left.to_bits());
        put_u32(raw, o + 8, self.rumble.right.to_bits());

        let o = at(RecordKind::Sticks);
        put_u32(raw, o, self.sticks.marker.0);
        raw[o + 4..o + 8].copy_from_slice(&[
            self.sticks.left_start,
            self.sticks.left_end,
            self.sticks.right_start,
            self.sticks.right_end,
        ]);

        let o = at(RecordKind::Triggers);
        put_u32(raw, o, self.triggers.marker.0);
        raw[o + 4..o + 8].copy_from_slice(&[
            self.triggers.lt_start,
            self.triggers.lt_end,
            self.triggers.rt_start,
            self.triggers.rt_end,
        ]);

        let o = at(RecordKind::Special);
        put_u32(raw, o, self.special.marker.0);
        put_u32(raw, o + 4, self.special.features);

        let o = at(RecordKind::MapKey);
        put_u32(raw, o, self.map.marker.0);
        for (i, out) in self.map.outputs.iter().enumerate() {
            put_u32(raw, o + 4 + 4 * i, out.raw());
        }

        let o = at(RecordKind::MacroFun);
        put_u32(raw, o, self.macros.marker.0);
        raw[o + 4] = self.macros.total_cnt;
        for (j, r) in self.macros.records.iter().enumerate() {
            let p = o + 8 + MACRO_RECORD_LEN * j;
            write_macro_record(r, &mut raw[p..p + MACRO_RECORD_LEN]);
        }

        let o = at(RecordKind::XRumble);
        put_u32(raw, o, self.x_rumble.marker.0);
        raw[o + 4..o + 8].copy_from_slice(&[
            self.x_rumble.left_start,
            self.x_rumble.left_end,
            self.x_rumble.right_start,
            self.x_rumble.right_end,
        ]);

        let o = at(RecordKind::Motion);
        put_u32(raw, o, self.motion.marker.0);
        put_u32(raw, o + 4, self.motion.button.raw());
        raw[o + 8] = self.motion.method.raw();
        raw[o + 9] = self.motion.sensitivity;
        raw[o + 10] = self.motion.dead_zone;
        raw[o + 11] = self.motion.target.raw();

        let o = at(RecordKind::Dynamic);
        put_u32(raw, o, self.dynamic.marker.0);
        put_u32(raw, o + 4, self.dynamic.colour.0);
        put_u32(raw, o + 8, self.dynamic.background.0);

        let o = at(RecordKind::Hotwheel);
        put_u32(raw, o, self.hotwheel.marker.0);
        put_u32(raw, o + 4, self.hotwheel.colour.0);
        put_u32(raw, o + 8, self.hotwheel.background.0);
        raw[o + 12] = self.hotwheel.speed;

        let o = at(RecordKind::Single);
        put_u32(raw, o, self.single.marker.0);
        for (i, c) in self.single.colours.iter().enumerate() {
            put_u32(raw, o + 4 + 4 * i, c.0);
        }
    }
}

/// Input length was not [`OBJECT_LEN`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadLength(pub usize);

impl fmt::Display for BadLength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "profile object must be {OBJECT_LEN} bytes, got {}", self.0)
    }
}
impl std::error::Error for BadLength {}

fn blank_raw() -> Box<[u8; OBJECT_LEN]> {
    Box::new([0xFF; OBJECT_LEN])
}

/// The whole 1592-byte configuration object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Header `gamepad_mode` (platform bank).
    pub gamepad_mode: GamepadMode,
    /// Header `cur_slot`: slot active on the controller, 3 = none. Owned by the firmware, which
    /// ignores the written value (wrote 3, read back 0). [V layout, H semantics of 3]
    pub cur_slot: u16,
    /// Header `crc_value`: app-side CRC; the firmware does not check it. [H strong]
    pub crc_value: u32,
    pub slots: [Slot; SLOT_COUNT],
    /// The image this was parsed from; unknown bytes and padding come from here.
    #[serde(skip, default = "blank_raw")]
    raw: Box<[u8; OBJECT_LEN]>,
}

impl Default for Config {
    /// A never-written object (all 0xFF).
    fn default() -> Self {
        Config::parse(&[0xFF; OBJECT_LEN])
    }
}

impl Config {
    /// Parses a full image. Every byte pattern is accepted; nothing is lost.
    pub fn parse(bytes: &[u8; OBJECT_LEN]) -> Config {
        Config {
            gamepad_mode: GamepadMode::from_raw(u16_at(bytes, MODE_OFFSET)),
            cur_slot: u16_at(bytes, CUR_SLOT_OFFSET),
            crc_value: u32_at(bytes, CRC_OFFSET),
            slots: std::array::from_fn(|s| Slot::read(bytes, s)),
            raw: Box::new(*bytes),
        }
    }

    /// Like [`Config::parse`] for a slice.
    pub fn from_slice(bytes: &[u8]) -> Result<Config, BadLength> {
        let a: &[u8; OBJECT_LEN] = bytes.try_into().map_err(|_| BadLength(bytes.len()))?;
        Ok(Config::parse(a))
    }

    /// Serialises the typed fields over the preserved raw image.
    pub fn to_bytes(&self) -> [u8; OBJECT_LEN] {
        let mut raw = *self.raw;
        put_u32(&mut raw, CRC_OFFSET, self.crc_value);
        put_u16(&mut raw, MODE_OFFSET, self.gamepad_mode.raw());
        put_u16(&mut raw, CUR_SLOT_OFFSET, self.cur_slot);
        for (s, slot) in self.slots.iter().enumerate() {
            slot.write(&mut raw, s);
        }
        raw
    }

    /// Takes all typed fields of `self` but the unknown bytes of `base`. Use this for a
    /// `Config` that came from JSON (which carries no raw image): rebase it on the object just
    /// read from the device before diffing or writing.
    pub fn rebased_on(&self, base: &Config) -> Config {
        Config { raw: base.raw.clone(), ..self.clone() }
    }
}
