//! Just enough of the DEX format to see, per class, which methods its code
//! calls and which strings it loads.

use anyhow::{bail, Context, Result};

pub struct Dex<'a> {
    data: &'a [u8],
    strings: Vec<u32>,
    types: Vec<u32>,
    /// (class type idx, name string idx)
    methods: Vec<(u16, u32)>,
    class_defs: (usize, usize),
}

/// What one class's code uses.
pub struct ClassUse {
    /// `Lcom/example/Foo;`
    pub class: String,
    /// Indexes into the method table (see [`Dex::method`]).
    pub calls: Vec<u32>,
    /// Indexes into the string table.
    pub strings: Vec<u32>,
}

fn u16_at(d: &[u8], o: usize) -> Result<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).context("truncated dex")
}
fn u32_at(d: &[u8], o: usize) -> Result<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).context("truncated dex")
}
fn uleb(d: &[u8], o: &mut usize) -> Result<u32> {
    let mut v = 0u32;
    for shift in (0..35).step_by(7) {
        let b = *d.get(*o).context("truncated dex")?;
        *o += 1;
        v |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    bail!("bad uleb128")
}

/// Length in 16-bit code units of the instruction starting with `op`.
fn insn_len(insns: &[u16], pc: usize) -> Option<usize> {
    let unit = *insns.get(pc)?;
    let op = (unit & 0xff) as u8;
    Some(match op {
        0x00 => match unit {
            0x0100 => insns.get(pc + 1).map(|&n| n as usize * 2 + 4)?,
            0x0200 => insns.get(pc + 1).map(|&n| n as usize * 4 + 2)?,
            0x0300 => {
                let width = *insns.get(pc + 1)? as usize;
                let size = *insns.get(pc + 2)? as usize | (*insns.get(pc + 3)? as usize) << 16;
                (size * width + 1) / 2 + 4
            }
            _ => 1,
        },
        0x01 | 0x04 | 0x07 | 0x0a..=0x12 | 0x1d | 0x1e | 0x21 | 0x27 | 0x28 | 0x3e..=0x43 | 0x73 | 0x79 | 0x7a
        | 0x7b..=0x8f | 0xb0..=0xcf | 0xe3..=0xf9 => 1,
        0x02 | 0x05 | 0x08 | 0x13 | 0x15 | 0x16 | 0x19 | 0x1a | 0x1c | 0x1f | 0x20 | 0x22 | 0x23 | 0x29
        | 0x2d..=0x3d | 0x44..=0x6d | 0x90..=0xaf | 0xd0..=0xe2 | 0xfe | 0xff => 2,
        0x03 | 0x06 | 0x09 | 0x14 | 0x17 | 0x1b | 0x24..=0x26 | 0x2a..=0x2c | 0x6e..=0x72 | 0x74..=0x78 | 0xfc | 0xfd => 3,
        0xfa | 0xfb => 4,
        0x18 => 5,
    })
}

impl<'a> Dex<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Dex<'a>> {
        if data.len() < 0x70 || &data[..4] != b"dex\n" {
            bail!("not a dex file");
        }
        let table = |size_at: usize, off_at: usize, item: usize| -> Result<(usize, usize)> {
            let n = u32_at(data, size_at)? as usize;
            let off = u32_at(data, off_at)? as usize;
            if off.checked_add(n.checked_mul(item).context("dex size")?).is_none_or(|end| end > data.len()) {
                bail!("dex table out of range");
            }
            Ok((n, off))
        };
        let (ns, os) = table(0x38, 0x3c, 4)?;
        let (nt, ot) = table(0x40, 0x44, 4)?;
        let (nm, om) = table(0x58, 0x5c, 8)?;
        let class_defs = table(0x60, 0x64, 32)?;
        let strings = (0..ns).map(|i| u32_at(data, os + i * 4)).collect::<Result<_>>()?;
        let types = (0..nt).map(|i| u32_at(data, ot + i * 4)).collect::<Result<_>>()?;
        let methods = (0..nm)
            .map(|i| Ok((u16_at(data, om + i * 8)?, u32_at(data, om + i * 8 + 4)?)))
            .collect::<Result<_>>()?;
        Ok(Dex { data, strings, types, methods, class_defs })
    }

    pub fn string(&self, idx: u32) -> Option<String> {
        let mut o = *self.strings.get(idx as usize)? as usize;
        uleb(self.data, &mut o).ok()?;
        let end = o + self.data.get(o..)?.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&self.data[o..end]).into_owned())
    }

    pub fn type_name(&self, idx: u32) -> Option<String> {
        self.string(*self.types.get(idx as usize)?)
    }

    /// (class descriptor, method name) of a method reference.
    pub fn method(&self, idx: u32) -> Option<(String, String)> {
        let (class, name) = *self.methods.get(idx as usize)?;
        Some((self.type_name(class as u32)?, self.string(name)?))
    }

    /// Every class defined here with the calls and strings in its code.
    pub fn classes(&self) -> Vec<ClassUse> {
        let (n, off) = self.class_defs;
        (0..n).filter_map(|i| self.class(off + i * 32).ok()).collect()
    }

    fn class(&self, def: usize) -> Result<ClassUse> {
        let d = self.data;
        let class = self.type_name(u32_at(d, def)?).unwrap_or_default();
        let mut out = ClassUse { class, calls: Vec::new(), strings: Vec::new() };
        let data_off = u32_at(d, def + 24)? as usize;
        if data_off == 0 {
            return Ok(out);
        }
        let mut o = data_off;
        let sf = uleb(d, &mut o)?;
        let inf = uleb(d, &mut o)?;
        let dm = uleb(d, &mut o)?;
        let vm = uleb(d, &mut o)?;
        for _ in 0..(sf + inf) {
            uleb(d, &mut o)?;
            uleb(d, &mut o)?;
        }
        for _ in 0..(dm + vm) {
            uleb(d, &mut o)?;
            uleb(d, &mut o)?;
            let code = uleb(d, &mut o)? as usize;
            if code != 0 {
                self.scan_code(code, &mut out)?;
            }
        }
        out.calls.sort_unstable();
        out.calls.dedup();
        out.strings.sort_unstable();
        out.strings.dedup();
        Ok(out)
    }

    fn scan_code(&self, code: usize, out: &mut ClassUse) -> Result<()> {
        let d = self.data;
        let n = u32_at(d, code + 12)? as usize;
        let start = code + 16;
        let bytes = d.get(start..start + n * 2).context("truncated code")?;
        let insns: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let mut pc = 0;
        while pc < insns.len() {
            let op = (insns[pc] & 0xff) as u8;
            match op {
                0x1a => out.strings.extend(insns.get(pc + 1).map(|&i| i as u32)),
                0x1b => {
                    if let (Some(&lo), Some(&hi)) = (insns.get(pc + 1), insns.get(pc + 2)) {
                        out.strings.push(lo as u32 | (hi as u32) << 16);
                    }
                }
                0x6e..=0x72 | 0x74..=0x78 | 0xfa | 0xfb => out.calls.extend(insns.get(pc + 1).map(|&i| i as u32)),
                _ => {}
            }
            pc += insn_len(&insns, pc).filter(|&l| l > 0).unwrap_or(1);
        }
        Ok(())
    }
}
