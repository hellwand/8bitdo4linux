//! Intent tests for the profile model, command builders and transaction plans.
//!
//! Fixtures are real: five device images (`img_*.bin`), the non-poll packets of the vendor app's
//! feature session (`captured-packets.txt`) and a recorded macro (`jump.ini`). The app's OUT
//! packets carry uninitialised bytes (0xCC fill) after the payload and a CRC over that fill for
//! reads; we send zeros, so comparisons only cover the meaningful bytes.

use eightbitdo_proto::commands::{self, Ack, ObjectReader, Request};
use eightbitdo_proto::macros::{self, MacroError, MacroFile, MacroUpload};
use eightbitdo_proto::plan::{self, Diff, PlanKind};
use eightbitdo_proto::profile::*;
use eightbitdo_proto::{crc16_modbus, ultimate2};

const IMG_00: &[u8] = include_bytes!("fixtures/img_00_R_341.bin");
const IMG_02: &[u8] = include_bytes!("fixtures/img_02_W_379.bin");
const IMG_17: &[u8] = include_bytes!("fixtures/img_17_R_972.bin");
const IMG_23: &[u8] = include_bytes!("fixtures/img_23_R_1669.bin");
const IMG_25: &[u8] = include_bytes!("fixtures/img_25_W_1805.bin");
const JUMP_INI: &[u8] = include_bytes!("fixtures/jump.ini");
const CAPTURED: &str = include_str!("fixtures/captured-packets.txt");

fn img(b: &[u8]) -> [u8; OBJECT_LEN] {
    b.try_into().unwrap()
}

struct Cap {
    out: bool,
    action: String,
    bytes: [u8; 64],
}

fn captured() -> Vec<Cap> {
    CAPTURED
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let mut f = l.split('\t');
            let dir = f.next().unwrap();
            let action = f.next().unwrap().to_string();
            let hex = f.next().unwrap();
            let bytes: Vec<u8> = (0..64).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
            Cap { out: dir == "OUT", action, bytes: bytes.try_into().unwrap() }
        })
        .collect()
}

/// Asserts that `ours` equals the captured packet in every byte the device acts on, and is
/// zero-padded behind it.
fn assert_same_packet(cap: &[u8; 64], ours: &[u8; 64], what: &str) {
    let len = usize::from(u16::from_le_bytes([cap[6], cap[7]]));
    let (end, skip_crc) = match (cap[1], cap[2], cap[3]) {
        (4, 1, 0) | (4, 3, 1) => (18 + len, false),
        (4, 2, 0) | (4, 2, 1) => (18, true), // read request: the app's CRC covers its 0xCC fill
        _ => (17, false),
    };
    let ok = |i: usize| !(skip_crc && (8..10).contains(&i));
    for i in (0..end).filter(|&i| ok(i)) {
        assert_eq!(cap[i], ours[i], "{what}: byte {i}\n cap {cap:02x?}\nours {ours:02x?}");
    }
    let payload_end = if skip_crc { 18 } else { end };
    assert!(ours[payload_end..].iter().all(|&b| b == 0) || skip_crc, "{what}: padding must be zero");
}

fn caps_out(action: &str) -> Vec<[u8; 64]> {
    captured().into_iter().filter(|c| c.out && c.action == action).map(|c| c.bytes).collect()
}

/// Applies the write packets of a plan to an image, like the device would.
fn apply_plan(base: &[u8; OBJECT_LEN], steps: &[Request]) -> [u8; OBJECT_LEN] {
    let mut out = *base;
    for s in steps {
        let r = &s.report;
        if r[1] == 4 && r[2] == 1 && r[3] == 0 {
            let len = usize::from(u16::from_le_bytes([r[6], r[7]]));
            let off = u32::from_le_bytes([r[14], r[15], r[16], r[17]]) as usize;
            assert_eq!(u32::from_le_bytes([r[10], r[11], r[12], r[13]]) as usize, OBJECT_LEN);
            assert_eq!(u16::from_le_bytes([r[8], r[9]]), crc16_modbus(&r[18..18 + len]), "chunk CRC");
            out[off..off + len].copy_from_slice(&r[18..18 + len]);
        }
    }
    out
}

fn writes_of(p: &plan::Plan) -> Vec<&Request> {
    p.steps.iter().filter(|s| s.report[2] == 1 && s.report[3] == 0 && s.report[1] == 4).collect()
}

// ---- model ---------------------------------------------------------------------------------

/// Unknown bytes must survive: a tool that edits one field must not clobber what it does not
/// understand. Every real image round-trips byte for byte, including the blank 0xFF areas.
#[test]
fn all_device_images_round_trip_exactly() {
    for (n, b) in [("00", IMG_00), ("02", IMG_02), ("17", IMG_17), ("23", IMG_23), ("25", IMG_25)] {
        let cfg = Config::from_slice(b).unwrap();
        assert_eq!(&cfg.to_bytes()[..], b, "img_{n}");
    }
    assert!(Config::from_slice(&IMG_00[..100]).is_err());
}

#[test]
fn unknown_bytes_survive_typed_edits() {
    let mut raw = img(IMG_17);
    raw[6] = 0x5A; // header padding
    raw[1244 + 14] = 0xA5; // hotwheel padding
    raw[500 + 4 + 1] = 0x77; // macro record pad
    let mut cfg = Config::parse(&raw);
    cfg.slots[0].sticks.left_start = 3;
    let out = cfg.to_bytes();
    assert_eq!((out[6], out[1244 + 14], out[500 + 5]), (0x5A, 0xA5, 0x77));
    assert_eq!(out[152 + 4], 3);
}

