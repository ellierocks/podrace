// SPDX-License-Identifier: GPL-2.0-or-later
//! What the game and the launcher both do to blocks of memory: pc/replay-pack.h and pc/replay-packed.h in Rust.

use std::fs::File;
use std::io;

pub const PAGE: usize = 4096;
/// Rows of a picture that are packed together.
pub const ROWS: usize = 64;

pub fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

pub fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn long(bytes: &[u8], at: usize) -> u64 {
    u64::from(word(bytes, at)) | u64::from(word(bytes, at + 4)) << 32
}

/// Reads exactly this part, without moving where anything else reads.
pub fn read_at(file: &File, mut out: &mut [u8], mut at: u64) -> io::Result<()> {
    while !out.is_empty() {
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, out, at);
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, out, at);
        match read {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                out = &mut out[n..];
                at += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn mix(mut v: u64) -> u64 {
    v = (v ^ v >> 33).wrapping_mul(0xff51_afd7_ed55_8ccd);
    v = (v ^ v >> 33).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    v ^ v >> 33
}

/// pack_hash().low
pub fn hash(data: &[u8]) -> u64 {
    const STEP: [u32; 4] = [0x85eb_ca77, 0x9e37_79b1, 0x1656_67b1, 0x27d4_eb2f];
    let size = data.len() as u64;
    let mut key: [u32; 4] = [0xf721_ad1c, 0x7c01_812c, 0x23a4_4bbe, 0xb8fe_6c39];
    let mut a = [size | 1 << 32, 2 | 3 << 32];
    let mut b = [4 | 5 << 32, 6 | size << 32];
    let mut block = |from: &[u8; 32]| {
        let at = |i: usize| long(from, i * 8);
        let k = [u64::from(key[0]) | u64::from(key[1]) << 32, u64::from(key[2]) | u64::from(key[3]) << 32];
        let (x, y) = ([at(0), at(1)], [at(2), at(3)]);
        let product = |v: u64| (v & 0xffff_ffff).wrapping_mul(v >> 32);
        for i in 0..2 {
            a[i] = a[i].wrapping_add(product(x[i] ^ k[i]).wrapping_add(y[1 - i]));
            b[i] = b[i].wrapping_add(product(y[i] ^ k[1 - i]).wrapping_add(x[1 - i]));
            a[i] ^= a[i] >> 29;
            b[i] ^= b[i] >> 31;
        }
        for i in 0..4 {
            key[i] = key[i].wrapping_add(STEP[i]);
        }
    };
    let (blocks, rest) = data.as_chunks::<32>();
    blocks.iter().for_each(&mut block);
    if !rest.is_empty() {
        let mut last = [0; 32];
        last[..rest.len()].copy_from_slice(rest);
        block(&last);
    }
    mix(a[0].wrapping_add(mix(a[1] ^ mix(b[0].wrapping_add(mix(b[1]))))))
}

/// LZ4's format, which the game packs in.
pub fn unpack(mut from: &[u8], out: &mut [u8]) -> Option<()> {
    let mut at = 0usize;
    let length = |from: &mut &[u8], short: u8| -> Option<usize> {
        let (mut length, mut last) = (usize::from(short), if short == 15 { 255 } else { 0 });
        while last == 255 {
            last = *from.split_off_first()?;
            length += usize::from(last);
        }
        Some(length)
    };
    while !from.is_empty() {
        let token = *from.split_off_first()?;
        let literals = length(&mut from, token >> 4)?;
        out.get_mut(at..at.checked_add(literals)?)?.copy_from_slice(from.split_off(..literals)?);
        at += literals;
        if from.is_empty() {
            return (at == out.len()).then_some(());
        }
        let back = from.split_off(..2)?;
        let back = usize::from(back[0]) | usize::from(back[1]) << 8;
        let length = length(&mut from, token & 15)? + 4;
        if back == 0 || back > at || length > out.len() - at {
            return None;
        }
        let end = at + length;
        while at < end {
            // What repeats after a few bytes also does after several times as many.
            let once = (end - at).min(back * ((at - (end - length)) / back + 1));
            let start = end - length - back;
            out.copy_within(start..start + once, at);
            at += once;
        }
    }
    None
}

pub fn xor(to: &mut [u8], with: &[u8]) {
    to.iter_mut().zip(with).for_each(|(a, b)| *a ^= b);
}

fn guess(left: u8, above: u8, corner: u8) -> u8 {
    let (low, high) = (left.min(above), left.max(above));
    if corner >= high {
        low
    } else if corner <= low {
        high
    } else {
        left.wrapping_add(above).wrapping_sub(corner)
    }
}

/// A strip of a picture of 32 bits a pixel as what each byte differs from a guess by its neighbours, by channel.
/// Blue and red are what they differ from green by. `packed_strip` undoes it.
pub fn predict(strip: &[u8], row: usize) -> Vec<u8> {
    let (width, all) = (row / 4, strip.len() / 4);
    let mut planes = vec![0; strip.len()];
    for (i, pixel) in strip.as_chunks::<4>().0.iter().enumerate() {
        planes[i] = pixel[0].wrapping_sub(pixel[1]);
        planes[all + i] = pixel[1];
        planes[2 * all + i] = pixel[2].wrapping_sub(pixel[1]);
        planes[3 * all + i] = pixel[3];
    }
    let mut out = Vec::with_capacity(strip.len());
    for plane in planes.chunks(all) {
        for (i, value) in plane.iter().enumerate() {
            let (x, y) = (i % width, i / width);
            let left = if x > 0 { plane[i - 1] } else { 0 };
            let above = if y > 0 { plane[i - width] } else { left };
            let corner = if y == 0 { left } else if x > 0 { plane[i - width - 1] } else { 0 };
            out.push(value.wrapping_sub(guess(left, above, corner)));
        }
    }
    out
}

pub fn restore(guessed: &[u8], row: usize) -> Vec<u8> {
    let (width, all) = (row / 4, guessed.len() / 4);
    let mut planes = guessed.to_vec();
    for plane in planes.chunks_mut(all) {
        for i in 0..all {
            let (x, y) = (i % width, i / width);
            let left = if x > 0 { plane[i - 1] } else { 0 };
            let above = if y > 0 { plane[i - width] } else { left };
            let corner = if y == 0 { left } else if x > 0 { plane[i - width - 1] } else { 0 };
            plane[i] = plane[i].wrapping_add(guess(left, above, corner));
        }
    }
    let pixel = |i: usize| {
        let green = planes[all + i];
        [planes[i].wrapping_add(green), green, planes[2 * all + i].wrapping_add(green), planes[3 * all + i]]
    };
    (0..all).flat_map(pixel).collect()
}
