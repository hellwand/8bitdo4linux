//! The code of [`RINGS`](super::RINGS), as bytes with the source of each. It is our own.
//!
//! The second chip draws nothing while its effect is 7 or more, but it still takes message 05: a colour for each of the
//! 24 LEDs. 8BitDo's firmware never sends that one. This code does every 30 ms, if the second chip reports effect 7 or one
//! of 8 to 12, there is a valid record at 0x780E0, and the lights are to be on. After 5 minutes without input it lets them
//! breathe. It has 40 bytes of RAM behind the variables of 8BitDo's firmware (0x847780), which may hold anything at the
//! start.

pub(super) const CODE: [u8; 1268] = [
    // light:
    0xF0, 0x65, // tpush {r4,r5,r6,r7,lr}
    0xF4, 0x97, 0xD5, 0x99, // tjl 0x3B0    stock routine: the battery measurement, once per second
    0xEF, 0x0C, // tloadr r4, state
    0xEF, 0x08, // tloadr r0, last04
    0x05, 0x58, // tloadr r5, [r0, #0]
    0x21, 0x58, // tloadr r1, [r4, #0]
    0x8D, 0x02, // tcmp r5, r1
    0x28, 0xC0, // tjeq leave    this message 04 has had its frame
    0xF0, 0x08, // tloadr r0, reported
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x07, 0xA8, // tcmp r0, #7
    0x24, 0xC3, // tjcc leave    the second chip draws itself
    0xF1, 0x08, // tloadr r0, timer
    0x06, 0x58, // tloadr r6, [r0, #0]
    0x70, 0xEB, // tsubs r0, r6, r5
    0xF0, 0x09, // tloadr r1, ms8
    0x40, 0xEA, // tsubs r0, r0, r1
    0xF0, 0x09, // tloadr r1, ms14
    0x88, 0x02, // tcmp r0, r1
    0x1C, 0xC8, // tjhi leave    only 8 to 22 ms after message 04, the next one comes after 30 ms
    0xE8, 0x08, // tloadr r0, last17
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x30, 0xEA, // tsubs r0, r6, r0
    0xEE, 0x09, // tloadr r1, ms6
    0x40, 0xEA, // tsubs r0, r0, r1
    0xEE, 0x09, // tloadr r1, ms1
    0x88, 0x02, // tcmp r0, r1
    0x14, 0xC3, // tjcc leave    message 17 (motion, every 7.5 ms) is due: let it go first
    0xE5, 0x08, // tloadr r0, last06
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x30, 0xEA, // tsubs r0, r6, r0
    0xEC, 0x09, // tloadr r1, ms498
    0x88, 0x02, // tcmp r0, r1
    0x0E, 0xC8, // tjhi leave    the same for message 06, every 500 ms
    0x60, 0x58, // tloadr r0, [r4, #4]
    0x30, 0xEA, // tsubs r0, r6, r0
    0x0B, 0xC4, // tjmi leave    another message may still be on the wire
    0xE3, 0x08, // tloadr r0, sender
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0xC0, 0xF7, // tshftls r0, r0, #31
    0x07, 0xC5, // tjpl leave    it is: a short one that came behind a long one has set the time too early
    0x25, 0x50, // tstorer r5, [r4, #0]
    0xE0, 0x08, // tloadr r0, shown
    0x01, 0x48, // tloadrb r1, [r0, #0]
    0x01, 0xA9, // tcmp r1, #1
    0x02, 0xC1, // tjne leave    on the dock: the second chip shows black
    0x01, 0x4B, // tloadrb r1, [r0, #12]
    0x00, 0xA9, // tcmp r1, #0
    0x00, 0xC0, // tjeq settings    not in factory mode
    // leave:
    0xF0, 0x6D, // tpop {r4,r5,r6,r7,pc}
    // settings:
    0x25, 0xEC, // tmovs r5, r4
    0x14, 0xB5, // tadds r5, #20    r5 = record in RAM, from here on
    0x28, 0x4C, // tloadrb r0, [r5, #16]
    0x01, 0xB0, // tadds r0, #1
    0x28, 0x44, // tstorerb r0, [r5, #16]
    0xC0, 0xF6, // tshftls r0, r0, #27
    0x0A, 0xC1, // tjne check
    0xEE, 0x29, // tloadrh r6, [r5, #14]
    0xE0, 0x08, // tloadr r0, place
    0x29, 0xEC, // tmovs r1, r5
    0x10, 0xA2, // tmovs r2, #16
    0x02, 0x90, 0x8E, 0x9C, // tjl 0xE99C    stock routine: read r2 bytes of flash from r0 to r1
    0xE8, 0x29, // tloadrh r0, [r5, #14]
    0xB0, 0x02, // tcmp r0, r6
    0x01, 0xC0, // tjeq check
    0x00, 0xA0, // tmovs r0, #0
    0xE0, 0x24, // tstorerh r0, [r4, #38]    somebody is choosing colours: do not breathe now
    // check:
    0x2B, 0xEC, // tmovs r3, r5
    0x00, 0x90, 0x64, 0x9E, // tjl valid
    0x00, 0xA8, // tcmp r0, #0
    0xE7, 0xC1, // tjne leave
    0x00, 0x90, 0x58, 0x9E, // tjl star_which
    0x01, 0xB8, // tsubs r0, #1
    0x04, 0xA8, // tcmp r0, #4
    0xE2, 0xC8, // tjhi leave    the star button has chosen one of 8BitDo's, or there is an unknown number
    // One frame. Stack: +0 brightness 1-256, +28 what breathing leaves of it 16-256, +4 effect 0-4, +8 speed, +12 first colour of this LED, +16 colours,
    // +24 what the effect needs
    0x88, 0x60, // tsub sp, #32
    0x01, 0x30, // tstorer r0, [sp, #4]
    0x69, 0x49, // tloadrb r1, [r5, #5]
    0x2B, 0xEC, // tmovs r3, r5
    0x08, 0xB3, // tadds r3, #8    r1 = speed, r3 = both colours: 6 bytes
    0x2A, 0x49, // tloadrb r2, [r5, #4]
    0x01, 0xBA, // tsubs r2, #1
    0x82, 0x02, // tcmp r2, r0
    0x03, 0xC0, // tjeq stored    the record is for this effect
    0xC3, 0xF0, // tshftls r3, r0, #3    it is for another one: only its brightness counts
    0xBE, 0x0A, // tloadr r2, looks_at
    0x9B, 0xE8, // tadds r3, r3, r2
    0x99, 0x49, // tloadrb r1, [r3, #6]
    // stored:
    0x02, 0x31, // tstorer r1, [sp, #8]
    0x18, 0x58, // tloadr r0, [r3, #0]
    0x04, 0x30, // tstorer r0, [sp, #16]
    0x58, 0x58, // tloadr r0, [r3, #4]
    0x05, 0x30, // tstorer r0, [sp, #20]
    0xC9, 0xF0, // tshftls r1, r1, #3
    0xA0, 0x29, // tloadrh r0, [r4, #12]
    0x40, 0xE8, // tadds r0, r0, r1
    0xA0, 0x21, // tstorerh r0, [r4, #12]    phase
    0xA9, 0x49, // tloadrb r1, [r5, #6]
    0x01, 0xB1, // tadds r1, #1
    0x00, 0x31, // tstorer r1, [sp, #0]
    0x00, 0x90, 0xC2, 0x99, // tjl breathing
    0x07, 0x37, // tstorer r7, [sp, #28]
    // less green if there is more red: green - green * (red - green) / (2 * red)
    0x04, 0x7B, // tadd r3, sp, #16
    0x02, 0xA7, // tmovs r7, #2
    0x18, 0x48, // warm: tloadrb r0, [r3, #0]    green
    0x59, 0x48, // tloadrb r1, [r3, #1]    red
    0x0A, 0xEA, // tsubs r2, r1, r0
    0x06, 0xC9, // tjls not_warm
    0x42, 0x03, // tmuls r2, r0
    0x49, 0xF0, // tshftls r1, r1, #1
    0x52, 0xEA, // divide: tsubs r2, r2, r1    the result is an eighth of red at most: 31 rounds
    0x01, 0xC3, // tjcc divided
    0x01, 0xB8, // tsubs r0, #1
    0xFB, 0x87, // tj divide
    // divided:
    0x18, 0x40, // tstorerb r0, [r3, #0]
    // not_warm:
    0x03, 0xB3, // tadds r3, #3
    0x01, 0xBF, // tsubs r7, #1
    0xF1, 0xC1, // tjne warm
    // sparks: fade, and light new ones
    0x01, 0x38, // tloadr r0, [sp, #4]
    0x02, 0xA8, // tcmp r0, #2
    0x23, 0xC1, // tjne battery
    0xA6,
    0x58, // tloadr r6, [r4, #8]    r6 = random number. It may be anything after a start, also the same each time,
    0xB8, 0x08, // tloadr r0, timer    so the time of this frame goes into it
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x36, 0xE8, // tadds r6, r6, r0
    0x02, 0x3F, // tloadr r7, [sp, #8]
    0x08, 0xB7, // tadds r7, #8
    0xBF, 0xF1, // tshftls r7, r7, #6    r7 = chance of a dark one to be lit in this frame, of 65536: 1/128 to 1/4
    0x0E, 0xA3, // tmovs r3, #14
    0xE2, 0xE8, // one: tadds r2, r4, r3
    0x50, 0x48, // tloadrb r0, [r2, #1]
    0x81, 0xF0, // tshftls r1, r0, #2
    0x40, 0xE8, // tadds r0, r0, r1
    0xC0, 0xF8, // tshftrs r0, r0, #3    five eighths of the last frame: 255 159 99 61 38 23
    0x10, 0xA8, // tcmp r0, #16
    0x0F, 0xC2, // tjcs keep
    0xA8,
    0x09, // tloadr r1, factor    * (4n + 1) + an odd number goes through all 2^32 numbers, so it cannot get stuck
    0x4E, 0x03, // tmuls r6, r1
    0xFF, 0xB6, // tadds r6, #255
    0x31, 0xFC, // tshftrs r1, r6, #16    the upper half is the better one
    0x00, 0xA0, // tmovs r0, #0
    0xB9, 0x02, // tcmp r1, r7
    0x08, 0xC2, // tjcs keep
    0xA4, 0x09, // tloadr r1, factor
    0x4E, 0x03, // tmuls r6, r1
    0xFF, 0xB6, // tadds r6, #255
    0x31, 0xFC, // tshftrs r1, r6, #16
    0x30, 0xA0, // tmovs r0, #48
    0x41, 0x03, // tmuls r1, r0
    0x09, 0xFC, // tshftrs r1, r1, #16    0-47, all as likely
    0x11, 0x40, // tstorerb r1, [r2, #0]
    0xFF, 0xA0, // tmovs r0, #255
    0x50, 0x40, // keep: tstorerb r0, [r2, #1]
    0x02, 0xB3, // tadds r3, #2
    0x14, 0xAB, // tcmp r3, #20
    0xE4, 0xC1, // tjne one
    0xA6, 0x50, // tstorer r6, [r4, #8]
    // battery:    how much of a ring is lit, 256 per LED: percent * 31, 100 is more than 12 LEDs
    0xAE, 0x08, // tloadr r0, percent
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x41, 0xF1, // tshftls r1, r0, #5
    0x09, 0xEA, // tsubs r1, r1, r0
    0xAD, 0x08, // tloadr r0, usb_power
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x80, 0xF7, // tshftls r0, r0, #30
    0x02, 0xC5, // tjpl no_cable
    0xA0, 0x29, // tloadrh r0, [r4, #12]
    0x80, 0xF9, // tshftrs r0, r0, #6
    0x09, 0xE8, // tadds r1, r1, r0    on the cable it runs up to 4 LEDs ahead, again and again
    // no_cable:
    0x06, 0x31, // tstorer r1, [sp, #24]
    0xAA, 0x0D, // tloadr r5, buffer    r5 = place for the next LED, r6 = its number
    0x00, 0xA6, // tmovs r6, #0
    // led:    r7 = LED within its ring, r2 = ring
    0x37, 0xEC, // tmovs r7, r6
    0x00, 0xA2, // tmovs r2, #0
    0x0C, 0xAE, // tcmp r6, #12
    0x01, 0xC3, // tjcc left
    0x0C, 0xBF, // tsubs r7, #12
    0x01, 0xA2, // tmovs r2, #1
    // left:
    0x01, 0x38, // tloadr r0, [sp, #4]
    0x01, 0xA8, // tcmp r0, #1
    0x09, 0xC3, // tjcc rainbow
    0x21, 0xC0, // tjeq comet
    0x03, 0xA8, // tcmp r0, #3
    0x01, 0xC3, // tjcc to_sparks
    0x01, 0xC0, // tjeq level
    0x41, 0x80, // tj sticks
    // to_sparks:
    0xA2, 0x80, // tj sparks
    // level:    battery: r0 = level 0-255 between second and first colour
    0x06, 0x38, // tloadr r0, [sp, #24]
    0x39, 0xF2, // tshftls r1, r7, #8
    0x40, 0xEA, // tsubs r0, r0, r1
    0xB7, 0x80, // tj limit
    // rainbow:    the colour goes around once per ring and moves
    0x55, 0xA0, // tmovs r0, #85
    0x78, 0x03, // tmuls r0, r7
    0x80, 0xF8, // tshftrs r0, r0, #2
    0xA1, 0x29, // tloadrh r1, [r4, #12]
    0x09, 0xFA, // tshftrs r1, r1, #8
    0x40, 0xE8, // tadds r0, r0, r1    r0 = hue
    0x00, 0xA3, // tmovs r3, #0
    0x04, 0x7A, // tadd r2, sp, #16
    0x01, 0xF6, // hue: tshftls r1, r0, #24
    0x09, 0xFE, // tshftrs r1, r1, #24
    0x80, 0xB9, // tsubs r1, #128
    0x00, 0xC5, // tjpl above
    0x49, 0x02, // tnegs r1, r1
    0x4F, 0xF0, // above: tshftls r7, r1, #1
    0xC9, 0xE9, // tadds r1, r1, r7
    0x81, 0xB9, // tsubs r1, #129    3 * distance - 129: 0 for a third of the circle, 255 at the top
    0x00, 0xC5, // tjpl lit
    0x00, 0xA1, // tmovs r1, #0
    0xD1, 0x14, // lit: tstorerb r1, [r2, r3]
    0x55, 0xB0, // tadds r0, #85
    0x01, 0xB3, // tadds r3, #1
    0x03, 0xAB, // tcmp r3, #3
    0xF0, 0xC1, // tjne hue
    0xFF, 0xA0, // tmovs r0, #255
    0xA4, 0x80, // tj paint
    // comet:    one figure of eight: left ring from its right side clockwise, right ring from its left
    0x00, 0xAA, // tcmp r2, #0    side the other way. Both go down in the middle, as the two lines of an 8 do
    0x03, 0xC1, // tjne right_way
    0x09, 0xBF, // tsubs r7, #9
    0x06, 0xC5, // tjpl on_way
    0x0C, 0xB7, // tadds r7, #12
    0x04, 0x80, // tj on_way
    // right_way:
    0x0E, 0xA0, // tmovs r0, #14
    0xC7, 0xEB, // tsubs r7, r0, r7
    0x0C, 0xAF, // tcmp r7, #12
    0x00, 0xC2, // tjcs on_way
    0x0C, 0xB7, // tadds r7, #12
    0xA0, 0x29, // on_way: tloadrh r0, [r4, #12]    r7 = 0-23, place on the way
    0x41, 0xF0, // tshftls r1, r0, #1
    0x40, 0xE8, // tadds r0, r0, r1
    0x40, 0xF9, // tshftrs r0, r0, #5    head, 256 per LED, 0-6143
    0x39, 0xF2, // tshftls r1, r7, #8
    0x40, 0xEA, // tsubs r0, r0, r1    how far the head is ahead of this LED
    0x02, 0xC5, // tjpl ahead
    0x18, 0xA1, // tmovs r1, #24
    0x09, 0xF2, // tshftls r1, r1, #8
    0x40, 0xE8, // tadds r0, r0, r1
    0x17, 0xA1, // ahead: tmovs r1, #23
    0x09, 0xF2, // tshftls r1, r1, #8
    0x41, 0xEA, // tsubs r1, r0, r1
    0x08, 0xC5, // tjpl front    the LED that the head is just coming to gets brighter
    0x15, 0xA1, // tmovs r1, #21    tail of 12 LEDs
    0x48, 0x03, // tmuls r0, r1
    0x00, 0xFA, // tshftrs r0, r0, #8
    0xFF, 0xA1, // tmovs r1, #255
    0x08, 0xEA, // tsubs r0, r1, r0
    0x64, 0xC4, // tjmi dark
    0x40, 0x03, // tmuls r0, r0
    0x00, 0xFA, // tshftrs r0, r0, #8
    0x82, 0x80, // tj paint
    0x08, 0xEC, // front: tmovs r0, r1
    0x80, 0x80, // tj paint
    // Like the stock effect 2, but each ring shows only its own side: the stick if it is moved, else the trigger if it is pressed,
    // else D-pad or A B X Y and the click of the stick. First colour on the second one. The values come from the second chip, so
    // settings of a profile (swapped or inverted sticks) change nothing here.
    // sticks:
    0x6F,
    0x0B, // tloadr r3, stick_at    two bytes per axis, the upper one: x 255 = left, y 255 = down, 127 = middle
    0x90, 0xF0, // tshftls r0, r2, #2
    0x1B, 0xE8, // tadds r3, r3, r0
    0x58, 0x48, // tloadrb r0, [r3, #1]
    0x7F, 0xB8, // tsubs r0, #127
    0x00, 0xC5, // tjpl x_plus
    0x40, 0x02, // tnegs r0, r0
    0xD9, 0x48, // x_plus: tloadrb r1, [r3, #3]
    0x7F, 0xB9, // tsubs r1, #127
    0x00, 0xC5, // tjpl y_plus
    0x49, 0x02, // tnegs r1, r1
    0x88, 0x02, // y_plus: tcmp r0, r1
    0x02, 0xC2, // tjcs sorted
    0x03, 0xEC, // tmovs r3, r0
    0x08, 0xEC, // tmovs r0, r1
    0x19, 0xEC, // tmovs r1, r3
    0x4B, 0xF0, // sorted: tshftls r3, r1, #1
    0xC9, 0xE8, // tadds r1, r1, r3
    0xC9, 0xF8, // tshftrs r1, r1, #3
    0x40,
    0xE8, // tadds r0, r0, r1    r0 = how far the stick is moved: larger one + 3/8 of the smaller one, up to 7 % wrong
    0x0E, 0xA8, // tcmp r0, #14
    0x16, 0xC3, // tjcc trigger
    0x80, 0xF1, // tshftls r0, r0, #6
    0x40, 0x02, // tnegs r0, r0
    0x63, 0x0B, // tloadr r3, stick_at
    0x92, 0xF0, // tshftls r2, r2, #2
    0x9B, 0xE8, // tadds r3, r3, r2
    0x5F, 0x0A, // tloadr r2, sines_at
    0xD2, 0xE9, // tadds r2, r2, r7
    0x59, 0x48, // tloadrb r1, [r3, #1]
    0x7F, 0xB9, // tsubs r1, #127
    0x17, 0x48, // tloadrb r7, [r2, #0]
    0x40, 0xBF, // tsubs r7, #64
    0x79, 0x03, // tmuls r1, r7
    0x49, 0xF0, // tshftls r1, r1, #1
    0x40, 0xE8, // tadds r0, r0, r1
    0xD9, 0x48, // tloadrb r1, [r3, #3]
    0x7F, 0xB9, // tsubs r1, #127
    0xD7, 0x48, // tloadrb r7, [r2, #3]
    0x40, 0xBF, // tsubs r7, #64
    0x79, 0x03, // tmuls r1, r7
    0x49, 0xF0, // tshftls r1, r1, #1
    0x40,
    0xE8, // tadds r0, r0, r1    64 * way * (2 * cos - 1): all of it towards the stick, nothing 60 degrees beside
    0x40, 0xE1, // tasrs r0, r0, #5
    0x4D, 0x80, // tj limit
    // trigger:
    0x68, 0x0B, // tloadr r3, keys
    0x1B, 0x58, // tloadr r3, [r3, #0]
    0x18, 0xEC, // tmovs r0, r3
    0xC0, 0xFC, // tshftrs r0, r0, #19    LT, RT as a switch: pressed all the way
    0xD0, 0x00, // tshftrs r0, r2
    0xC0, 0xF7, // tshftls r0, r0, #31
    0x0C, 0xC1, // tjne all_the_way
    0x09, 0xA1, // tmovs r1, #9
    0x51, 0x03, // tmuls r1, r2
    0x52, 0x08, // tloadr r0, left_mark
    0x40, 0xEA, // tsubs r0, r0, r1
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x01, 0xA8, // tcmp r0, #1
    0x0E, 0xC0, // tjeq side_keys    the game does not see it either
    0x52, 0x08, // tloadr r0, stick_at
    0x80, 0xE8, // tadds r0, r0, r2
    0x00, 0x4A, // tloadrb r0, [r0, #8]
    0x0B, 0xA8, // tcmp r0, #11
    0x01, 0xC2, // tjcs pressed
    0x08, 0x80, // tj side_keys
    // all_the_way:
    0xFF, 0xA0, // tmovs r0, #255
    // pressed:    the upper half from left to right, LEDs 3 to 9
    0x03, 0xBF, // tsubs r7, #3
    0x1B, 0xC4, // tjmi dark
    0xC1, 0xF0, // tshftls r1, r0, #3
    0x08, 0xEA, // tsubs r0, r1, r0
    0x39, 0xF2, // tshftls r1, r7, #8
    0xC9, 0xEB, // tsubs r1, r1, r7
    0x40, 0xEA, // tsubs r0, r0, r1
    0x30, 0x80, // tj limit
    // side_keys:    r3 = buttons. Each of the four has three LEDs
    0x01, 0xB7, // tadds r7, #1
    0x0B, 0xA0, // tmovs r0, #11
    0x47, 0x03, // tmuls r7, r0
    0x7F, 0xF9, // tshftrs r7, r7, #5
    0x03, 0xA0, // tmovs r0, #3
    0x07, 0x00, // tands r7, r0    r7 = 0-3: down left up right
    0x19, 0xEC, // tmovs r1, r3
    0xD1, 0x00, // tshftrs r1, r2    the click of the stick: up, as in the stock effect
    0x89, 0xFA, // tshftrs r1, r1, #10
    0x02, 0xAF, // tcmp r7, #2
    0x00, 0xC0, // tjeq click
    0x00, 0xA1, // tmovs r1, #0
    0x92, 0xF0, // click: tshftls r2, r2, #2
    0xBF, 0xE8, // tadds r7, r7, r2
    0x3F, 0x08, // tloadr r0, bits_at
    0xC0, 0x1D, // tloadrb r0, [r0, r7]
    0xC3, 0x00, // tshftrs r3, r0
    0x19, 0x03, // tors r1, r3
    0xC9, 0xF7, // tshftls r1, r1, #31
    0x01, 0xC0, // tjeq dark
    0xFF, 0xA0, // tmovs r0, #255
    0x20, 0x80, // tj paint
    0x00, 0xA0, // dark: tmovs r0, #0
    0x1E, 0x80, // tj paint
    // sparks:    the brightest of the three that is on this LED
    0x31, 0xEC, // tmovs r1, r6
    0x17, 0xB1, // tadds r1, #23    r1 = a pair that begins one LED before this one
    0x00, 0xAF, // tcmp r7, #0
    0x00, 0xC1, // tjne within
    0x0C, 0xB1, // tadds r1, #12    before the first one of a ring is its last one
    0x37, 0xEC, // within: tmovs r7, r6
    0x18, 0xB7, // tadds r7, #24    r7 = a pair that begins here
    0x00, 0xA0, // tmovs r0, #0
    0x0E, 0xA3, // tmovs r3, #14
    0xE2, 0x1C, // each: tloadrb r2, [r4, r3]
    0xB2, 0x02, // tcmp r2, r6
    0x03, 0xC0, // tjeq here
    0xBA, 0x02, // tcmp r2, r7
    0x01, 0xC0, // tjeq here
    0x8A, 0x02, // tcmp r2, r1
    0x04, 0xC1, // tjne not_here
    0xE2, 0xE8, // here: tadds r2, r4, r3
    0x52, 0x48, // tloadrb r2, [r2, #1]
    0x82, 0x02, // tcmp r2, r0
    0x00, 0xC9, // tjls not_here
    0x10, 0xEC, // tmovs r0, r2
    // not_here:
    0x02, 0xB3, // tadds r3, #2
    0x14, 0xAB, // tcmp r3, #20
    0xF0, 0xC1, // tjne each
    0x05, 0x80, // tj paint
    0x00, 0xA8, // limit: tcmp r0, #0
    0x00, 0xCA, // tjge not_dark
    0x00, 0xA0, // tmovs r0, #0
    // not_dark:
    0xFF, 0xA8, // tcmp r0, #255
    0x00, 0xC9, // tjls paint
    0xFF, 0xA0, // tmovs r0, #255
    // paint:    r0 = level 0-255
    0xC1, 0xF9, // tshftrs r1, r0, #7
    0x47, 0xE8, // tadds r7, r0, r1    r7 = 0-256
    0x04, 0x7A, // tadd r2, sp, #16
    0x03, 0xA3, // tmovs r3, #3
    // channel:
    0xD0, 0x48, // tloadrb r0, [r2, #3]
    0x11, 0x48, // tloadrb r1, [r2, #0]
    0x09, 0xEA, // tsubs r1, r1, r0
    0x79, 0x03, // tmuls r1, r7
    0x09, 0xE2, // tasrs r1, r1, #8
    0x40, 0xE8, // tadds r0, r0, r1
    0x00, 0x39, // tloadr r1, [sp, #0]
    0x48, 0x03, // tmuls r0, r1
    0x40, 0xFA, // tshftrs r0, r0, #9    half, like the stock firmware does with every colour: never above 127
    0x05, 0xC0, // tjeq black
    0x07, 0x39, // tloadr r1, [sp, #28]
    0x48, 0x03, // tmuls r0, r1
    0x80, 0xB0, // tadds r0, #128
    0x00, 0xFA, // tshftrs r0, r0, #8    256: the same as before
    0x00, 0xC1, // tjne black
    0x01, 0xA0, // tmovs r0, #1    what is lit does not go out while it breathes
    0x28, 0x40, // black: tstorerb r0, [r5, #0]
    0x01, 0xB5, // tadds r5, #1
    0x01, 0xB2, // tadds r2, #1
    0x01, 0xBB, // tsubs r3, #1
    0xEA, 0xC1, // tjne channel
    0x01, 0xB6, // tadds r6, #1
    0x18, 0xAE, // tcmp r6, #24
    0x00, 0xC2, // tjcs drawn
    0x11, 0x87, // tj led
    // drawn:
    0x08, 0x60, // tadd sp, #32
    // Send it: 0x846D88 is the stock send buffer, length first
    0x32, 0x08, // tloadr r0, buffer
    0x08, 0xB8, // tsubs r0, #8
    0x4E, 0xA1, // tmovs r1, #78
    0x01, 0x50, // tstorer r1, [r0, #0]
    0x31, 0x09, // tloadr r1, head
    0x41, 0x50, // tstorer r1, [r0, #4]    AA 05 48 00
    0x4D, 0xA1, // tmovs r1, #77    sum of 05 48 00
    0x02, 0xEC, // tmovs r2, r0
    0x08, 0xB2, // tadds r2, #8
    0x13, 0x48, // sum: tloadrb r3, [r2, #0]
    0xC9, 0xE8, // tadds r1, r1, r3
    0x01, 0xB2, // tadds r2, #1
    0xAA, 0x02, // tcmp r2, r5
    0xFA, 0xC1, // tjne sum
    0x29, 0x20, // tstorerh r1, [r5, #0]
    0x20, 0x09, // tloadr r1, timer
    0x09, 0x58, // tloadr r1, [r1, #0]
    0x2B, 0x0A, // tloadr r2, on_wire
    0x89, 0xE8, // tadds r1, r1, r2
    0x61, 0x50, // tstorer r1, [r4, #4]
    0x03, 0x90, 0x0D, 0x9D, // tjl 0xFD84    stock routine: start the sender with this buffer
    0xF0, 0x6D, // tpop {r4,r5,r6,r7,pc}
    0x08, 0x07, 0x09, 0x06, 0x0D, 0x04, 0x05,
    0x0C, // bits: 8, 7, 9, 6, 13, 4, 5, 12    down left up right, then A X Y B as the stock effect 2 has them
    0x51, 0x6D, 0x7E, 0x7E, 0x6D, 0x51, 0x2F, 0x13, 0x02, 0x02, 0x13, 0x2F, 0x51, 0x6D,
    0x7E, // sines: 81, 109, 126, 126, 109, 81, 47, 19, 2, 2, 19, 47, 81, 109, 126    64 + 64 * sine of 15, 45, 75 ... degrees
    // What an effect looks like when the star button leads to it and the record is for another one: its colours can be black or make no
    // sense here. First and second colour (G R B), speed, 0. The same values as Rings::standard in 8bitdo4linux: 10, 20, 30, 15, 15 %.
    0x00, // .align 4
    0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x1A, 0x00, // looks: 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 26, 0    rainbow
    0x60, 0xFF, 0x00, 0x00, 0x00, 0x10, 0x33, 0x00, // 0x60, 0xFF, 0x00, 0x00, 0x00, 0x10, 51, 0    comet
    0xE0, 0xFF, 0xA0, 0x02, 0x08, 0x00, 0x4D, 0x00, // 0xE0, 0xFF, 0xA0, 0x02, 0x08, 0x00, 77, 0    sparks
    0xFF, 0x00, 0x20, 0x00, 0x18, 0x00, 0x26, 0x00, // 0xFF, 0x00, 0x20, 0x00, 0x18, 0x00, 38, 0    battery
    0xC0, 0x40, 0xFF, 0x00, 0x00, 0x10, 0x26, 0x00, // 0xC0, 0x40, 0xFF, 0x00, 0x00, 0x10, 38, 0    sticks
    0x84, 0xC3, 0x00, 0x00, // looks_at: looks
    0x6C, 0xC3, 0x00, 0x00, // bits_at: bits
    0x74, 0xC3, 0x00, 0x00, // sines_at: sines
    0xDC, 0x5F, 0x84,
    0x00, // left_mark: 0x845FDC    1: the left trigger does not count below 78. 9 bytes before it the same for the right one
    0x0D, 0x66, 0x19, 0x00, // factor: 1664525
    0x38, 0x6D, 0x84,
    0x00, // stick_at: 0x846D38    as the second chip sent them: left x y, right x y, 2 bytes each, then LT, RT, a byte each
    0x80, 0x77, 0x84, 0x00, // state: 0x847780
    0xF0, 0x5F, 0x84, 0x00, // last04: 0x845FF0    time of the last message 04
    0xA4, 0x5F, 0x84, 0x00, // last17: 0x845FA4    time of the last message 17
    0xA8, 0x5F, 0x84, 0x00, // last06: 0x845FA8    time of the last message 06
    0x5C, 0x71, 0x84, 0x00, // reported: 0x84715C    effect in the last input frame of the second chip
    0x34, 0x60, 0x84, 0x00, // shown: 0x846034    state in message 04; 12 bytes behind it the factory flag
    0x9E, 0x00, 0x80, 0x00, // sender: 0x80009E    bit 0: the serial line has nothing more to send
    0x40, 0x07, 0x80, 0x00, // timer: 0x800740    16 per microsecond
    0x00, 0xF4, 0x01, 0x00, // ms8: 128000
    0x00, 0x6B, 0x03, 0x00, // ms14: 224000
    0x40, 0x96, 0x01, 0x00, // ms6: 104000    6.5 ms
    0xC0, 0x5D, 0x00, 0x00, // ms1: 24000    1.5 ms
    0x40, 0xB4, 0x79, 0x00, // ms498: 7976000    498.5 ms
    0xE0, 0x80, 0x07, 0x00, // place: 0x780E0
    0xE8, 0x5F, 0x84, 0x00, // keys: 0x845FE8    buttons as in message 04
    0x89, 0x5F, 0x84, 0x00, // percent: 0x845F89    battery, as in the stock status answer
    0x98, 0x05, 0x80, 0x00, // usb_power: 0x800598    bit 1
    0x90, 0x6D, 0x84, 0x00, // buffer: 0x846D90    stock send buffer, behind length and head
    0xAA, 0x05, 0x48, 0x00, // head: 0x004805AA
    0x00, 0x37, 0x00, 0x00, // on_wire: 14080    78 bytes at 1 Mbaud and 0.1 ms, 0.88 ms
    // In front of every stock message. The stock firmware copies it into the send buffer without looking whether the
    // last one is still being sent. Only if that is a frame of ours it waits, 0.88 ms at most; else nothing changes.
    // In: r2, r1 = length, r3 = message. Out: r0 = r4 = buffer
    // before_send:
    0x0C, 0x0C, // tloadr r4, send_buffer
    0x60, 0x49, // tloadrb r0, [r4, #5]
    0x05, 0xA8, // tcmp r0, #5
    0x07, 0xC1, // tjne free
    0x0C, 0x08, // busy: tloadr r0, free_at
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x0A, 0x09, // tloadr r1, clock
    0x09, 0x58, // tloadr r1, [r1, #0]
    0x40, 0xEA, // tsubs r0, r0, r1    time left
    0x0B, 0x09, // tloadr r1, longest
    0x88, 0x02, // tcmp r0, r1
    0xF7, 0xC9, // tjls busy    over, or more than a frame can need (RAM damaged): go on, never hang here
    0x91, 0xF0, // free: tshftls r1, r2, #2    160 per byte and 0.1 ms
    0x89, 0xE8, // tadds r1, r1, r2
    0x49, 0xF1, // tshftls r1, r1, #5
    0x19, 0xA0, // tmovs r0, #25
    0x80, 0xF1, // tshftls r0, r0, #6
    0x09, 0xE8, // tadds r1, r1, r0
    0x04, 0x08, // tloadr r0, clock
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x09, 0xE8, // tadds r1, r1, r0
    0x04, 0x08, // tloadr r0, free_at
    0x01, 0x50, // tstorer r1, [r0, #0]
    0x11, 0xEC, // tmovs r1, r2
    0x20, 0xEC, // tmovs r0, r4
    0x70, 0x07, // tjex lr
    0x88, 0x6D, 0x84, 0x00, // send_buffer: 0x846D88
    0x40, 0x07, 0x80, 0x00, // clock: 0x800740
    0x84, 0x77, 0x84, 0x00, // free_at: 0x847784
    0x00, 0x37, 0x00, 0x00, // longest: 14080    as on_wire
    // Five minutes without input: breathe. Out: r7 = what is left of the light, 256 = all of it. Changes r0 to r3; r4 = state
    // breathing:
    0x01, 0xA7, // tmovs r7, #1
    0x3F, 0xF2, // tshftls r7, r7, #8    r7 = 256: all of the light
    0x21, 0x0A, // tloadr r2, started
    0x10, 0x48, // tloadrb r0, [r2, #0]
    0x00, 0xA8, // tcmp r0, #0
    0x38, 0xC0, // tjeq input    after a start (the count is random), a press of star, command 40
    0x20, 0x08, // tloadr r0, all_keys
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x00, 0xA8, // tcmp r0, #0
    0x34, 0xC1, // tjne input
    0x1F, 0x0B, // tloadr r3, all_sticks
    0x20, 0x09, // tloadr r1, right_mark
    0x48, 0x4A, // tloadrb r0, [r1, #9]
    0x01, 0xA8, // tcmp r0, #1
    0x02, 0xC0, // tjeq no_left    the game does not see it either
    0x18, 0x4A, // tloadrb r0, [r3, #8]
    0x0B, 0xA8, // tcmp r0, #11
    0x2C, 0xC2, // tjcs input
    // no_left:
    0x08, 0x48, // tloadrb r0, [r1, #0]
    0x01, 0xA8, // tcmp r0, #1
    0x02, 0xC0, // tjeq no_right
    0x58, 0x4A, // tloadrb r0, [r3, #9]
    0x0B, 0xA8, // tcmp r0, #11
    0x26, 0xC2, // tjcs input
    // no_right:
    0x07, 0xA1, // tmovs r1, #7
    0x58,
    0x1C, // axis: tloadrb r0, [r3, r1]    both sticks: 13 of 127 to each side are rest, as in the second chip
    0x72, 0xB8, // tsubs r0, #114
    0x1B, 0xA8, // tcmp r0, #27
    0x21, 0xC2, // tjcs input
    0x02, 0xB9, // tsubs r1, #2
    0xF9, 0xC5, // tjpl axis
    0xE3, 0x2C, // tloadrh r3, [r4, #38]
    0x01, 0xB3, // tadds r3, #1
    0x11, 0x09, // tloadr r1, five_minutes
    0x58, 0xEA, // tsubs r0, r3, r1
    0x1D, 0xC4, // tjmi counted
    0xB6, 0xA8, // tcmp r0, #182
    0x01, 0xC3, // tjcc breath
    0x0B, 0xEC, // tmovs r3, r1    one breath is over: the next one. So the count never gets further
    0x00, 0xA0, // tmovs r0, #0
    0x5B, 0xA8, // breath: tcmp r0, #91    down for 91 frames, up for 91, as the stock effects: 5.5 s together
    0x01, 0xC9, // tjls down
    0xB6, 0xA2, // tmovs r2, #182
    0x10, 0xEA, // tsubs r0, r2, r0
    0x2D, 0xA2, // down: tmovs r2, #45
    0x50, 0x03, // tmuls r0, r2
    0x40, 0xF9, // tshftrs r0, r0, #5    0-127
    0x02, 0xEC, // tmovs r2, r0
    0x42, 0x03, // tmuls r2, r0
    0x40, 0xF0, // tshftls r0, r0, #1
    0x40, 0x02, // tnegs r0, r0
    0xC0, 0xB0, // tadds r0, #192
    0xC0, 0xB0, // tadds r0, #192
    0x50, 0x03, // tmuls r0, r2
    0x40, 0xFB, // tshftrs r0, r0, #13    0-255, slow at both ends
    0x38, 0xEA, // tsubs r0, r7, r0
    0x40, 0x03, // tmuls r0, r0    squared, since the eye sees small differences best where it is dark
    0xF0, 0xA2, // tmovs r2, #240
    0x50, 0x03, // tmuls r0, r2
    0x00, 0xFC, // tshftrs r0, r0, #16
    0x10, 0xB0, // tadds r0, #16    256 down to 16: a sixteenth of the light always stays
    0x07, 0xEC, // tmovs r7, r0
    0x02, 0x80, // tj counted
    0x00, 0xA3, // input: tmovs r3, #0
    0x01, 0xA0, // tmovs r0, #1
    0x10, 0x40, // tstorerb r0, [r2, #0]
    // counted:
    0xE3, 0x24, // tstorerh r3, [r4, #38]
    0x70, 0x07, // tjex lr
    0xAC, 0x26, 0x00, 0x00, // five_minutes: 9900    frames, one every 30 ms. The number of the stock effects
    0x7F, 0x77, 0x84, 0x00, // started: 0x84777F    0 after a start
    0xE8, 0x5F, 0x84, 0x00, // all_keys: 0x845FE8    as keys
    0x38, 0x6D, 0x84, 0x00, // all_sticks: 0x846D38    as stick_at
    0xD3, 0x5F, 0x84, 0x00, // right_mark: 0x845FD3    see left_mark
];