#[test]
fn gta_image_decodes_to_the_captured_settings() {
    let cfg = Config::from_slice(IMG_02).unwrap();
    assert_eq!(cfg.gamepad_mode, GamepadMode::Windows);
    let s = &cfg.slots[0];
    assert!(s.marker.is_enabled());
    assert_eq!(s.name.text().as_deref(), Some("GTA"));
    assert_eq!(s.map.get(Button::A), Output::A);
    assert_eq!(s.map.get(Button::B), Output::B);
    assert_eq!(s.map.get(Button::Lb), Output::Lb);
    assert_eq!(s.map.get(Button::Right), Output::Right);
    assert_eq!(s.map.get(Button::P1), Output::Disabled);
    assert_eq!((s.sticks.left_start, s.sticks.left_end), (0x11, 0x80));
    assert_eq!((s.triggers.lt_start, s.triggers.rt_end), (0, 0xFF));
    // Slots 1 and 2 were never written.
    for slot in &cfg.slots[1..] {
        assert_eq!(slot.marker, Marker::BLANK);
        assert_eq!(slot.name.text(), None);
    }
}

/// The capture shows the final cable image with A->B, paddles mapped, inversions, ranges,
/// vibration 0.4/0.8, colour and motion on L4: the typed view must say the same.
#[test]
fn final_image_decodes_to_all_captured_edits() {
    let cfg = Config::from_slice(IMG_23).unwrap();
    let s = &cfg.slots[0];
    assert_eq!(s.map.get(Button::A), Output::B);
    assert_eq!(s.map.get(Button::P1), Output::A);
    assert_eq!(s.map.get(Button::P2), Output::X);
    assert!(s.special.has(feature::INVERT_LEFT_X | feature::INVERT_RIGHT_Y | feature::SWAP_TRIGGERS));
    assert!(!s.special.has(feature::INVERT_LEFT_Y));
    assert_eq!((s.sticks.left_start, s.sticks.right_start, s.sticks.right_end), (0x26, 0x10, 0x69));
    assert_eq!((s.triggers.lt_start, s.triggers.rt_end), (0x4C, 0xB2));
    assert_eq!((Rumble::value_to_level(s.rumble.left), Rumble::value_to_level(s.rumble.right)), (2, 4));
    assert_eq!(s.hotwheel.colour.rgb(), (0, 0, 0xFF), "colour bytes are BB GG RR: ff 00 00 is blue");
    assert_eq!(s.hotwheel.speed, 7);
    assert_eq!(s.motion.button, Output::P3);
    assert_eq!(s.motion.method, MotionMethod::Toggle);
    assert_eq!((s.motion.sensitivity, s.motion.dead_zone), (8, 17));
    assert_eq!(s.motion.target, MotionTarget::RightStick);
}

#[test]
fn deleted_slot_has_zero_markers_but_keeps_motion_and_led() {
    let cfg = Config::from_slice(IMG_25).unwrap();
    let s = &cfg.slots[0];
    assert_eq!(s.marker, Marker::DELETED);
    assert_eq!(s.map.marker, Marker::DELETED);
    // clearConfigWith does not touch sixaxis / LED records (protocol-from-code.md 2.1)
    assert!(s.hotwheel.marker.is_enabled());
}

#[test]
fn rumble_levels_use_fifths() {
    // 2/5 and 4/5 are the captured floats cd cc cc 3e / cd cc 4c 3f.
    assert_eq!(Rumble::level_to_value(2).to_le_bytes(), [0xCD, 0xCC, 0xCC, 0x3E]);
    assert_eq!(Rumble::level_to_value(4).to_le_bytes(), [0xCD, 0xCC, 0x4C, 0x3F]);
    for l in 0..=5 {
        assert_eq!(Rumble::value_to_level(Rumble::level_to_value(l)), l);
    }
}

#[test]
fn names_are_utf16_be_with_a_16_unit_limit() {
    let n = Name::new("Zelda ö").unwrap();
    assert_eq!(&n.0[..4], &[0, b'Z', 0, b'e']);
    assert_eq!(n.text().as_deref(), Some("Zelda ö"));
    assert!(Name::new(&"x".repeat(16)).is_ok());
    assert_eq!(Name::new(&"x".repeat(17)), Err(NameTooLong));
    assert_eq!(Name::BLANK.text(), None);
}

#[test]
fn every_output_mask_has_a_name_and_round_trips() {
    for (m, o) in [
        (0x2000, Output::A),
        (0x1000, Output::B),
        (0x0800_0001, Output::RightStickUp),
        (0x0080_0000, Output::TurboSingle),
    ] {
        assert_eq!(Output::from_raw(m), o);
        assert_eq!(o.raw(), m);
    }
    assert_eq!(Output::from_raw(0x1234_5678), Output::Other(0x1234_5678));
    assert_eq!(Output::Other(0x1234_5678).raw(), 0x1234_5678);
}

