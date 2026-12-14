//! Stateless Annex B framing for one progressive baseline IDR per access unit.
use crate::Error::{self, Invalid, Unsupported};

const START: [u8; 4] = [0, 0, 0, 1];

fn nal(data: &[u8], kind: u8) -> Result<(&[u8], &[u8]), Error> {
    let payload = data.strip_prefix(&START).ok_or(Invalid)?;
    let header = *payload.first().ok_or(Invalid)?;
    if header & 0x9f != kind || header & 0x60 == 0 {
        return Err(Unsupported);
    }
    let len = payload
        .windows(4)
        .position(|a| a == START)
        .unwrap_or(payload.len());
    let bytes = payload.get(1..len).ok_or(Invalid)?;
    if bytes.is_empty() || bytes.windows(3).any(|a| a == [0, 0, 1]) {
        return Err(Invalid);
    }
    Ok((bytes, &payload[len..]))
}

/// Read only the header prefix. Remove emulation prevention bytes before parsing.
struct Bits {
    data: [u8; 64],
    end: usize,
    pos: usize,
}
impl Bits {
    fn new(source: &[u8]) -> Self {
        let mut b = Self {
            data: [0; 64],
            end: 0,
            pos: 0,
        };
        let mut zeros = 0;
        for &v in source {
            if zeros == 2 && v == 3 {
                zeros = 0;
                continue;
            }
            b.data[b.end] = v;
            b.end += 1;
            if b.end == 64 {
                break;
            }
            zeros = if v == 0 { zeros + 1 } else { 0 };
        }
        b
    }
    fn read(&mut self, n: usize) -> Result<u32, Error> {
        if n > 31 || self.pos + n > 8 * self.end {
            return Err(Invalid);
        }
        let mut result = 0;
        for _ in 0..n {
            let b = self.data[self.pos / 8] >> (7 - self.pos % 8);
            result = result * 2 + u32::from(b & 1);
            self.pos += 1;
        }
        Ok(result)
    }
    fn ue(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 16 {
                return Err(Invalid);
            }
        }
        Ok((1 << zeros) - 1 + self.read(zeros)?)
    }
    fn se(&mut self) -> Result<i32, Error> {
        let u = self.ue()? as i32;
        Ok(if u & 1 == 0 { -(u / 2) } else { (u + 1) / 2 })
    }
}

pub(crate) struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    pub params: [u8; 176],
    pub stream: &'a [u8],
}

fn pack(out: &mut [u8; 176], offset: usize, len: usize, bits: u32) {
    for bit in 0..len {
        let i = offset + bit;
        out[i / 8] |= (((bits >> bit) & 1) as u8) << (i % 8);
    }
}

impl<'a> Picture<'a> {
    pub fn parse(data: &'a [u8]) -> Result<(Self, &'a [u8]), Error> {
        let (sps, rem) = nal(data, 7)?;
        let (pps, stream) = nal(rem, 8)?;
        let (idr, tail) = nal(stream, 5)?;
        let stream = &stream[..stream.len() - tail.len()];
        if stream.len() > crate::MAX_STREAM || sps.len() > 128 || pps.len() > 64 {
            return Err(Unsupported);
        }
        let mut s = Bits::new(sps);
        let profile = s.read(8)?;
        let constraints = s.read(8)?;
        let _level = s.read(8)?;
        if profile != 66 || s.ue()? != 0 {
            return Err(Unsupported);
        }
        let log_frame = s.ue()?;
        let poc = s.ue()?;
        let log_poc = if poc == 0 { s.ue()? } else { 0 };
        let refs = s.ue()?;
        if !matches!(poc, 0 | 2) || log_frame > 12 || log_poc > 12 || refs > 16 || s.read(1)? != 0 {
            return Err(Unsupported);
        }
        let width = (s.ue()? + 1) * 16;
        let height = (s.ue()? + 1) * 16;
        if !(64..=320).contains(&width) || !(64..=192).contains(&height) || s.read(1)? != 1 {
            return Err(Unsupported);
        }
        let direct = s.read(1)?;
        if s.read(1)? != 0 {
            return Err(Unsupported);
        }
        let mut p = Bits::new(pps);
        // PPS/SPS id 0, CAVLC, no slice groups, weights or reference list overrides.
        if p.ue()? != 0
            || p.ue()? != 0
            || p.read(2)? != 0
            || p.ue()? != 0
            || p.ue()? != 0
            || p.ue()? != 0
            || p.read(3)? != 0
        {
            return Err(Unsupported);
        }
        let qp = p.se()?;
        let qs = p.se()?;
        let chroma = p.se()?;
        let deblock = p.read(1)?;
        let constrained = p.read(1)?;
        if p.read(1)? != 0
            || !(-26..=25).contains(&qp)
            || !(-26..=25).contains(&qs)
            || !(-12..=12).contains(&chroma)
        {
            return Err(Unsupported);
        }
        let mut slice = Bits::new(idr);
        if slice.ue()? != 0
            || !matches!(slice.ue()?, 2 | 7)
            || slice.ue()? != 0
            || slice.read(log_frame as usize + 4)? != 0
        {
            return Err(Unsupported);
        }
        let _id = slice.ue()?;
        if poc == 0 && slice.read(log_poc as usize + 4)? != 0 {
            return Err(Unsupported);
        }
        let mut params = [0u8; 176];
        // Little-endian VDPU383 global parameters. Width and height are pixels.
        for (offset, len, value) in [
            (4, 8, profile),
            (12, 1, constraints >> 4),
            (13, 2, 1),
            (22, 4, log_frame),
            (26, 5, refs),
            (31, 2, poc),
            (33, 4, log_poc),
            (38, 16, width),
            (54, 16, height),
            (70, 1, 1),
            (72, 1, direct),
            (124, 7, qp as u32),
            (131, 6, qs as u32),
            (137, 5, chroma as u32),
            (142, 1, deblock),
            (143, 1, constrained),
            (146, 5, chroma as u32),
        ] {
            pack(&mut params, offset, len, value);
        }
        Ok((
            Self {
                width: width as usize,
                height: height as usize,
                params,
                stream,
            },
            tail,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_idrs_and_pack_parameter_fields() {
        let au: &[u8] = &[
            0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0c, 0xdc, 0x14, 0x19, 0xa1, 0, 0, 0, 1, 0x68, 0xce,
            0x3c, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x29, 0x01,
        ];
        let both = [au, au].concat();
        let (first, rest) = Picture::parse(&both).unwrap();
        assert_eq!(rest, au);
        assert_eq!((first.width, first.height), (320, 192));
        assert_eq!(
            &first.params[..10],
            &[0x20, 0x24, 0, 0, 1, 0x50, 0, 0x30, 0x40, 1]
        );
        assert_eq!(first.params[17], 0x40);
        assert_eq!(first.stream, &au[20..]);
        assert!(Picture::parse(&au[..23]).is_err());
        let mut bad = au.to_vec();
        bad[24] = 0x41;
        assert!(matches!(Picture::parse(&bad), Err(Unsupported)));
    }
}
