//! The code of [`RINGS`](super::RINGS), as bytes with the source of each. It is our own.
//!
//! The second chip draws nothing while its effect is 7, but it still takes message 05: a colour for each of the 24 LEDs.
//! 8BitDo's firmware never sends that one. This code does every 30 ms, if the second chip reports effect 7, there is a
//! valid record at 0x780E0, and the lights are to be on. It has 40 bytes of RAM behind the variables of 8BitDo's
//! firmware (0x847780), which may hold anything at the start.

pub(super) const CODE: [u8; 1044] = [
    // light:
    0xF0, 0x65, // tpush {r4,r5,r6,r7,lr}
    0xF4, 0x97, 0xD5,
    0x99, // tjl 0x3B0    what stood here: the check that runs the battery measurement once per second
    0xDA, 0x0C, // tloadr r4, state
    0xDA, 0x08, // tloadr r0, last04
    0x05, 0x58, // tloadr r5, [r0, #0]
    0x21, 0x58, // tloadr r1, [r4, #0]
    0x8D, 0x02, // tcmp r5, r1
    0x28, 0xC0, // tjeq leave    this message 04 has had its frame
    0xDB, 0x08, // tloadr r0, reported
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x07, 0xA8, // tcmp r0, #7
    0x24, 0xC1, // tjne leave    the second chip draws itself
    0xDC, 0x08, // tloadr r0, timer
    0x06, 0x58, // tloadr r6, [r0, #0]
    0x70, 0xEB, // tsubs r0, r6, r5
    0xDB, 0x09, // tloadr r1, ms8
    0x40, 0xEA, // tsubs r0, r0, r1
    0xDB, 0x09, // tloadr r1, ms14
    0x88, 0x02, // tcmp r0, r1
    0x1C, 0xC8, // tjhi leave    only 8 to 22 ms after message 04, the next one comes after 30 ms
    0xD3, 0x08, // tloadr r0, last17
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x30, 0xEA, // tsubs r0, r6, r0
    0xD9, 0x09, // tloadr r1, ms6
    0x40, 0xEA, // tsubs r0, r0, r1
    0xD9, 0x09, // tloadr r1, ms1
    0x88, 0x02, // tcmp r0, r1
    0x14, 0xC3, // tjcc leave    message 17 (motion, every 7.5 ms) is due: let it go first
    0xD0, 0x08, // tloadr r0, last06
    0x00, 0x58, // tloadr r0, [r0, #0]
    0x30, 0xEA, // tsubs r0, r6, r0
    0xD7, 0x09, // tloadr r1, ms498
    0x88, 0x02, // tcmp r0, r1
    0x0E, 0xC8, // tjhi leave    the same for message 06, every 500 ms
    0x60, 0x58, // tloadr r0, [r4, #4]
    0x30, 0xEA, // tsubs r0, r6, r0
    0x0B, 0xC4, // tjmi leave    another message may still be on the wire
    0xCE, 0x08, // tloadr r0, sender
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0xC0, 0xF7, // tshftls r0, r0, #31
    0x07, 0xC5, // tjpl leave    it is: a short one that came behind a long one has set the time too early
    0x25, 0x50, // tstorer r5, [r4, #0]
    0xCB, 0x08, // tloadr r0, shown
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
    0x04, 0xC1, // tjne check
    0xCB, 0x08, // tloadr r0, place
    0x29, 0xEC, // tmovs r1, r5
    0x10, 0xA2, // tmovs r2, #16
    0x02, 0x90, 0x8F, 0x9C, // tjl 0xE99C    stock routine: read r2 bytes of flash from r0 to r1
    // check:
    0x28, 0x58, // tloadr r0, [r5, #0]
    0xC9, 0x09, // tloadr r1, marker
    0x88, 0x02, // tcmp r0, r1
    0xEE, 0xC1, // tjne leave
    0xE8, 0x29, // tloadrh r0, [r5, #14]
    0x04, 0xA1, // tmovs r1, #4
    0x6A, 0x1C, // add: tloadrb r2, [r5, r1]
    0x80, 0xE8, // tadds r0, r0, r2
    0x01, 0xB1, // tadds r1, #1
    0x0E, 0xA9, // tcmp r1, #14
    0xFA, 0xC1, // tjne add
    0xC5, 0x09, // tloadr r1, all_ones
    0x88, 0x02, // tcmp r0, r1
    0xE4, 0xC1, // tjne leave
    0x28, 0x49, // tloadrb r0, [r5, #4]
    0x01, 0xB8, // tsubs r0, #1
    0x04, 0xA8, // tcmp r0, #4
    0xE0, 0xC8, // tjhi leave
    // One frame. Stack: +0 brightness 0-256, +4 effect 0-4, +8 speed, +12 first colour of this LED, +16 colours,
    // +24 what the effect needs
    0x87, 0x60, // tsub sp, #28
    0x01, 0x30, // tstorer r0, [sp, #4]
    0x69, 0x49, // tloadrb r1, [r5, #5]
    0x02, 0x31, // tstorer r1, [sp, #8]
    0xC9, 0xF0, // tshftls r1, r1, #3
    0xA0, 0x29, // tloadrh r0, [r4, #12]
    0x40, 0xE8, // tadds r0, r0, r1
    0xA0, 0x21, // tstorerh r0, [r4, #12]    phase
    0xA9, 0x49, // tloadrb r1, [r5, #6]
    0x01, 0xB1, // tadds r1, #1
    0xBE, 0x08, // tloadr r0, idle
    0x00, 0x28, // tloadrh r0, [r0, #0]
    0xBE, 0x0A, // tloadr r2, five_minutes
    0x90, 0x02, // tcmp r0, r2
    0x00, 0xC3, // tjcc awake
    0x00, 0xA1, // tmovs r1, #0    dark after 5 minutes without input
    // awake:
    0x00, 0x31, // tstorer r1, [sp, #0]
    0xA8, 0x58, // tloadr r0, [r5, #8]    both colours: 6 bytes
    0x04, 0x30, // tstorer r0, [sp, #16]
    0xE8, 0x58, // tloadr r0, [r5, #12]
    0x05, 0x30, // tstorer r0, [sp, #20]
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
    // buttons that are newly pressed start a wave
    0xB2, 0x08, // tloadr r0, keys
    0x00, 0x58, // tloadr r0, [r0, #0]
    0xA1, 0x58, // tloadr r1, [r4, #8]
    0xA0, 0x50, // tstorer r0, [r4, #8]
    0x88, 0x03, // tbclrs r0, r1    r0 = new ones
    0x1B, 0xC0, // tjeq battery
    0x00, 0xA1, // tmovs r1, #0    r1 = 0-7: down left up right of the left ring, then of the right one
    0x9A, 0x0F, // tloadr r7, bits_at
    0x00, 0xA6, // tmovs r6, #0    r6 = 1: one of those was found
    0x7B, 0x1C, // side: tloadrb r3, [r7, r1]
    0x02, 0xEC, // tmovs r2, r0
    0xDA, 0x00, // tshftrs r2, r3
    0xD2, 0xF7, // tshftls r2, r2, #31
    0x0B, 0xC0, // tjeq next_side
    0x01, 0xA6, // tmovs r6, #1
    0x8A, 0xF8, // tshftrs r2, r1, #2    ring
    0x03, 0xA3, // tmovs r3, #3
    0x0B, 0x00, // tands r3, r1
    0x5F, 0xF0, // tshftls r7, r3, #1
    0xDB, 0xE9, // tadds r3, r3, r7    LED 0, 3, 6 or 9
    0xA7, 0xE8, // tadds r7, r4, r2
    0xBB, 0x44, // tstorerb r3, [r7, #18]
    0xBF, 0xE8, // tadds r7, r7, r2
    0x00, 0xA3, // tmovs r3, #0
    0xFB, 0x21, // tstorerh r3, [r7, #14]
    0x91, 0x0F, // tloadr r7, bits_at
    // next_side:
    0x01, 0xB1, // tadds r1, #1
    0x08, 0xA9, // tcmp r1, #8
    0xEB, 0xC1, // tjne side
    0x00, 0xAE, // tcmp r6, #0
    0x02, 0xC1, // tjne battery
    0xE6, 0x21, // tstorerh r6, [r4, #14]    any other button: both rings, from the bottom
    0x26, 0x22, // tstorerh r6, [r4, #16]
    0x66, 0x22, // tstorerh r6, [r4, #18]
    // battery:    how much of a ring is lit, 256 per LED: percent * 31, 100 is more than 12 LEDs
    0xA2, 0x08, // tloadr r0, percent
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x41, 0xF1, // tshftls r1, r0, #5
    0x09, 0xEA, // tsubs r1, r1, r0
    0xA1, 0x08, // tloadr r0, usb_power
    0x00, 0x48, // tloadrb r0, [r0, #0]
    0x80, 0xF7, // tshftls r0, r0, #30
    0x02, 0xC5, // tjpl no_cable
    0xA0, 0x29, // tloadrh r0, [r4, #12]
    0x80, 0xF9, // tshftrs r0, r0, #6
    0x09, 0xE8, // tadds r1, r1, r0    on the cable it runs up to 4 LEDs ahead, again and again
    // no_cable:
    0x06, 0x31, // tstorer r1, [sp, #24]
    0x9E, 0x0D, // tloadr r5, buffer    r5 = place for the next LED, r6 = its number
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
    0x9B, 0x80, // tj sparks
    // level:    battery: r0 = level 0-255 between second and first colour
    0x06, 0x38, // tloadr r0, [sp, #24]
    0x39, 0xF2, // tshftls r1, r7, #8
    0x40, 0xEA, // tsubs r0, r0, r1
    0xAB, 0x80, // tj limit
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
    0x98, 0x80, // tj paint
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
    0x5D, 0xC4, // tjmi dark
    0x40, 0x03, // tmuls r0, r0
    0x00, 0xFA, // tshftrs r0, r0, #8
    0x76, 0x80, // tj paint
    0x08, 0xEC, // front: tmovs r0, r1
    0x74, 0x80, // tj paint
    // Like the stock effect 2, but each ring shows only its own side: the stick if it is moved, else the trigger if it is pressed,
    // else D-pad or A B X Y and the click of the stick. First colour on the second one. The values come from the second chip, so
    // settings of a profile (swapped or inverted sticks) change nothing here.
    // sticks:
    0x5F,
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
    0x53, 0x0B, // tloadr r3, stick_at
    0x92, 0xF0, // tshftls r2, r2, #2
    0x9B, 0xE8, // tadds r3, r3, r2
    0x51, 0x0A, // tloadr r2, sines_at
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
    0x41, 0x80, // tj limit
    // trigger:
    0x5C, 0x0B, // tloadr r3, keys
    0x1B, 0x58, // tloadr r3, [r3, #0]
    0x18, 0xEC, // tmovs r0, r3
    0xC0, 0xFC, // tshftrs r0, r0, #19    LT, RT as a switch: pressed all the way
    0xD0, 0x00, // tshftrs r0, r2
    0xC0, 0xF7, // tshftls r0, r0, #31
    0x05, 0xC1, // tjne all_the_way
    0x45, 0x08, // tloadr r0, stick_at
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
    0x2B, 0x80, // tj limit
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
    0x35, 0x08, // tloadr r0, bits_at
    0xC0, 0x1D, // tloadrb r0, [r0, r7]
    0xC3, 0x00, // tshftrs r3, r0
    0x19, 0x03, // tors r1, r3
    0xC9, 0xF7, // tshftls r1, r1, #31
    0x01, 0xC0, // tjeq dark
    0xFF, 0xA0, // tmovs r0, #255
    0x1B, 0x80, // tj paint
    0x00, 0xA0, // dark: tmovs r0, #0
    0x19, 0x80, // tj paint
    // sparks:    a wave from the button's side around the ring, weaker on its way
    0xA3, 0xE8, // tadds r3, r4, r2
    0x98, 0x4C, // tloadrb r0, [r3, #18]
    0x9B, 0xE8, // tadds r3, r3, r2
    0xDB, 0x29, // tloadrh r3, [r3, #14]    r3 = how far it is
    0xC0, 0xEB, // tsubs r0, r0, r7
    0x00, 0xC5, // tjpl way
    0x40, 0x02, // tnegs r0, r0
    0x06, 0xA8, // way: tcmp r0, #6
    0x01, 0xC9, // tjls short_way
    0x0C, 0xA1, // tmovs r1, #12
    0x08, 0xEA, // tsubs r0, r1, r0
    // short_way:
    0x40, 0xF1, // tshftls r0, r0, #5
    0xC0, 0xEA, // tsubs r0, r0, r3
    0x00, 0xC5, // tjpl off
    0x40, 0x02, // tnegs r0, r0
    0x80, 0xF0, // off: tshftls r0, r0, #2
    0x5B, 0xF8, // tshftrs r3, r3, #1
    0xC0, 0xE8, // tadds r0, r0, r3
    0xFF, 0xA1, // tmovs r1, #255
    0x08, 0xEA, // tsubs r0, r1, r0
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
    0x28, 0x40, // tstorerb r0, [r5, #0]
    0x01, 0xB5, // tadds r5, #1
    0x01, 0xB2, // tadds r2, #1
    0x01, 0xBB, // tsubs r3, #1
    0xF1, 0xC1, // tjne channel
    0x01, 0xB6, // tadds r6, #1
    0x18, 0xAE, // tcmp r6, #24
    0x00, 0xC2, // tjcs drawn
    0x24, 0x87, // tj led
    // drawn:
    // Move the waves
    0x0E, 0xA3, // tmovs r3, #14
    0xE0, 0x1A, // wave: tloadrh r0, [r4, r3]
    0x41, 0xFA, // tshftrs r1, r0, #9
    0x04, 0xC1, // tjne over    past the far side: stays there, dark
    0x02, 0x39, // tloadr r1, [sp, #8]
    0x49, 0xF8, // tshftrs r1, r1, #1
    0x40, 0xE8, // tadds r0, r0, r1
    0x08, 0xB0, // tadds r0, #8
    0xE0, 0x12, // tstorerh r0, [r4, r3]
    0x02, 0xB3, // over: tadds r3, #2
    0x12, 0xAB, // tcmp r3, #18
    0xF4, 0xC1, // tjne wave
    0x07, 0x60, // tadd sp, #28
    // Send it: 0x846D88 is the stock send buffer, length first
    0x29, 0x08, // tloadr r0, buffer
    0x08, 0xB8, // tsubs r0, #8
    0x4E, 0xA1, // tmovs r1, #78
    0x01, 0x50, // tstorer r1, [r0, #0]
    0x28, 0x09, // tloadr r1, head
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
    0x14, 0x09, // tloadr r1, timer
    0x09, 0x58, // tloadr r1, [r1, #0]
    0x23, 0x0A, // tloadr r2, on_wire
    0x89, 0xE8, // tadds r1, r1, r2
    0x61, 0x50, // tstorer r1, [r4, #4]
    0x03, 0x90, 0x1E, 0x9D, // tjl 0xFD84    stock routine: start the sender with this buffer
    0xF0, 0x6D, // tpop {r4,r5,r6,r7,pc}
    0x08, 0x07, 0x09, 0x06, 0x0D, 0x04, 0x05,
    0x0C, // bits: .byte 8, 7, 9, 6, 13, 4, 5, 12    down left up right, then A X Y B as the stock effect 2 has them
    0x51, 0x6D, 0x7E, 0x7E, 0x6D, 0x51, 0x2F, 0x13, 0x02, 0x02, 0x13, 0x2F, 0x51, 0x6D,
    0x7E, // sines: .byte 81, 109, 126, 126, 109, 81, 47, 19, 2, 2, 19, 47, 81, 109, 126    64 + 64 * sine of 15, 45, 75 ... degrees
    0x00, 0x00, 0x00, // .align 4
    0x4A, 0xC3, 0x00, 0x00, // bits_at: bits
    0x52, 0xC3, 0x00, 0x00, // sines_at: sines
    0x38, 0x6D, 0x84,
    0x00, // stick_at: 0x846D38    as the second chip sent them: left x y, right x y, 2 bytes each, then LT, RT, a byte each
    0x80, 0x77, 0x84, 0x00, // state: 0x847780
    0xF0, 0x5F, 0x84, 0x00, // last04: 0x845FF0    time of the last message 04
    0xA4, 0x5F, 0x84, 0x00, // last17: 0x845FA4    time of the last message 17
    0xA8, 0x5F, 0x84, 0x00, // last06: 0x845FA8    time of the last message 06
    0x5C, 0x71, 0x84, 0x00, // reported: 0x84715C    effect in the last input frame of the second chip
    0x34, 0x60, 0x84, 0x00, // shown: 0x846034    state in message 04; 12 bytes behind it the factory flag
    0x9E, 0x00, 0x80,
    0x00, // sender: 0x80009E    bit 0: the serial line has nothing more to send, as the stock routine 0x13368 tests it
    0x40, 0x07, 0x80, 0x00, // timer: 0x800740    16 per microsecond
    0x00, 0xF4, 0x01, 0x00, // ms8: 128000
    0x00, 0x6B, 0x03, 0x00, // ms14: 224000
    0x40, 0x96, 0x01, 0x00, // ms6: 104000    6.5 ms
    0xC0, 0x5D, 0x00, 0x00, // ms1: 24000    1.5 ms
    0x40, 0xB4, 0x79, 0x00, // ms498: 7976000    498.5 ms
    0xE0, 0x80, 0x07, 0x00, // place: 0x780E0
    0x52, 0x4E, 0x47, 0x31, // marker: 0x31474E52    "RNG1"
    0xFF, 0xFF, 0x00, 0x00, // all_ones: 0xFFFF
    0xE4, 0x5F, 0x84, 0x00, // idle: 0x845FE4    stock idle counter, steps of 100 ms
    0xB8, 0x0B, 0x00, 0x00, // five_minutes: 3000
    0xE8, 0x5F, 0x84, 0x00, // keys: 0x845FE8    buttons as in message 04
    0x89, 0x5F, 0x84, 0x00, // percent: 0x845F89    battery, as in the stock status answer
    0x98, 0x05, 0x80, 0x00, // usb_power: 0x800598    bit 1
    0x90, 0x6D, 0x84, 0x00, // buffer: 0x846D90    stock send buffer, behind length and head
    0xAA, 0x05, 0x48, 0x00, // head: 0x004805AA
    0x00, 0x37, 0x00, 0x00, // on_wire: 14080    78 bytes at 1 Mbaud and 0.1 ms, 0.88 ms
    // In front of every stock message. The stock firmware copies it into the send buffer without looking whether the
    // last one is still being sent. Only if that is a frame of ours it waits, 0.88 ms at most; else nothing changes.
    // In: r2, r1 = length, r3 = message. Out: r0 = r4 = buffer, as the two replaced instructions left it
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
];