/// Why: a button can press several outputs at once. The parts must be the whole value, or something
/// would be hidden from the user.
#[test]
fn a_combination_is_shown_by_all_its_bits() {
    for (raw, parts) in [
        (0x3000, vec![Output::A, Output::B]),
        (0x240, vec![Output::Up, Output::Right]),
        (0x8000_2000, vec![Output::A, Output::Other(0x8000_0000)]),
        (0x2000, vec![Output::A]),
        (0x0800_0002, vec![Output::RightStickDown]),
        (0, vec![Output::Disabled]),
    ] {
        assert_eq!(Output::from_raw(raw).parts(), parts, "{raw:#x}");
        assert_eq!(Output::Other(raw).parts(), parts, "{raw:#x}, written as a number");
    }
    for raw in (0..32).map(|bit| 1 << bit).chain([0x3000, 0x1234_5678, u32::MAX]) {
        assert_eq!(Output::from_raw(raw).parts().iter().fold(0, |all, o| all | o.raw()), raw, "{raw:#x}");
    }
}

#[test]
fn rebase_keeps_device_bytes_the_json_side_never_saw() {
    let mut raw = img(IMG_17);
    raw[1244 + 14] = 0xA5;
    let device = Config::parse(&raw);
    let mut edited = Config::default(); // what a client-supplied config has: no raw image
    edited.slots = Config::parse(&img(IMG_17)).slots;
    edited.slots[0].motion.sensitivity = 3;
    edited.gamepad_mode = device.gamepad_mode;
    edited.crc_value = device.crc_value;
    edited.cur_slot = device.cur_slot;
    let out = edited.rebased_on(&device).to_bytes();
    assert_eq!(out[1244 + 14], 0xA5);
    assert_eq!(out[1172 + 9], 3);
}

// ---- builders vs. captured packets -----------------------------------------------------

#[test]
fn session_and_query_builders_equal_captured_packets() {
    let cap = captured();
    let find = |action: &str, prefix: &[u8]| -> [u8; 64] {
        cap.iter()
            .find(|c| c.out && c.action == action && c.bytes.starts_with(prefix))
            .unwrap_or_else(|| panic!("{action} {prefix:02x?}"))
            .bytes
    };
    let cases: Vec<(Request, [u8; 64])> = vec![
        (commands::enter_config(), find("open profiles", &[0x81, 4, 7, 0, 0])),
        (commands::leave_config(), find("open profiles", &[0x81, 4, 7, 0, 1])),
        (commands::select_platform_bank(GamepadMode::Windows), find("open profiles", &[0x81, 4, 0x14])),
        (commands::commit(GamepadMode::Windows).unwrap()[1], find("mapping: set A -> B", &[0x81, 4, 6])),
        (commands::device_info(), find("back home", &[0x81, 4, 0, 1])),
        (commands::input_mode(), find("back home", &[0x81, 4, 5, 1])),
        (commands::attached_pid(), find("back home", &[0x81, 5, 8])),
        (commands::colour_version(), find("back home", &[0x81, 5, 0, 0x21])),
        (commands::status(), find("back home", &[0x81, 4, 0x21])),
        (commands::led_effect_get(), find("open RGB tab", &[0x81, 4, 0x41])),
        (commands::led_effect_set(LedEffect::Hotwheel), find("rgb: effect -> Fire Ring", &[0x81, 4, 0x40])),
    ];
    for (req, c) in &cases {
        assert_same_packet(c, &req.report, &format!("cmd {:02x}", c[2]));
    }
    // 14 / 40 / 41 carry the app's `ff ff` in bytes 8..9, 07 / 06 do not.
    assert_eq!(&commands::select_platform_bank(GamepadMode::Windows).report[8..10], &[0xFF, 0xFF]);
    assert_eq!(&commands::enter_config().report[8..10], &[0, 0]);
}

#[test]
fn acks_match_the_captured_replies_and_nothing_else() {
    let cap = captured();
    let reqs = [
        commands::enter_config(),
        commands::commit(GamepadMode::Windows).unwrap()[1],
        commands::select_platform_bank(GamepadMode::Windows),
        commands::device_info(),
        commands::input_mode(),
        commands::attached_pid(),
        commands::colour_version(),
        commands::status(),
        commands::led_effect_get(),
        commands::led_effect_set(LedEffect::Hotwheel),
    ];
    for r in &reqs {
        let i = cap
            .iter()
            .position(|c| {
                c.out && c.bytes[..4] == r.report[..4] && (c.bytes[4..6] == r.report[4..6] || r.report[2] == 7)
            })
            .unwrap();
        let reply = &cap[i + 1];
        assert!(!reply.out);
        assert!(r.ack.matches(&reply.bytes), "{:02x?}", &r.report[..6]);
        // a reply to a different command must not be taken as this ack
        for other in reqs.iter().filter(|o| o.ack != r.ack) {
            assert!(!other.ack.matches(&reply.bytes), "{:?} accepted reply to {:?}", other.ack, r.ack);
        }
    }
    // write acks carry the accepted length
    let w = cap.iter().position(|c| c.out && c.action == "mapping: set A -> B" && c.bytes[2] == 1).unwrap();
    assert_eq!(commands::parse_write_ack(&cap[w + 1].bytes), Some(4));
    assert!(Ack::Controller { cmd: 1, sub: 0 }.matches(&cap[w + 1].bytes));
}

