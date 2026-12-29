//! Embeds assets/icon.ico as the exe's icon.
//!
//! No resource compiler needed (the Rust GNU toolchain has no windres): this writes the COFF
//! object a resource compiler would, holding one `.rsrc` section with the icon, and links it in.

use std::path::PathBuf;

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn pad(v: &mut Vec<u8>, to: usize) {
    while v.len() % to != 0 {
        v.push(0);
    }
}

/// A resource directory table with `entries` of (id, offset-or-subdirectory).
fn directory(v: &mut Vec<u8>, entries: &[(u16, u32)]) {
    u32le(v, 0); // characteristics
    u32le(v, 0); // time stamp
    u16le(v, 0); // major version
    u16le(v, 0); // minor version
    u16le(v, 0); // named entries
    u16le(v, entries.len() as u16); // id entries
    for (id, target) in entries {
        u32le(v, *id as u32);
        u32le(v, *target);
    }
}

const SUBDIR: u32 = 0x8000_0000;
const LANG_EN_US: u16 = 0x0409;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        return;
    }
    let ico = std::fs::read("assets/icon.ico").expect("assets/icon.ico");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;

    // The resources: RT_ICON (3) ids 1..=count, and one RT_GROUP_ICON (14) id 1 listing them.
    let mut images: Vec<&[u8]> = vec![];
    let mut group = vec![];
    u16le(&mut group, 0);
    u16le(&mut group, 1);
    u16le(&mut group, count as u16);
    for i in 0..count {
        let d = &ico[6 + 16 * i..6 + 16 * (i + 1)];
        let size = u32::from_le_bytes(d[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(d[12..16].try_into().unwrap()) as usize;
        images.push(&ico[offset..offset + size]);
        group.extend_from_slice(&d[..12]); // width, height, colors, reserved, planes, bit count, bytes
        u16le(&mut group, (i + 1) as u16);
    }
    let mut resources: Vec<(u16, u16, &[u8])> = images.iter().enumerate().map(|(i, d)| (3u16, (i + 1) as u16, *d)).collect();
    resources.push((14, 1, &group));

    // Layout: root, two type directories, one name directory per resource holding one language,
    // then a 16-byte data entry per resource, then the data itself.
    let dir_size = |n: usize| 16 + 8 * n as u32;
    let root = 0u32;
    let type_icon = root + dir_size(2);
    let type_group = type_icon + dir_size(count);
    let names_start = type_group + dir_size(1);
    let name_dir = |i: usize| names_start + dir_size(1) * i as u32;
    let data_entries = names_start + dir_size(1) * resources.len() as u32;
    let data_entry = |i: usize| data_entries + 16 * i as u32;
    let mut data_start = data_entries + 16 * resources.len() as u32;
    data_start = (data_start + 7) & !7;

    let mut s = vec![];
    directory(&mut s, &[(3, SUBDIR | type_icon), (14, SUBDIR | type_group)]);
    directory(&mut s, &(0..count).map(|i| ((i + 1) as u16, SUBDIR | name_dir(i))).collect::<Vec<_>>());
    directory(&mut s, &[(1, SUBDIR | name_dir(count))]);
    for i in 0..resources.len() {
        directory(&mut s, &[(LANG_EN_US, data_entry(i))]);
    }
    let mut offsets = vec![];
    let mut at = data_start;
    for (_, _, d) in &resources {
        offsets.push(at);
        at = (at + d.len() as u32 + 7) & !7;
    }
    let mut relocs = vec![];
    for (i, (_, _, d)) in resources.iter().enumerate() {
        relocs.push(s.len() as u32); // OffsetToData becomes an RVA when linked
        u32le(&mut s, offsets[i]);
        u32le(&mut s, d.len() as u32);
        u32le(&mut s, 0); // code page
        u32le(&mut s, 0);
    }
    for (_, _, d) in &resources {
        pad(&mut s, 8);
        s.extend_from_slice(d);
    }
    pad(&mut s, 8);

    // COFF object: header, one section header, section data, relocations, one symbol, string table.
    let raw_at = 20 + 40;
    let relocs_at = raw_at + s.len() as u32;
    let symbols_at = relocs_at + 10 * relocs.len() as u32;
    let mut o = vec![];
    u16le(&mut o, 0x8664); // AMD64
    u16le(&mut o, 1);
    u32le(&mut o, 0);
    u32le(&mut o, symbols_at);
    u32le(&mut o, 1);
    u16le(&mut o, 0);
    u16le(&mut o, 0);
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0);
    u32le(&mut o, 0);
    u32le(&mut o, s.len() as u32);
    u32le(&mut o, raw_at);
    u32le(&mut o, relocs_at);
    u32le(&mut o, 0);
    u16le(&mut o, relocs.len() as u16);
    u16le(&mut o, 0);
    u32le(&mut o, 0x4000_0040); // initialized data, readable
    o.extend_from_slice(&s);
    for r in relocs {
        u32le(&mut o, r);
        u32le(&mut o, 0); // symbol 0: the section
        u16le(&mut o, 3); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0);
    u16le(&mut o, 1); // section number
    u16le(&mut o, 0);
    o.push(3); // static
    o.push(0);
    u32le(&mut o, 4); // empty string table

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon-res.o");
    std::fs::write(&out, o).unwrap();
    println!("cargo:rustc-link-arg-bin=ResumeCopilot={}", out.display());
}
