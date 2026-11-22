//! Minimal deterministic ZIP (stored entries only). Writing is byte-for-byte reproducible;
//! reading is strict: only stored, unencrypted, non-ZIP64 entries whose local and central
//! headers agree and whose CRC-32 matches.

const DOS_TIME: u16 = 0; // 00:00:00
const DOS_DATE: u16 = (1 << 5) | 1; // 1980-01-01

pub const MAX_ENTRIES: usize = 512;
pub const MAX_TOTAL: u64 = 64 * 1024 * 1024;

fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    for (i, slot) in t.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    t
}

pub fn crc32(data: &[u8]) -> u32 {
    let t = crc_table();
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// Entries are written in the given order (callers sort them for determinism).
pub fn write(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut central = vec![];
    for (name, data) in entries {
        if data.len() as u64 > u32::MAX as u64 || out.len() as u64 > u32::MAX as u64 {
            return Err("bundle too large for a non-ZIP64 archive".into());
        }
        let off = out.len() as u32;
        let crc = crc32(data);
        let n = name.as_bytes();
        u32le(&mut out, 0x0403_4b50);
        u16le(&mut out, 20);
        u16le(&mut out, 0x0800); // UTF-8 names
        u16le(&mut out, 0);
        u16le(&mut out, DOS_TIME);
        u16le(&mut out, DOS_DATE);
        u32le(&mut out, crc);
        u32le(&mut out, data.len() as u32);
        u32le(&mut out, data.len() as u32);
        u16le(&mut out, n.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(n);
        out.extend_from_slice(data);

        u32le(&mut central, 0x0201_4b50);
        u16le(&mut central, 0x031e); // made by: unix, 3.0
        u16le(&mut central, 20);
        u16le(&mut central, 0x0800);
        u16le(&mut central, 0);
        u16le(&mut central, DOS_TIME);
        u16le(&mut central, DOS_DATE);
        u32le(&mut central, crc);
        u32le(&mut central, data.len() as u32);
        u32le(&mut central, data.len() as u32);
        u16le(&mut central, n.len() as u16);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u32le(&mut central, 0o100644 << 16);
        u32le(&mut central, off);
        central.extend_from_slice(n);
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4b50);
    u16le(&mut out, 0);
    u16le(&mut out, 0);
    u16le(&mut out, entries.len() as u16);
    u16le(&mut out, entries.len() as u16);
    u32le(&mut out, cd_len);
    u32le(&mut out, cd_off);
    u16le(&mut out, 0);
    Ok(out)
}

fn rd16(b: &[u8], i: usize) -> Result<u16, String> {
    b.get(i..i + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| "truncated archive".into())
}
fn rd32(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "truncated archive".into())
}

pub fn read(b: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if b.len() < 22 {
        return Err("not a ZIP archive".into());
    }
    // End of central directory: comment must be empty, so it is the last 22 bytes.
    let e = b.len() - 22;
    if rd32(b, e)? != 0x0605_4b50 {
        return Err("archive has a trailing comment or is not a ZIP file".into());
    }
    if rd16(b, e + 4)? != 0 || rd16(b, e + 6)? != 0 {
        return Err("multi-disk archives are not supported".into());
    }
    let count = rd16(b, e + 10)? as usize;
    if count != rd16(b, e + 8)? as usize {
        return Err("inconsistent entry count".into());
    }
    if count > MAX_ENTRIES {
        return Err(format!("archive has {count} entries (limit {MAX_ENTRIES})"));
    }
    let cd_len = rd32(b, e + 12)? as usize;
    let cd_off = rd32(b, e + 16)? as usize;
    if cd_off.checked_add(cd_len) != Some(e) {
        return Err(
            "central directory does not end at the end record (prepended or appended data)".into(),
        );
    }
    let mut out = vec![];
    let mut total = 0u64;
    let mut i = cd_off;
    let mut expected_local = 0usize;
    for _ in 0..count {
        if rd32(b, i)? != 0x0201_4b50 {
            return Err("bad central directory entry".into());
        }
        let flags = rd16(b, i + 8)?;
        let method = rd16(b, i + 10)?;
        let crc = rd32(b, i + 16)?;
        let csize = rd32(b, i + 20)? as usize;
        let usize_ = rd32(b, i + 24)? as usize;
        let nlen = rd16(b, i + 28)? as usize;
        let xlen = rd16(b, i + 30)? as usize;
        let clen = rd16(b, i + 32)? as usize;
        let loff = rd32(b, i + 42)? as usize;
        if flags & 0x0001 != 0 {
            return Err("encrypted entries are not allowed".into());
        }
        if flags & 0x0008 != 0 {
            return Err("data descriptors are not allowed".into());
        }
        if method != 0 || csize != usize_ {
            return Err("only stored (uncompressed) entries are allowed".into());
        }
        if csize == 0xFFFF_FFFF || loff == 0xFFFF_FFFF {
            return Err("ZIP64 archives are not supported".into());
        }
        let name = b.get(i + 46..i + 46 + nlen).ok_or("truncated archive")?;
        let name = String::from_utf8(name.to_vec()).map_err(|_| "entry name is not UTF-8")?;
        i += 46 + nlen + xlen + clen;
        // Entries must be contiguous and in order: no overlapping or hidden data.
        if loff != expected_local {
            return Err(format!(
                "entry '{name}' does not follow the previous entry (overlapping or hidden data)"
            ));
        }
        if rd32(b, loff)? != 0x0403_4b50 {
            return Err(format!("bad local header for '{name}'"));
        }
        let lnlen = rd16(b, loff + 26)? as usize;
        let lxlen = rd16(b, loff + 28)? as usize;
        let lname = b
            .get(loff + 30..loff + 30 + lnlen)
            .ok_or("truncated archive")?;
        if lname != name.as_bytes()
            || rd32(b, loff + 14)? != crc
            || rd32(b, loff + 18)? as usize != csize
            || rd16(b, loff + 8)? != method
        {
            return Err(format!("local and central headers disagree for '{name}'"));
        }
        let start = loff + 30 + lnlen + lxlen;
        let data = b.get(start..start + csize).ok_or("truncated archive")?;
        total += csize as u64;
        if total > MAX_TOTAL {
            return Err(format!("archive content exceeds {MAX_TOTAL} bytes"));
        }
        if crc32(data) != crc {
            return Err(format!("CRC mismatch for '{name}'"));
        }
        expected_local = start + csize;
        out.push((name, data.to_vec()));
    }
    if expected_local != cd_off {
        return Err("unexpected data between entries and central directory".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_crc() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let e = vec![
            ("a.txt".to_string(), b"hello".to_vec()),
            ("d/b.json".to_string(), b"{}".to_vec()),
        ];
        let z = write(&e).unwrap();
        assert_eq!(read(&z).unwrap(), e);
        assert_eq!(z, write(&e).unwrap());
        let mut bad = z.clone();
        bad[35] ^= 1; // flip a byte of the first payload
        assert!(read(&bad).unwrap_err().contains("CRC"));
        let mut appended = z.clone();
        appended.extend_from_slice(b"junk");
        assert!(read(&appended).is_err());
    }
}