#[test]
fn reply_parsers_decode_captured_replies() {
    let cap = captured();
    let reply_to = |prefix: &[u8]| -> [u8; 64] {
        let i = cap.iter().position(|c| c.out && c.bytes.starts_with(prefix)).unwrap();
        cap[i + 1].bytes
    };
    let info = commands::parse_device_info(&reply_to(&[0x81, 4, 0, 1])).unwrap();
    assert_eq!((info.firmware, info.pid, info.beta), (0x6A, 0x6013, false));
    assert_eq!(commands::parse_input_mode(&reply_to(&[0x81, 4, 5, 1])), Some(GamepadMode::Windows));
    assert_eq!(commands::parse_attached_pid(&reply_to(&[0x81, 5, 8])), Some(0x6013));
    let cv = commands::parse_colour_version(&reply_to(&[0x81, 5, 0, 0x21])).unwrap();
    assert_eq!(cv.firmware, 0x6A);
    assert_eq!(ultimate2::parse_status(&reply_to(&[0x81, 4, 0x21])).unwrap().firmware, 110);
    assert_eq!(
        commands::parse_led_effect(&reply_to(&[0x81, 4, 0x41])),
        Some(LedEffect::Off),
        "captured 6 = off, as the star button sets it"
    );
    // `20 01` is only in the firmware captures: reply over the cable, controller not linked.
    let mut linked = [0u8; 64];
    linked[..10].copy_from_slice(&[2, 4, 4, 0, 0x20, 1, 1, 0, 0xFF, 0xFF]);
    assert_eq!(commands::parse_linked(&linked), Some(false));
    linked[18] = 1;
    assert_eq!(commands::parse_linked(&linked), Some(true));
    assert_eq!(&commands::linked().report[..10], &[0x81, 4, 0x20, 1, 0, 0, 0, 0, 0xFF, 0xFF]);
}

#[test]
fn read_requests_equal_the_captured_profile_read() {
    let reqs = commands::read_object();
    assert_eq!(reqs.len(), 36);
    let caps: Vec<_> = caps_out("open profiles").into_iter().filter(|c| c[2] == 2).collect();
    assert_eq!(caps.len(), 36);
    for (r, c) in reqs.iter().zip(&caps) {
        assert_same_packet(c, &r.report, "read chunk");
        let len = usize::from(r.report[6]);
        // we compute the CRC over what we send (zeros), as the notes recommend
        assert_eq!(u16::from_le_bytes([r.report[8], r.report[9]]), crc16_modbus(&vec![0u8; len]));
    }
    assert_eq!(reqs[35].report[6], 17, "last chunk is 17 bytes");
}

#[test]
fn object_reader_reassembles_replies_and_refuses_gaps() {
    let image = img(IMG_23);
    let reply_for = |r: &Request| {
        let mut p = [0u8; 64];
        p[..6].copy_from_slice(&[2, 4, 4, 0, 2, 0]);
        p[6..8].copy_from_slice(&r.report[6..8]);
        p[10..18].copy_from_slice(&r.report[10..18]);
        let len = usize::from(r.report[6]);
        let off = u32::from_le_bytes(r.report[14..18].try_into().unwrap()) as usize;
        p[18..18 + len].copy_from_slice(&image[off..off + len]);
        p
    };
    let reqs = commands::read_object();
    let mut rd = ObjectReader::default();
    assert!(reqs.iter().all(|r| r.ack.matches(&reply_for(r))));
    for r in reqs.iter().rev().skip(1) {
        assert!(rd.push(&reply_for(r)));
    }
    assert!(rd.finish().is_none(), "one chunk missing");
    rd.push(&reply_for(&reqs[35]));
    assert_eq!(rd.finish().unwrap(), image);
    assert!(!rd.push(&[0u8; 64]), "non-read packets are ignored");
}

#[test]
fn full_writes_equal_the_captured_ones() {
    for (action, image) in [("load GTA (default) to profile slot 1", IMG_02), ("wired: confirm delete slot1", IMG_25)] {
        let caps: Vec<_> = caps_out(action).into_iter().filter(|c| c[2] == 1).collect();
        let ours = commands::write_object(&img(image));
        assert_eq!(caps.len(), 36, "{action}");
        assert_eq!(ours.len(), 36);
        for (o, c) in ours.iter().zip(&caps) {
            assert_same_packet(c, &o.report, action);
        }
    }
}

// ---- plans -----------------------------------------------------------------------------

#[test]
fn read_plan_is_enter_bank_36_reads_leave() {
    let p = plan::read_plan(Some(GamepadMode::Windows));
    assert_eq!(p.steps.len(), 39);
    assert_eq!(&p.steps[0].report[..5], &[0x81, 4, 7, 0, 0]);
    assert_eq!(&p.steps[1].report[..6], &[0x81, 4, 0x14, 0, 3, 0]);
    assert_eq!(&p.steps[38].report[..5], &[0x81, 4, 7, 0, 1]);
    assert_eq!(plan::read_plan(None).steps.len(), 38);
}

#[test]
fn full_write_plan_wraps_36_chunks_in_enter_commit_leave() {
    let p = plan::full_write_plan(&Config::from_slice(IMG_02).unwrap()).unwrap();
    assert_eq!(p.kind, PlanKind::Full);
    assert_eq!(p.steps.len(), 40);
    assert_eq!(p.steps[37].report[2..6], [0x14, 0, 3, 0], "the store right before the commit");
    assert_eq!(p.steps[38].report[2..6], [6, 0, 0x23, 1]);
    assert_eq!(p.steps[38].timeout_ms, commands::SLOW_TIMEOUT_MS, "commit waits for flash");
    assert_eq!(&p.steps[39].report[..5], &[0x81, 4, 7, 0, 1]);
}

