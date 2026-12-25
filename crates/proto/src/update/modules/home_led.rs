//! The code of [`HOME_LED`](super::HOME_LED), as bytes with the source of each. It is our own.
//!
//! 8BitDo's firmware switches the LED with an output bit, and all of its code keeps doing that. With a valid record at
//! 0x78020 the pin is given to a free timer, and the bit only decides between "this bright" and "dark". It uses no RAM:
//! the last value is kept in the register of another timer that nothing uses. If the record reads as erased, as while a
//! setting is saved, that value stays for 2 s.

pub(super) const CODE: [u8; 256] = [
    // Every 200 ms, right after the stock code has set the LED bits, first thing in the check of the charging dock.
    // Out:  r3 = register 0x800588: what the two replaced instructions left there
    // Uses: r0-r2, ip and the flags, which are free at this point. r4 and sp are restored.
    // tick:
    0x10, 0x65, // tpush {r4, lr}
    0x83, 0x60, // tsub sp, #12    room for the record, and 4 bytes left alone: the stock code later sends one
    // byte of old stack from there to the second chip, where 1 means test light
    0x32, 0x0B, // tloadr r3, pwm
    0x1C, 0x5A, // tloadr r4, [r3, #0x20]    the last value
    0x20, 0xFC, // tshftrs r0, r4, #16
    0x36, 0x09, // tloadr r1, period
    0x88, 0x02, // tcmp r0, r1
    0x01, 0xC0, // tjeq known
    0x35, 0x0C, // tloadr r4, original    nothing read since the start
    0x08, 0x80, // tj read
    // known:
    0x30, 0x0B, // tloadr r3, idle
    0x18, 0x28, // tloadrh r0, [r3, #0]
    0x09, 0xA8, // tcmp r0, #9
    0x04, 0xC8, // tjhi read    no button or stick for a second: nobody plays
    0x2D, 0x0B, // tloadr r3, port_b
    0x18, 0x4C, // tloadrb r0, [r3, #0x10]    port D
    0x02, 0xA1, // tmovs r1, #2
    0x08, 0x00, // tands r0, r1
    0x22, 0xC0, // tjeq show    no cable either: do not touch the flash
    // read:
    0x2D, 0x08, // tloadr r0, place
    0x69, 0x06, // tmov r1, sp
    0x08, 0xA2, // tmovs r2, #8
    0x03, 0x90, 0x36, 0x9C, // tjl 0xE99C    stock routine: read r2 bytes of flash from r0 to r1
    0x00, 0x38, // tloadr r0, [sp, #0]
    0x01, 0xB0, // tadds r0, #1
    0x06, 0xC1, // tjne written
    0x21, 0xF4, // tshftls r1, r4, #16    erased
    0xC9, 0xFE, // tshftrs r1, r1, #27
    0x14, 0xC0, // tjeq none    for too long, or there was none before
    0x08, 0xA1, // tmovs r1, #8
    0x09, 0xF2, // tshftls r1, r1, #8
    0x64, 0xEA, // tsubs r4, r4, r1    the last value stays, one time less
    0x11, 0x80, // tj keep
    // written:
    0x26, 0x09, // tloadr r1, marker_1
    0x88, 0x02, // tcmp r0, r1
    0x0D, 0xC1, // tjne none
    0x01, 0x38, // tloadr r0, [sp, #4]
    0x01, 0xFC, // tshftrs r1, r0, #16    r1 = check
    0x00, 0xF4, // tshftls r0, r0, #16
    0x00, 0xFC, // tshftrs r0, r0, #16    r0 = light
    0x42, 0xE8, // tadds r2, r0, r1    a number and its inverse add up to 65535, nothing else does
    0x01, 0xB2, // tadds r2, #1
    0x12, 0xF4, // tshftls r2, r2, #16
    0x05, 0xC1, // tjne none
    0x22, 0x09, // tloadr r1, period
    0x88, 0x02, // tcmp r0, r1
    0x02, 0xC8, // tjhi none
    0x22, 0x0C, // tloadr r4, ten_times    the word for the timer: period and time on, and the 10 times
    0x24, 0xE8, // tadds r4, r4, r0
    0x00, 0x80, // tj keep
    // none:
    0x20, 0x0C, // tloadr r4, original
    // keep:
    0x19, 0x0B, // tloadr r3, pwm
    0x1C, 0x52, // tstorer r4, [r3, #0x20]
    // show:
    0x20, 0x08, // tloadr r0, no_count
    0x04, 0x00, // tands r4, r0
    0x18, 0x0B, // tloadr r3, port_b
    0x20, 0xA2, // tmovs r2, #0x20    PB5
    0x98, 0x49, // tloadrb r0, [r3, #6]
    0x10, 0x00, // tands r0, r2    not 0: the pin follows the output bit
    0x1B, 0x09, // tloadr r1, original
    0x8C, 0x02, // tcmp r4, r1
    0x16, 0xC0, // tjeq stock
    0xD9, 0x48, // tloadrb r1, [r3, #3]    the output bit
    0x11, 0x00, // tands r1, r2
    0x02, 0xC1, // tjne lit
    0x24, 0xFC, // tshftrs r4, r4, #16    dark: time on = 0
    0x24, 0xF4, // tshftls r4, r4, #16
    0x07, 0x80, // tj set
    // lit:
    0x1B, 0x09, // tloadr r1, mode
    0x09, 0x48, // tloadrb r1, [r1, #0]
    0x01, 0xA9, // tcmp r1, #1
    0x03, 0xC0, // tjeq set    steady: linked or on the cable
    0x1A, 0x09, // tloadr r1, least
    0x8C, 0x02, // tcmp r4, r1
    0x00, 0xC2, // tjcs set
    0x18, 0x0C, // tloadr r4, least    searching or pairing: never quite dark
    // set:
    0x0D, 0x0B, // tloadr r3, pwm
    0x9C, 0x52, // tstorer r4, [r3, #0x28]    PWM5
    0x00, 0xA8, // tcmp r0, #0
    0x0B, 0xC0, // tjeq done    the timer has the pin already
    0x18, 0x48, // tloadrb r0, [r3, #0]
    0x10, 0x03, // tors r0, r2    PWM5 on. The others, rumble motors too, keep their bits
    0x18, 0x40, // tstorerb r0, [r3, #0]
    0x19, 0xA1, // tmovs r1, #0x19    PB5 = PWM5
    0x02, 0x80, // tj pin
    // stock:
    0x00, 0xA8, // tcmp r0, #0
    0x04, 0xC1, // tjne done    as after the start: nothing is written
    0x00, 0xA1, // tmovs r1, #0    PB5 = output bit
    // pin:
    0x90, 0xA0, // tmovs r0, #0x90
    0x40, 0xF0, // tshftls r0, r0, #1    0x120 = PB5
    0x07, 0x90, 0x09, 0x9C, // tjl 0x129CC    stock routine: what a pin is used for
    // done:
    0x06, 0x0B, // tloadr r3, port_b
    0x1B, 0x48, // tloadrb r3, [r3, #0]
    0x03, 0x60, // tadd sp, #12
    0x10, 0x6D, // tpop {r4, pc}
    // Before power-off and before the restart after the rear switch was moved. The stock code has just cleared the LED
    // bit, and there is no tick any more. While Home is still held, the timer would keep the LED on.
    // In/out: r0 is kept. r3 = what the two replaced instructions left there. Uses: r1 and the flags
    // off:
    0x03, 0x0B, // tloadr r3, pwm
    0x07, 0x09, // tloadr r1, period
    0x09, 0xF4, // tshftls r1, r1, #16
    0x99,
    0x52, // tstorer r1, [r3, #0x28]    PWM5: time on = 0. Without a record it has no pin, and this does nothing
    0x0A, 0x0B, // tloadr r3, displaced
    0x1B, 0x58, // tloadr r3, [r3, #0]
    0x70, 0x07, // tjex lr
    0x80, 0x07, 0x80, 0x00, // pwm: 0x800780    +0 which timers run, +0x20 PWM3, +0x28 PWM5
    0x88, 0x05, 0x80,
    0x00, // port_b: 0x800588    +0 inputs, +3 output bits, +6 pins that follow them, +0x10 port D
    0xE4, 0x5F, 0x84, 0x00, // idle: 0x845FE4    steps of 100 ms without a button
    0x20, 0x80, 0x07, 0x00, // place: 0x78020
    0x49, 0x4F, 0x4D, 0x45, // marker_1: 0x454D4F49    "HOME", and 1, as r0 has it
    0xD0, 0x07, 0x00, 0x00, // period: 2000    at 2 MHz: 1000 times a second
    0xD0, 0x07, 0xD0, 0x07, // original: 0x07D007D0    period 2000, on for 2000
    0x00, 0x50, 0xD0, 0x07, // ten_times: 0x07D05000    period 2000, 10 times
    0xFF, 0x07, 0xFF, 0x07, // no_count: 0x07FF07FF
    0x30, 0x60, 0x84, 0x00, // displaced: 0x846030
    0x08, 0x60, 0x84,
    0x00, // mode: 0x846008    Home LED: 0 off, 1 on, 2 slow blinking (searching), 3 fast (pairing); not seen on a controller
    0x14, 0x00, 0xD0, 0x07, // least: 0x07D00014    period 2000, on for 20: 1 %
];