/// The star button.
pub(super) const STAR: [u8; 468] = [
    // With a valid record it goes through all effects, in every edition: 2 dynamic, 3 fire ring, 4
    // custom, 6 off, 8 rainbow, 9 comet, 10 sparks, 11 battery, 12 sticks, 2 ... (7 = the effect in the record. The
    // program sets it, the button never does.) Without a valid record, on the dock and in factory mode everything is
    // as in the original.
    //
    // The main chip reads the button and tells the second chip about it only in message 04, every 30 ms. This code
    // stands in front of that message. It hides a short press from the second chip and tells it the new effect
    // itself, with message 19, as command 40 does. For the second chip that is the same as a press: the same two
    // routines, set and save. It draws nothing for 7 and more, but saves and reports the number like any other.
    //   - While the second chip saves, it neither hears nor says anything. So the number that was chosen last counts,
    //     not the report. 5 (another "off", which only a program sets) is followed by 8, as 6 is.
    //   - From one of ours to the next: the rings show it at once, the second chip is told 3 s after the last press.
    //     That saves saves. All other steps: told at once, or as soon as it speaks again if it is just saving.
    //   - Message lost: again after 240 ms, twice, then given up. Only the time counts in which the second chip
    //     speaks.
    //   - Command 40 from the PC while something is waiting: that is dropped, the PC wins (star_pc).
    // Held for a second: from then on the second chip sees the button, as in the original. So letting go leads to the
    // next one of its own effects (from ours: to the first), and 7 s later comes its reset, 8 s in all. With another
    // button: in 8BitDo's effects the second chip sees both (brightness, speed, preset). In ours nothing happens.
    // While it is hidden the second chip gets bit 31 instead, which nothing there looks at but the check whether it
    // is idle.
    //
    // RAM: three bytes behind the variables of the stock firmware. Its start code clears whole words up to 0x84777F,
    // the variables end at 0x84777C. So they are 0 after each start.
    //   0x84777D  effect that the button has chosen and the second chip has not reported yet. 0 = none
    //   0x84777E  state: 0 nothing, 1-33 star held that long (30 ms each), 0x40 star with another button, 0x41 the
    //     second chip sees it, 0x80-0xFF time since the last press; message 19 is sent at 0xE8, 0xF0 and 0xF8, as
    //     long as something is waiting
    //   0x84777F  1: the count of frames without input (+38) is right. 0: it has to start again
    0xF0, 0x65, // star: tpush {r4,r5,r6,r7,lr}
    0x81, 0x60, // tsub sp, #4
    0x66, 0x0C, // tloadr r4, star_keys    +0 buttons, +8 time of the last message 04
    0x67, 0x08, // tloadr r0, star_timer
    0x00, 0x58, // tloadr r0, [r0, #0]
    0xA1, 0x58, // tloadr r1, [r4, #8]
    0x40, 0xEA, // tsubs r0, r0, r1
    0x66, 0x09, // tloadr r1, star_30ms
    0x88, 0x02, // tcmp r0, r1
    0x45, 0xC9, // tjls star_out    no message 04 now
    0x65, 0x0D, // tloadr r5, star_own
    0x27, 0x58, // tloadr r7, [r4, #0]    r7 = buttons
    0x65, 0x08, // tloadr r0, star_reported
    0x06, 0x48, // tloadrb r6, [r0, #0]    r6 = effect of the second chip
    0x68, 0x48, // tloadrb r0, [r5, #1]
    0xB0, 0x02, // tcmp r0, r6
    0x01, 0xC1, // tjne star_open
    0x00, 0xA0, // tmovs r0, #0    it has the one that was chosen: done
    0x68, 0x40, // tstorerb r0, [r5, #1]
    // star_open:
    0xAA, 0x48, // tloadrb r2, [r5, #2]    r2 = state
    0xF8, 0xF3, // tshftls r0, r7, #15
    0x3B, 0xC4, // tjmi star_down
    // not pressed
    0x80, 0xAA, // tcmp r2, #128
    0x11, 0xC2, // tjcs star_wait
    0x41, 0xAA, // tcmp r2, #0x41
    0x01, 0xC1, // tjne star_mine
    0x00, 0xA0, // tmovs r0, #0    the second chip has seen the press and does what it likes
    0x68, 0x40, // tstorerb r0, [r5, #1]
    // star_mine:
    0x10, 0xEC, // tmovs r0, r2
    0x01, 0xB8, // tsubs r0, #1
    0x21, 0xA8, // tcmp r0, #33
    0x02, 0xC2, // tjcs star_idle    was not held, or that was no short press
    0x00, 0x90, 0x6D, 0x98, // tjl star_next
    0x68, 0x40, // tstorerb r0, [r5, #1]
    // star_idle:
    0xE8, 0xA2, // tmovs r2, #0xE8    at once
    0x07, 0xAE, // tcmp r6, #7
    0x03, 0xC3, // tjcc star_wait
    0x68, 0x48, // tloadrb r0, [r5, #1]
    0x07, 0xA8, // tcmp r0, #7
    0x00, 0xC3, // tjcc star_wait
    0x80, 0xA2, // tmovs r2, #0x80    from ours to ours: that has time
    // star_wait:
    0x68, 0x48, // tloadrb r0, [r5, #1]    r0 = what it shall get
    0x00, 0xA8, // tcmp r0, #0
    0x01, 0xC1, // tjne star_count
    0x00, 0xA2, // tmovs r2, #0
    0x51, 0x80, // tj star_send04
    // star_count:
    0xAA, 0x40, // tstorerb r2, [r5, #2]    also if it is silent now, or this press would count again
    0xE8, 0xAA, // tcmp r2, #0xE8
    0x09, 0xC3, // tjcc star_step
    0x53, 0x09, // tloadr r1, star_heard
    0x09, 0x28, // tloadrh r1, [r1, #0]
    0x09, 0xF5, // tshftls r1, r1, #20
    0x09,
    0xFE, // tshftrs r1, r1, #24    bits 4 to 11: 3,000 bytes at most come in 30 ms, so they are never the same by chance
    0x52, 0x08, // tloadr r0, star_last
    0x03, 0x48, // tloadrb r3, [r0, #0]
    0x01, 0x40, // tstorerb r1, [r0, #0]
    0x68, 0x48, // tloadrb r0, [r5, #1]
    0x99, 0x02, // tcmp r1, r3
    0x4E, 0xC0, // tjeq star_stock    it said nothing since the last look: it is saving. Do not count, do not send
    // star_step:
    0x11, 0xEC, // tmovs r1, r2
    0x01, 0xB1, // tadds r1, #1
    0xA9, 0x40, // tstorerb r1, [r5, #2]
    0xFF, 0xAA, // tcmp r2, #0xFF
    0x01, 0xC1, // tjne star_due
    0x00, 0xA1, // tmovs r1, #0    three times without success: leave it
    0x69, 0x40, // tstorerb r1, [r5, #1]
    // star_due:
    0xE8, 0xAA, // tcmp r2, #0xE8
    0x45, 0xC3, // tjcc star_stock
    0x51, 0xF7, // tshftls r1, r2, #29
    0x43, 0xC1, // tjne star_stock
    // message 19 in the place of this message 04
    0x00, 0x30, // tstorer r0, [sp, #0]
    0x44, 0x08, // tloadr r0, star_timer
    0x00, 0x58, // tloadr r0, [r0, #0]
    0xA0, 0x50, // tstorer r0, [r4, #8]
    0x19, 0xA0, // tmovs r0, #0x19
    0x00, 0x79, // tadd r1, sp, #0
    0x01, 0xA2, // tmovs r2, #1
    0xF4, 0x97, 0x14, 0x9C, // tjl 0x14C8    stock routine: send message r0 with r2 bytes from r1, once
    // star_out:
    0x01, 0x60, // tadd sp, #4
    0xF0, 0x6D, // tpop {r4,r5,r6,r7,pc}
    // star_down:    ---- pressed
    0x00, 0xAA, // tcmp r2, #0
    0x10, 0xC0, // tjeq star_begins
    0x80, 0xAA, // tcmp r2, #128
    0x0E, 0xC2, // tjcs star_begins
    0x40, 0xAA, // tcmp r2, #0x40
    0x28, 0xC2, // tjcs star_send04
    0x42, 0x08, // tloadr r0, star_bit
    0x87, 0x02, // tcmp r7, r0
    0x03, 0xC1, // tjne star_other
    0x01, 0xB2, // tadds r2, #1
    0x22, 0xAA, // tcmp r2, #34
    0x22, 0xC1, // tjne star_send04
    0x20, 0x80, // tj star_give
    // star_other:    another button with it
    0x00, 0x90, 0x3C, 0x98, // tjl star_base
    0x07, 0xA8, // tcmp r0, #7
    0x1C, 0xC3, // tjcc star_give    8BitDo's effect: the second chip does what it does with both
    0x40, 0xA2, // tmovs r2, #0x40
    0x1B, 0x80, // tj star_send04
    // star_begins:
    0x00, 0xA0, // tmovs r0, #0
    0xE8, 0x40, // tstorerb r0, [r5, #3]    the time without input starts again, also if no frame sees this press
    0x3C, 0x08, // tloadr r0, star_shown
    0x01, 0x48, // tloadrb r1, [r0, #0]
    0x01, 0xA9, // tcmp r1, #1
    0x14, 0xC1, // tjne star_give
    0x01, 0x4B, // tloadrb r1, [r0, #12]
    0x00, 0xA9, // tcmp r1, #0
    0x11, 0xC1, // tjne star_give
    0x39, 0x08, // tloadr r0, star_place
    0x3A, 0x09, // tloadr r1, star_record
    0x10, 0xA2, // tmovs r2, #16
    0x01, 0x90, 0x5B, 0x9E, // tjl 0xE99C    stock routine: read r2 bytes of flash from r0 to r1
    0x38, 0x0B, // tloadr r3, star_record
    0x00, 0x90, 0x36, 0x98, // tjl valid
    0x00, 0xA8, // tcmp r0, #0
    0x07, 0xC1, // tjne star_give
    0x32, 0x08, // tloadr r0, star_bit
    0x87, 0x02, // tcmp r7, r0
    0xE3, 0xC1, // tjne star_other    the other one was first
    0x00, 0x90, 0x12, 0x98, // tjl star_next
    0x01, 0xA2, // tmovs r2, #1
    0x00, 0xA8, // tcmp r0, #0
    0x00, 0xC1, // tjne star_send04
    // star_give:
    0x41, 0xA2, // tmovs r2, #0x41
    // star_send04:    r2 = new state
    0xAA, 0x40, // tstorerb r2, [r5, #2]
    0x01, 0xBA, // tsubs r2, #1
    0x40, 0xAA, // tcmp r2, #0x40
    0x05, 0xC2, // tjcs star_stock
    0x38, 0xEC, // tmovs r0, r7    hide the button in this message
    0x2B, 0x09, // tloadr r1, star_bit
    0x88, 0x03, // tbclrs r0, r1
    0xC9, 0xF3, // tshftls r1, r1, #15
    0x08, 0x03, // tors r0, r1
    0x20, 0x50, // tstorer r0, [r4, #0]
    // star_stock:
    0xF3, 0x97, 0x4B, 0x9D, // tjl 0x7B0    stock routine: message 04
    0x27, 0x50, // tstorer r7, [r4, #0]
    0xC0, 0x87, // tj star_out
    // Which effect comes next, as number of the second chip? r0; 0 = there is none, leave it to the second chip
    // star_next:
    0x00, 0x65, // tpush {lr}
    0x00, 0x90, 0x0B, 0x98, // tjl star_base
    0x07, 0xA8, // tcmp r0, #7
    0x02, 0xC1, // tjne star_plain
    0x27, 0x09, // tloadr r1, star_record
    0x08, 0x49, // tloadrb r0, [r1, #4]
    0x07, 0xB0, // tadds r0, #7    the one of the record, by its own number
    // star_plain:
    0x0D, 0xA8, // tcmp r0, #13
    0x00, 0xC3, // tjcc star_known
    0x0C, 0xA0, // tmovs r0, #12
    // star_known:
    0x19, 0x09, // tloadr r1, star_order_at
    0x08, 0x1C, // tloadrb r0, [r1, r0]
    0x00, 0x6D, // tpop {pc}
    // Which effect is it now, as number of the second chip? r0. Changes r1
    // star_base:
    0x1C, 0x09, // tloadr r1, star_own
    0x48, 0x48, // tloadrb r0, [r1, #1]
    0x00, 0xA8, // tcmp r0, #0
    0x01, 0xC1, // tjne star_chosen
    0x1B, 0x09, // tloadr r1, star_reported
    0x08, 0x48, // tloadrb r0, [r1, #0]
    // star_chosen:
    0x70, 0x07, // tjex lr
    // Which effect of ours is on? r0 = 1 to 5, anything else = none. For the first half
    // star_which:
    0x00, 0x65, // tpush {lr}
    0xFF, 0x97, 0xF6, 0x9F, // tjl star_base
    0x07, 0xB8, // tsubs r0, #7
    0x01, 0xC1, // tjne star_own_number
    0x1D, 0x09, // tloadr r1, star_record
    0x08, 0x49, // tloadrb r0, [r1, #4]
    // star_own_number:
    0x00, 0x6D, // tpop {pc}
    // Is the record at r3 valid? r0 = 0: yes. Changes r1, r2
    // valid:
    0x18, 0x58, // tloadr r0, [r3, #0]
    0x1C, 0x09, // tloadr r1, star_marker
    0x88, 0x02, // tcmp r0, r1
    0x0D, 0xC1, // tjne not_valid
    0x18, 0x49, // tloadrb r0, [r3, #4]
    0x01, 0xB8, // tsubs r0, #1
    0x04, 0xA8, // tcmp r0, #4
    0x09, 0xC8, // tjhi not_valid
    0xD8, 0x29, // tloadrh r0, [r3, #14]
    0x04, 0xA1, // tmovs r1, #4
    // valid_add:
    0x5A, 0x1C, // tloadrb r2, [r3, r1]
    0x80, 0xE8, // tadds r0, r0, r2
    0x01, 0xB1, // tadds r1, #1
    0x0E, 0xA9, // tcmp r1, #14
    0xFA, 0xC1, // tjne valid_add
    0x16, 0x09, // tloadr r1, star_ones
    0x40, 0xEA, // tsubs r0, r0, r1
    0x70, 0x07, // tjex lr
    // not_valid:
    0x01, 0xA0, // tmovs r0, #1
    0x70, 0x07, // tjex lr
    // Command 40 from the PC: forget what the button has chosen.
    // star_pc:
    0x0A, 0x08, // tloadr r0, star_own
    0x00, 0xA2, // tmovs r2, #0
    0x42, 0x40, // tstorerb r2, [r0, #1]
    0xC2, 0x40, // tstorerb r2, [r0, #3]    and somebody wants to see the lights: no breathing now
    0x01, 0xA2, // tmovs r2, #1    what the caller goes on with
    0x19, 0xA0, // tmovs r0, #0x19
    0x70, 0x07, // tjex lr
    0x00, 0x00, 0x03, 0x04, 0x06, 0x08, 0x08, 0x08, 0x09, 0x0A, 0x0B, 0x0C,
    0x02, // star_order: 0, 0, 3, 4, 6, 8, 8, 8, 9, 10, 11, 12, 2
    0x00, // .align 4
    0x8E, 0xCD, 0x00, 0x00, // star_order_at: star_order
    0xE8, 0x5F, 0x84, 0x00, // star_keys: 0x845FE8
    0x40, 0x07, 0x80, 0x00, // star_timer: 0x800740    16 per microsecond
    0x00, 0x53, 0x07, 0x00, // star_30ms: 0x75300
    0x7C, 0x77, 0x84, 0x00, // star_own: 0x84777C
    0x5C, 0x71, 0x84, 0x00, // star_reported: 0x84715C    effect in the last input frame of the second chip
    0xE4, 0x62, 0x84, 0x00, // star_heard: 0x8462E4    number of bytes that came from the second chip
    0xA5, 0x77, 0x84, 0x00, // star_last: 0x8477A5
    0x00, 0x00, 0x01, 0x00, // star_bit: 0x10000
    0x34, 0x60, 0x84, 0x00, // star_shown: 0x846034    state in message 04; 12 bytes behind it the factory flag
    0xE0, 0x80, 0x07, 0x00, // star_place: 0x780E0
    0x94, 0x77, 0x84, 0x00, // star_record: 0x847794    where the first half keeps the record
    0x52, 0x4E, 0x47, 0x31, // star_marker: 0x31474E52    "RNG1"
    0xFF, 0xFF, 0x00, 0x00, // star_ones: 0xFFFF
          // The four calls
];