/// Why: the controller keeps one profile store for 2.4 GHz and one for Bluetooth, and a commit without
/// the right `14` before it puts the profiles of one over those of the other. An unknown store is no
/// reason to guess.
#[test]
fn a_commit_names_the_store_the_profiles_came_from() {
    let mut old = Config::from_slice(IMG_02).unwrap();
    for (bank, known) in [(0, false), (1, true), (2, false), (3, true), (0xFFFF, false)] {
        old.gamepad_mode = GamepadMode::from_raw(bank);
        let mut new = old.clone();
        new.slots[0].sticks.left_start += 1;
        for p in [plan::write_plan(&old, &new), plan::full_write_plan(&new), plan::commit_plan(old.gamepad_mode)] {
            assert_eq!(p.is_ok(), known, "bank {bank}");
            let Ok(p) = p else { continue };
            let n = p.steps.len();
            assert_eq!(p.steps[n - 3].report[2..6], [0x14, 0, bank as u8, 0]);
            assert_eq!(p.steps[n - 2].report[2..6], [6, 0, 0x23, 1]);
            let live = p.without_commit();
            assert_eq!(live.steps.len(), n - 2);
            assert!(live.steps.iter().all(|r| !matches!(r.report[2], 0x14 | 0x06)));
        }
    }
}

/// Mapping "A -> B" must become exactly the captured partial write (entry 0 at 228, `00 10 00 00`)
/// inside the app's `07 00 / 06 23 01 / 07 01` frame, not a 36-chunk rewrite. The `14` is ours: the app
/// relies on the one from its last read.
#[test]
fn mapping_edit_produces_exactly_the_captured_partial_write() {
    let old = Config::from_slice(IMG_02).unwrap();
    let mut new = old.clone();
    new.slots[0].map.set(Button::A, Output::B);
    let p = plan::write_plan(&old, &new).unwrap();
    assert_eq!(p.kind, PlanKind::Partial);
    let steps: Vec<_> = p.steps.iter().filter(|s| s.report[2] != 0x14).collect();
    let cap = caps_out("mapping: set A -> B");
    assert_eq!((p.steps.len(), steps.len(), cap.len()), (5, 4, 4));
    for (s, c) in steps.iter().zip(&cap) {
        assert_same_packet(c, &s.report, "mapping A->B frame");
    }
    assert_eq!(&p.steps[1].report[18..22], &[0x00, 0x10, 0, 0]);
    assert_eq!(u32::from_le_bytes(p.steps[1].report[14..18].try_into().unwrap()), 228);
}

/// Replays the app's 18 single-setting edits on the typed model; every edit must plan to the one
/// packet the app sent, and the device image after all of them must be what the device read back.
#[test]
fn the_captured_edit_session_replays_packet_for_packet() {
    type Edit = Box<dyn Fn(&mut Slot)>;
    let edits: Vec<(&str, Edit)> = vec![
        ("mapping: set A -> B", Box::new(|s| s.map.set(Button::A, Output::B))),
        ("mapping: set AS_P1 -> A", Box::new(|s| s.map.set(Button::P1, Output::A))),
        ("mapping: set AS_P2 -> X", Box::new(|s| s.map.set(Button::P2, Output::X))),
        ("stick: invert X L on", Box::new(|s| s.special.set(feature::INVERT_LEFT_X, true))),
        ("stick: invert Y R on", Box::new(|s| s.special.set(feature::INVERT_RIGHT_Y, true))),
        ("stick: L stick range min drag 0 -> ~20", Box::new(|s| s.sticks.left_start = 0x26)),
        (
            "stick: R stick range max drag 100 -> ~80",
            Box::new(|s| {
                s.sticks.right_start = 0x10;
                s.sticks.right_end = 0x69;
            }),
        ),
        ("trigger: swap LT/RT on", Box::new(|s| s.special.set(feature::SWAP_TRIGGERS, true))),
        ("trigger: LT range min drag 0 -> ~30", Box::new(|s| s.triggers.lt_start = 0x4C)),
        ("trigger: RT range max drag 100 -> ~70", Box::new(|s| s.triggers.rt_end = 0xB2)),
        ("vibration: L 5 -> 2", Box::new(|s| s.rumble.left = Rumble::level_to_value(2))),
        ("vibration: R 5 -> 4", Box::new(|s| s.rumble.right = Rumble::level_to_value(4))),
        ("rgb: color preset 3", Box::new(|s| s.hotwheel.colour = Colour::from_rgb(0, 0, 0xFF))),
    ];
    let mut state = Config::from_slice(IMG_02).unwrap();
    for (action, edit) in &edits {
        let mut next = state.clone();
        edit(&mut next.slots[0]);
        let p = plan::write_plan(&state, &next).unwrap();
        assert_eq!(p.kind, PlanKind::Partial, "{action}");
        let cap: Vec<_> = caps_out(action).into_iter().filter(|c| c[2] == 1).collect();
        let ours = writes_of(&p);
        assert_eq!(ours.len(), 1, "{action}");
        assert_eq!(cap.len(), 1, "{action}");
        assert_same_packet(&cap[0], &ours[0].report, action);
        state = next;
    }
    // after the session the device held img_17 (byte 18 = cur_slot is firmware-owned)
    let mut want = img(IMG_17);
    want[18] = IMG_02[18];
    assert_eq!(state.to_bytes()[..], want[..]);

    // motion edits of the second half of the session, again from the device's read-back
    let motion: Vec<(&str, Edit)> = vec![
        (
            "motion: map to R stick",
            Box::new(|s| {
                s.motion.marker = Marker::ENABLED; // enabling the feature flips the record flag
                s.motion.target = MotionTarget::RightStick;
                s.motion.method = MotionMethod::Hold;
                s.motion.button = Output::Rt;
                s.motion.sensitivity = 10;
                s.motion.dead_zone = 40;
            }),
        ),
        ("motion: enable method -> press once toggle", Box::new(|s| s.motion.method = MotionMethod::Toggle)),
        ("motion: sensitivity 10 -> lower", Box::new(|s| s.motion.sensitivity = 8)),
        ("motion: dead zone 40 -> lower", Box::new(|s| s.motion.dead_zone = 17)),
        ("motion: enable button -> L4", Box::new(|s| s.motion.button = Output::P3)),
    ];
    let mut state = Config::from_slice(IMG_17).unwrap();
    for (action, edit) in &motion {
        let mut next = state.clone();
        edit(&mut next.slots[0]);
        let p = plan::write_plan(&state, &next).unwrap();
        let cap: Vec<_> = caps_out(action).into_iter().filter(|c| c[2] == 1).collect();
        let ours = writes_of(&p);
        assert_eq!(ours.len(), 1, "{action}");
        assert_same_packet(&cap[0], &ours[0].report, action);
        state = next;
    }
    assert_eq!(state.slots[0].motion, Config::from_slice(IMG_23).unwrap().slots[0].motion);
}

