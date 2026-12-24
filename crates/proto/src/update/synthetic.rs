//! Firmware files for tests that pass every check but the one for the vendor's files. Nothing in them is the
//! vendor's, and nothing in them could run. The tests of the daemon use this file too.

/// Header, main image and, for the controller (0x6012), the image of the second chip. `seed`: other content.
pub fn file(pid: u16, version: u16, seed: u32) -> Vec<u8> {
    let size: usize = if pid == 0x6012 { 0x23800 } else { 0x9E00 };
    let main: usize = if pid == 0x6012 { 0x17A00 } else { 0x9D00 };
    let mut image = vec![0u8; size];
    let mut x = seed.wrapping_mul(2).wrapping_add(1);
    let mut noise = |range: std::ops::Range<usize>, image: &mut [u8]| {
        for b in &mut image[range] {
            x = x.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
            *b = (x >> 24) as u8;
        }
    };
    let put = |at: usize, v: u32, image: &mut [u8]| image[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let sum = |bytes: &[u8]| bytes.iter().map(|&b| u32::from(b)).sum::<u32>();
    noise(0..main, &mut image);
    if pid == 0x6012 {
        // What the extra functions replace, as it is in 1.10.
        image[0x6000..0x7000].fill(0);
        image[0xA3D0..0xA3D4].copy_from_slice(&[0x2B, 0x28, 0x3F, 0x08]);
    }
    image[2..4].copy_from_slice(&version.to_le_bytes());
    image[8..12].copy_from_slice(b"KNLT");
    image[12..14].copy_from_slice(&0x504u16.to_le_bytes()); // the size of the code for the RAM, in 16 bytes
    put(0x18, main as u32, &mut image);
    image[0x1C..0x1E].copy_from_slice(&pid.to_le_bytes());
    image[0x1E..0x20].copy_from_slice(&[1, 0]);
    let v = crc32(&image[..main - 4]);
    put(main - 4, v, &mut image);
    let v = sum(&image[..main - 4]);
    put(main, v, &mut image);
    if pid == 0x6012 {
        let (second, len) = (main + 4, 0xBC00);
        noise(second..second + len, &mut image);
        put(second + 0x14, len as u32, &mut image);
        let v = sum(&image[second..second + len]);
        put(second + len, v, &mut image);
    }
    let mut file = Vec::new();
    for v in [u32::from(version), 0x5000, size as u32, u32::from(pid), 0, 0, 0] {
        file.extend(v.to_le_bytes());
    }
    file.extend(image);
    file
}

/// CRC-32 without the inversion at the end, not taken from the code under test.
pub fn crc32(data: &[u8]) -> u32 {
    data.iter().fold(!0, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
    })
}