/// A plan must be sufficient: applying its writes to the old image gives the new one (apart from
/// crc_value and cur_slot, which the host does not own), for every pair of real images.
#[test]
fn applying_a_plan_to_the_old_image_yields_the_new_image() {
    let all = [IMG_00, IMG_02, IMG_17, IMG_23, IMG_25];
    for a in all {
        for b in all {
            let (old, new) = (Config::from_slice(a).unwrap(), Config::from_slice(b).unwrap());
            let p = plan::write_plan(&old, &new).unwrap();
            let got = apply_plan(&old.to_bytes(), &p.steps);
            let mut want = img(b);
            if p.kind != PlanKind::Full {
                want[12..16].copy_from_slice(&a[12..16]);
                want[18..20].copy_from_slice(&a[18..20]);
            }
            assert_eq!(got[..], want[..], "{:?}", p.kind);
        }
    }
}

#[test]
fn identical_configs_plan_nothing_and_header_noise_is_ignored() {
    let old = Config::from_slice(IMG_17).unwrap();
    let mut new = old.clone();
    new.cur_slot = 2; // firmware-owned
    new.crc_value ^= 1; // never checked by the firmware
    assert_eq!(plan::write_plan(&old, &new).unwrap().kind, PlanKind::Empty);
    assert!(plan::write_plan(&old, &new).unwrap().steps.is_empty());
}

#[test]
fn changes_without_a_partial_writer_fall_back_to_the_full_write() {
    let old = Config::from_slice(IMG_17).unwrap();
    let mut mode = old.clone();
    mode.gamepad_mode = GamepadMode::Android;
    let mut xr = old.clone();
    xr.slots[0].x_rumble.left_start = 5;
    let mut marker = old.clone();
    marker.slots[0].map.marker = Marker::DELETED; // the record flag has no partial writer
    for new in [mode, xr, marker] {
        assert_eq!(plan::write_plan(&old, &new).unwrap().kind, PlanKind::Full);
    }
    assert_eq!(plan::diff(&img(IMG_17), &img(IMG_17)), Diff::Unchanged);
}

#[test]
fn rename_writes_flag_name_and_crc_in_one_transaction() {
    let old = Config::from_slice(IMG_17).unwrap();
    let mut new = old.clone();
    new.slots[0].name = Name::new("Racing").unwrap();
    let p = plan::write_plan(&old, &new).unwrap();
    let offs: Vec<u32> =
        writes_of(&p).iter().map(|r| u32::from_le_bytes(r.report[14..18].try_into().unwrap())).collect();
    assert_eq!(offs, [0, 20, 12]);
    assert_eq!(p.steps.iter().filter(|s| s.report[2] == 6).count(), 1, "one commit");
}

#[test]
fn big_records_are_chunked_and_macro_names_use_the_small_write() {
    let old = Config::from_slice(IMG_17).unwrap();
    let mut led = old.clone();
    led.slots[1].single.colours[0] = Colour(0x123456);
    let p = plan::write_plan(&old, &led).unwrap();
    let w = writes_of(&p);
    assert_eq!(w.len(), 3, "100 bytes = 45 + 45 + 10");
    assert_eq!(u32::from_le_bytes(w[0].report[14..18].try_into().unwrap()), 1292 + 100);
    let mut m = old.clone();
    m.slots[2].macros.records[1].name = Name::new("jump").unwrap();
    let w = plan::write_plan(&old, &m).unwrap();
    let w = writes_of(&w);
    assert_eq!(w.len(), 1);
    assert_eq!(u32::from_le_bytes(w[0].report[14..18].try_into().unwrap()), 508 + 216 * 2 + 52);
    assert_eq!(w[0].report[6], 32);
}

// ---- macros ----------------------------------------------------------------------------

#[test]
fn recorded_macro_file_round_trips() {
    let m = MacroFile::parse_ini(JUMP_INI).unwrap();
    assert_eq!(m.steps.len(), 39);
    assert_eq!((m.cycles, m.interval_ms), (1, 0));
    assert_eq!(m.steps[0].left_joy, 0x7F7F, "stick centre");
    assert_eq!(m.to_ini(), JUMP_INI);
    assert!(MacroFile::parse_ini(&JUMP_INI[..100]).is_err());
}

/// Why: the vendor app writes 0xFFFFFFFF for a macro without end, other programs 0, and both mean the same
/// to the controller. A file must come back with the number it had.
#[test]
fn a_macro_without_end_keeps_its_number_in_a_file() {
    let file = MacroFile::parse_ini(JUMP_INI).unwrap();
    for (cycles, endless) in [(0, true), (1, false), (255, false), (256, true), (ENDLESS, true)] {
        let ini = MacroFile { cycles, ..file.clone() }.to_ini();
        let back = MacroFile::parse_ini(&ini).unwrap().cycles;
        assert_eq!((back, is_endless(back)), (cycles, endless));
    }
}

/// Golden values computed independently with the Python sketch of protocol-from-code.md section 6
/// (struct "<BBHHHHII" + CRC-16/MODBUS): mode 3, slot 0, block j = 1, 39 steps -> 416 bytes padded,
/// total = 416 + 4096.
#[test]
fn macro_write_chunks_match_the_reference_implementation() {
    let m = MacroFile::parse_ini(JUMP_INI).unwrap();
    let w = commands::macro_write(GamepadMode::Windows, 0, 1, &m.wire_steps()).unwrap();
    assert_eq!(w.len(), 13, "416 / 32");
    let head = |i: usize| w[i].report[..18].iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(head(0), "81040301000320009d9fa011000000100000");
    assert_eq!(head(1), "8104030100032000af81a011000020100000");
    assert_eq!(head(12), "810403010003200034efa011000080110000");
    for r in &w {
        let crc = u16::from_le_bytes([r.report[8], r.report[9]]);
        assert_eq!(crc, crc16_modbus(&r.report[18..50]), "chunk CRC covers the 32 data bytes");
        assert!(Ack::Controller { cmd: 3, sub: 1 }.matches(&[2, 4, 4, 0, 3, 1, 32, 0]));
    }
    // the 390 step bytes are followed by zero padding
    assert!(w[12].report[18 + 6..18 + 32].iter().all(|&b| b == 0));
}

#[test]
fn macro_erase_and_read_requests() {
    let e = commands::macro_erase(GamepadMode::Windows, 2, 3).unwrap();
    let hex: String = e.report[..18].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, "810404010203001000000000000000300000", "u32 4096 at [6..9], offset 3*4096, no CRC");
    assert_eq!(e.timeout_ms, commands::SLOW_TIMEOUT_MS);
    let r = commands::macro_read(GamepadMode::Windows, 0, 1, 39).unwrap();
    assert_eq!(r.len(), 13);
    assert_eq!(usize::from(r[12].report[6]), 390 - 12 * 32, "last chunk is the remainder");
    assert_eq!(u32::from_le_bytes(r[1].report[14..18].try_into().unwrap()), 4096 + 32);
    assert_eq!(u32::from_le_bytes(r[1].report[10..14].try_into().unwrap()), 390);
}

/// The flash address of a macro command, as the firmware (1.10) works it out: it checks nothing.
fn macro_address(r: &Request) -> u32 {
    let base = match r.report[5] {
        3 => 0x18,
        1 => 0x1B,
        b => panic!("bank {b}"),
    };
    (u32::from(r.report[4]) + base) * 0x4000 + u32::from_le_bytes(r.report[14..18].try_into().unwrap())
}

/// Why: in the Bluetooth bank the macros of the third slot lie on the pairings and the calibration of
/// the radio, and the firmware does not refuse it. The same is true for a slot or index too high and
/// for more steps than fit.
#[test]
fn macro_requests_stay_inside_the_macro_area() {
    let steps = [0u8; macros::MAX_STEPS * macros::STEP_LEN];
    let all = |bank, slot, j| -> Result<Vec<Request>, MacroError> {
        let mut r = vec![commands::macro_erase(bank, slot, j)?];
        r.extend(commands::macro_write(bank, slot, j, &steps)?);
        r.extend(commands::macro_read(bank, slot, j, macros::MAX_STEPS as u16)?);
        Ok(r)
    };
    for bank in [0, 1, 2, 3, 4, 0xFFFF].map(GamepadMode::from_raw) {
        for (slot, j) in (0..=8).flat_map(|s| (0..=8).map(move |j| (s, j))) {
            let got = all(bank, slot, j);
            if bank != GamepadMode::Windows {
                assert_eq!(got, Err(MacroError::WrongBank), "{bank:?} {slot} {j}");
                assert_eq!(commands::macro_write(bank, slot, j, &steps), Err(MacroError::WrongBank));
                assert_eq!(commands::macro_read(bank, slot, j, 1), Err(MacroError::WrongBank));
            } else if slot > 2 || j > 3 {
                assert_eq!(got, Err(MacroError::BadIndex), "{slot} {j}");
                assert_eq!(commands::macro_write(bank, slot, j, &steps), Err(MacroError::BadIndex));
                assert_eq!(commands::macro_read(bank, slot, j, 1), Err(MacroError::BadIndex));
            } else {
                let block = 0x60000 + 0x4000 * u32::from(slot) + 0x1000 * u32::from(j);
                for r in got.unwrap() {
                    let (at, len) = (macro_address(&r), u32::from(r.report[6]) + 256 * u32::from(r.report[7]));
                    assert!(at >= block && at + len <= block + 0x1000, "{at:#x} + {len:#x}");
                }
            }
        }
    }
    assert!(commands::macro_write(GamepadMode::Windows, 2, 3, &[0; 2001]).is_err());
    assert!(commands::macro_read(GamepadMode::Windows, 2, 3, 201).is_err());
}

#[test]
fn macro_upload_hides_the_record_until_the_steps_are_written() {
    let current = Config::from_slice(IMG_02).unwrap();
    let up = MacroUpload {
        slot: 0,
        index: 1,
        name: "jump".into(),
        trigger: Output::P1,
        file: MacroFile::parse_ini(JUMP_INI).unwrap(),
    };
    let r = macros::upload_plan(&current, &up).unwrap();
    let rec = &r.config.slots[0].macros.records[1];
    assert_eq!((rec.max_steps, rec.offset, rec.key_map), (39, 4096, Output::P1));
    assert_eq!((rec.gamepad_mode, rec.cycles_num, rec.interval_ms), (3, 1, 0));
    assert_eq!(rec.name.text().as_deref(), Some("jump"));
    assert!(r.config.slots[0].macros.marker.is_enabled(), "the app only reads macros of an enabled record");
    assert_eq!(r.config.slots[0].macros.total_cnt, 2, "reaches the second record");
    let hidden = &r.hidden.slots[0].macros;
    assert_eq!((hidden.records[1].max_steps, hidden.records[1].key_map), (0, Output::Disabled));
    assert_eq!((hidden.used().len(), hidden.incomplete()[0].0), (0, 1));
    assert_eq!(hidden.records[1].name.text().as_deref(), Some("jump"), "so that the user knows which one it was");
    // Small writes: in a full one the border of two packets runs through a button code.
    assert_eq!(plan::write_plan(&current, &r.hidden).unwrap().kind, PlanKind::Partial);
    assert_eq!(plan::write_plan(&r.hidden, &r.config).unwrap().kind, PlanKind::Partial);
    // the steps: enter, erase, 13 chunks, leave
    assert_eq!(r.data.steps.len(), 1 + 1 + 13 + 1);
    assert_eq!(&r.data.steps[1].report[2..4], &[4, 1]);
    assert_eq!(&r.data.steps[2].report[2..4], &[3, 1]);
    let bad = MacroUpload { slot: 3, ..up.clone() };
    assert!(macros::upload_plan(&current, &bad).is_err());
    let empty = MacroUpload { file: MacroFile { steps: vec![], ..up.file.clone() }, ..up.clone() };
    assert!(macros::upload_plan(&current, &empty).is_err());
    // A macro that repeats without end can be told from a cleared record as well.
    let endless = MacroUpload { file: MacroFile { cycles: 0, ..up.file.clone() }, ..up };
    let r = macros::upload_plan(&current, &endless).unwrap();
    assert_eq!((r.hidden.slots[0].macros.incomplete().len(), r.config.slots[0].macros.records[1].cycles_num), (1, 0));
    // Why: if the upload breaks off, this record is all that is left to write the macro again from.
    assert!(is_endless(r.hidden.slots[0].macros.records[1].cycles_num));
    let cleared = macros::unbind(&r.hidden, 0, 1).unwrap();
    assert!(cleared.slots[0].macros.incomplete().is_empty());
}

/// Why: the firmware looks at the first `total_cnt` records only. A macro behind a gap has to be found,
/// also while another one is hidden, and the note about a broken upload must survive other saves.
#[test]
fn total_cnt_reaches_the_last_macro_whatever_is_before_it() {
    let mut config = Config::from_slice(IMG_02).unwrap();
    let up = |index| MacroUpload {
        slot: 0,
        index,
        name: "jump".into(),
        trigger: [Output::P1, Output::P2, Output::P3][usize::from(index)],
        file: MacroFile::parse_ini(JUMP_INI).unwrap(),
    };
    for index in 0..2 {
        config = macros::upload_plan(&config, &up(index)).unwrap().config;
    }
    assert_eq!(macros::unbind(&config, 0, 0).unwrap().slots[0].macros.total_cnt, 2);
    assert_eq!(macros::unbind(&config, 0, 1).unwrap().slots[0].macros.total_cnt, 1);
    let hidden = macros::upload_plan(&config, &up(0)).unwrap().hidden;
    assert_eq!(hidden.slots[0].macros.total_cnt, 2);
    let other = macros::upload_plan(&hidden, &up(2)).unwrap().config;
    assert_eq!((other.slots[0].macros.total_cnt, other.slots[0].macros.incomplete()[0].0), (3, 0));
    // The unused record before it is looked at too, so nothing may be left in it.
    let mut stale = macros::unbind(&config, 0, 0).unwrap().slots[0].macros;
    stale.records[0].key_map = Output::A;
    stale.tidy();
    assert_eq!((stale.total_cnt, stale.records[0].key_map), (2, Output::Disabled), "A would start nothing");
}

/// Firmware analysis: command 08 takes left in the length low byte and right in the high byte.
/// Swapped motors would make "test left" shake the wrong side, so the byte order is pinned.
#[test]
fn rumble_report_puts_left_then_right_into_the_length_field() {
    let r = commands::rumble_report(0x12, 0xAB);
    assert_eq!(&r[..8], &[0x81, 0x04, 0x08, 0x00, 0, 0, 0x12, 0xAB]);
    assert!(r[8..].iter().all(|&b| b == 0));
}

/// `5` would leave the rings of the Wuchang edition lit; the star button writes `6` on every edition.
#[test]
fn off_is_written_as_the_star_button_does_it() {
    let sent = |e| commands::led_effect_set(e).report;
    assert_eq!(sent(LedEffect::Off), sent(LedEffect::Other(6)));
    assert_ne!(sent(LedEffect::Off), sent(LedEffect::Other(5)));
}
