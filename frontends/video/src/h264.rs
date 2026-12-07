//! The H.264 every decoder here needs: the avcC record the stream starts with, its
//! parameter sets and picture size, and length-prefixed access units as Annex B.

/// The stream's decoder configuration: the avcC record and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    /// The record itself, for decoders that take it whole (VideoToolbox, WebCodecs).
    pub avcc: Vec<u8>,
    /// Sequence and picture parameter sets, each one NAL unit without start code or length.
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    /// Bytes in each unit's length prefix: 1, 2 or 4.
    pub length_size: usize,
    /// The cropped picture size the first sequence parameter set gives, when it parses.
    pub size: Option<(u32, u32)>,
}

impl StreamConfig {
    /// Reads an avcC record (ISO/IEC 14496-15). None when it is not one or holds no
    /// sequence or picture parameter set.
    pub fn from_avcc(record: &[u8]) -> Option<Self> {
        if record.len() < 7 || record[0] != 1 {
            return None;
        }
        let length_size = usize::from(record[4] & 3) + 1;
        if length_size == 3 {
            return None;
        }
        let mut sets: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
        let mut at = 5;
        for (index, mask) in [0x1f_u8, 0xff].into_iter().enumerate() {
            let count = record.get(at)? & mask;
            at += 1;
            for _ in 0..count {
                let size =
                    usize::from(u16::from_be_bytes([*record.get(at)?, *record.get(at + 1)?]));
                let unit = record.get(at + 2..at + 2 + size)?;
                if unit.is_empty() {
                    return None;
                }
                sets[index].push(unit.to_vec());
                at += 2 + size;
            }
        }
        let [sps, pps] = sets;
        if sps.is_empty() || pps.is_empty() {
            return None;
        }
        let size = sps_size(&sps[0]);
        Some(Self {
            avcc: record.to_vec(),
            sps,
            pps,
            length_size,
            size,
        })
    }

    /// Every parameter set as Annex B, to go in front of a key picture.
    pub fn annex_b_headers(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in self.sps.iter().chain(&self.pps) {
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(unit);
        }
        out
    }
}

const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// One picture's NAL units as the stream sends them: each behind a big-endian length.
#[derive(Clone, Copy, Debug)]
pub struct AccessUnit<'a> {
    /// A key (IDR) picture: nothing before it is needed to decode it or what follows.
    pub key: bool,
    pub data: &'a [u8],
    /// From the stream's configuration.
    pub length_size: usize,
}

impl<'a> AccessUnit<'a> {
    /// The NAL units, without their lengths. Stops at the first unit that does not fit;
    /// [`AccessUnit::valid`] tells whether every byte was a whole unit.
    pub fn units(&self) -> Units<'a> {
        Units {
            rest: self.data,
            length_size: self.length_size,
        }
    }

    /// Every byte belongs to a whole, non-empty unit.
    pub fn valid(&self) -> bool {
        if !matches!(self.length_size, 1 | 2 | 4) || self.data.is_empty() {
            return false;
        }
        let mut units = self.units();
        for _ in units.by_ref() {}
        units.rest.is_empty()
    }

    /// Appends the units with Annex B start codes. None, with `out` partly written, when
    /// a unit does not fit.
    pub fn annex_b(&self, out: &mut Vec<u8>) -> Option<()> {
        if !self.valid() {
            return None;
        }
        for unit in self.units() {
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(unit);
        }
        Some(())
    }
}

pub struct Units<'a> {
    rest: &'a [u8],
    length_size: usize,
}

impl<'a> Iterator for Units<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.rest.is_empty() || !matches!(self.length_size, 1 | 2 | 4) {
            return None;
        }
        let mut size = 0usize;
        for byte in self.rest.get(..self.length_size)? {
            size = size << 8 | usize::from(*byte);
        }
        let unit = self.rest.get(self.length_size..self.length_size + size)?;
        if unit.is_empty() {
            return None;
        }
        self.rest = &self.rest[self.length_size + size..];
        Some(unit)
    }
}

/// The NAL units of an Annex B byte stream (what encoders write), without start codes.
pub fn annex_b_units(stream: &[u8]) -> AnnexBUnits<'_> {
    let rest = match find_start_code(stream) {
        Some((_, after)) => &stream[after..],
        None => &[],
    };
    AnnexBUnits { rest }
}

pub struct AnnexBUnits<'a> {
    /// What follows the last start code found.
    rest: &'a [u8],
}

impl<'a> Iterator for AnnexBUnits<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        while !self.rest.is_empty() {
            let (unit, next) = match find_start_code(self.rest) {
                Some((at, after)) => (&self.rest[..at], &self.rest[after..]),
                None => (self.rest, &self.rest[self.rest.len()..]),
            };
            self.rest = next;
            // Zeros before a start code are its fourth byte or stream padding, never the
            // unit's: every NAL unit ends in a one bit.
            let end = unit
                .iter()
                .rposition(|byte| *byte != 0)
                .map_or(0, |last| last + 1);
            if end > 0 {
                return Some(&unit[..end]);
            }
        }
        None
    }
}

/// Where the first 0, 0, 1 starts and where the bytes after it start.
fn find_start_code(data: &[u8]) -> Option<(usize, usize)> {
    data.windows(3)
        .position(|window| window == [0, 0, 1])
        .map(|at| (at, at + 3))
}

/// An avcC record (ISO/IEC 14496-15) for one sequence and one picture parameter set,
/// with 4-byte unit lengths: what [`StreamConfig::from_avcc`] reads. None when the
/// sequence parameter set is too short to hold its profile and level.
pub fn avcc_record(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    let profile = sps.get(1..4)?;
    let mut record = vec![1, profile[0], profile[1], profile[2], 0xff, 0xe1];
    record.extend(u16::try_from(sps.len()).ok()?.to_be_bytes());
    record.extend(sps);
    record.push(1);
    record.extend(u16::try_from(pps.len()).ok()?.to_be_bytes());
    record.extend(pps);
    Some(record)
}

/// An Annex B access unit as the stream sends one: each NAL unit behind a 4-byte length.
pub fn length_prefixed(annex_b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(annex_b.len() + 16);
    for unit in annex_b_units(annex_b) {
        out.extend((unit.len() as u32).to_be_bytes());
        out.extend(unit);
    }
    out
}

/// The cropped picture size a sequence parameter set NAL unit (header byte included)
/// gives. None when it does not parse.
pub fn sps_size(sps: &[u8]) -> Option<(u32, u32)> {
    if sps.first()? & 0x1f != 7 {
        return None;
    }
    let rbsp = unescape(sps.get(1..)?);
    let mut bits = Bits::new(&rbsp);
    let profile = bits.read(8)?;
    bits.read(16)?; // constraint flags, reserved bits and level
    bits.ue()?; // seq_parameter_set_id
    let mut chroma_format = 1;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format = bits.ue()?;
        if chroma_format > 3 {
            return None;
        }
        if chroma_format == 3 {
            bits.read(1)?; // separate_colour_plane_flag
        }
        bits.ue()?; // bit_depth_luma_minus8
        bits.ue()?; // bit_depth_chroma_minus8
        bits.read(1)?; // qpprime_y_zero_transform_bypass_flag
        if bits.flag()? {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for list in 0..lists {
                if bits.flag()? {
                    skip_scaling_list(&mut bits, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.ue()?; // log2_max_frame_num_minus4
    match bits.ue()? {
        0 => {
            bits.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            bits.read(1)?;
            bits.se()?;
            bits.se()?;
            let cycle = bits.ue()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                bits.se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    bits.ue()?; // max_num_ref_frames
    bits.read(1)?; // gaps_in_frame_num_value_allowed_flag
    let width_mbs = bits.ue()?.checked_add(1)?;
    let height_map_units = bits.ue()?.checked_add(1)?;
    let frame_mbs_only = bits.flag()?;
    if !frame_mbs_only {
        bits.read(1)?; // mb_adaptive_frame_field_flag
    }
    bits.read(1)?; // direct_8x8_inference_flag
    let (mut left, mut right, mut top, mut bottom) = (0, 0, 0, 0);
    if bits.flag()? {
        left = bits.ue()?;
        right = bits.ue()?;
        top = bits.ue()?;
        bottom = bits.ue()?;
    }
    let fields = if frame_mbs_only { 1 } else { 2 };
    let (unit_x, unit_y) = match chroma_format {
        0 => (1, fields),
        1 => (2, 2 * fields),
        2 => (2, fields),
        _ => (1, fields),
    };
    let width = width_mbs
        .checked_mul(16)?
        .checked_sub(unit_x * left.checked_add(right)?)?;
    let height = height_map_units
        .checked_mul(fields)?
        .checked_mul(16)?
        .checked_sub(unit_y * top.checked_add(bottom)?)?;
    (width > 0 && height > 0 && u64::from(width) * u64::from(height) <= crate::MAX_PIXELS)
        .then_some((width, height))
}

fn skip_scaling_list(bits: &mut Bits<'_>, size: usize) -> Option<()> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + bits.se()? + 256).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// The payload without emulation prevention bytes (the 3 in every 0, 0, 3).
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            value = value << 1 | self.bit()?;
        }
        Some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.bit()? == 1)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = self.read(zeros)?;
        ((1u64 << zeros) - 1 + u64::from(rest)).try_into().ok()
    }

    fn se(&mut self) -> Option<i64> {
        let value = i64::from(self.ue()?);
        Some(if value % 2 == 1 {
            (value + 1) / 2
        } else {
            -(value / 2)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the fields an SPS parser reads, with emulation prevention, for the tests.
    struct Writer {
        bits: Vec<bool>,
    }

    impl Writer {
        fn new() -> Self {
            Self { bits: Vec::new() }
        }
        fn put(&mut self, value: u32, count: u32) {
            for shift in (0..count).rev() {
                self.bits.push((value >> shift) & 1 == 1);
            }
        }
        fn ue(&mut self, value: u32) {
            let code = u64::from(value) + 1;
            let length = 64 - code.leading_zeros();
            for _ in 1..length {
                self.bits.push(false);
            }
            for shift in (0..length).rev() {
                self.bits.push((code >> shift) & 1 == 1);
            }
        }
        fn se(&mut self, value: i32) {
            self.ue(if value > 0 {
                value as u32 * 2 - 1
            } else {
                (-value) as u32 * 2
            });
        }
        fn finish(mut self) -> Vec<u8> {
            self.bits.push(true); // rbsp_stop_one_bit
            while !self.bits.len().is_multiple_of(8) {
                self.bits.push(false);
            }
            let rbsp: Vec<u8> = self
                .bits
                .chunks(8)
                .map(|bits| {
                    bits.iter()
                        .fold(0u8, |byte, bit| byte << 1 | u8::from(*bit))
                })
                .collect();
            let mut nal = vec![0x67];
            let mut zeros = 0;
            for byte in rbsp {
                if zeros >= 2 && byte <= 3 {
                    nal.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                nal.push(byte);
            }
            nal
        }
    }

    fn sps(
        profile: u32,
        width_mbs: u32,
        height_mbs: u32,
        crop: Option<[u32; 4]>,
        scaling: bool,
    ) -> Vec<u8> {
        let mut w = Writer::new();
        w.put(profile, 8);
        w.put(0, 8);
        w.put(31, 8);
        w.ue(0);
        if profile == 100 {
            w.ue(1); // 4:2:0
            w.ue(0);
            w.ue(0);
            w.put(0, 1);
            w.put(u32::from(scaling), 1);
            if scaling {
                for list in 0..8 {
                    let present = list == 0 || list == 6;
                    w.put(u32::from(present), 1);
                    if present {
                        let size = if list < 6 { 16 } else { 64 };
                        for _ in 0..size {
                            w.se(1);
                        }
                    }
                }
            }
        }
        w.ue(0);
        w.ue(1); // pic_order_cnt_type 1
        w.put(0, 1);
        w.se(-2);
        w.se(3);
        w.ue(2);
        w.se(1);
        w.se(-1);
        w.ue(1); // max_num_ref_frames
        w.put(0, 1);
        w.ue(width_mbs - 1);
        w.ue(height_mbs - 1);
        w.put(1, 1); // frame_mbs_only
        w.put(1, 1);
        match crop {
            Some([left, right, top, bottom]) => {
                w.put(1, 1);
                w.ue(left);
                w.ue(right);
                w.ue(top);
                w.ue(bottom);
            }
            None => w.put(0, 1),
        }
        w.put(0, 1); // vui_parameters_present_flag
        w.finish()
    }

    #[test]
    fn sequence_parameter_sets_give_the_cropped_picture_size() {
        assert_eq!(sps_size(&sps(66, 80, 45, None, false)), Some((1280, 720)));
        assert_eq!(
            sps_size(&sps(100, 120, 68, Some([0, 0, 0, 4]), false)),
            Some((1920, 1080))
        );
        assert_eq!(
            sps_size(&sps(100, 80, 51, Some([0, 0, 0, 2]), true)),
            Some((1280, 812))
        );
        assert_eq!(
            sps_size(&sps(77, 1, 1, Some([0, 1, 0, 0]), false)),
            Some((14, 16))
        );
        let whole = sps(66, 80, 45, None, false);
        assert_eq!(sps_size(&whole[..4]), None);
        assert_eq!(
            sps_size(&[0x68, 1, 2]),
            None,
            "a picture parameter set is not one"
        );
    }

    #[test]
    fn emulation_prevention_bytes_are_dropped() {
        assert_eq!(
            unescape(&[0, 0, 3, 1, 0, 0, 3, 0, 5]),
            [0, 0, 1, 0, 0, 0, 5]
        );
        assert_eq!(unescape(&[0, 3, 0, 0, 3]), [0, 3, 0, 0]);
    }

    #[test]
    fn avc_records_give_their_parameter_sets_and_size() {
        let parameter_set = sps(66, 80, 45, None, false);
        let mut record = vec![1, 66, 0, 31, 0xff, 0xe1];
        record.extend((parameter_set.len() as u16).to_be_bytes());
        record.extend(&parameter_set);
        record.extend([1, 0, 2, 0x68, 0xce]);
        let config = StreamConfig::from_avcc(&record).unwrap();
        assert_eq!(config.length_size, 4);
        assert_eq!(config.size, Some((1280, 720)));
        assert_eq!(config.pps, vec![vec![0x68, 0xce]]);
        let headers = config.annex_b_headers();
        assert_eq!(&headers[..5], &[0, 0, 0, 1, 0x67]);
        assert!(headers.ends_with(&[0, 0, 0, 1, 0x68, 0xce]));
        assert!(StreamConfig::from_avcc(&record[..record.len() - 3]).is_none());
        assert!(
            StreamConfig::from_avcc(&[1, 66, 0, 31, 0xff, 0xe0, 0]).is_none(),
            "no parameter sets"
        );
        let mut three = record.clone();
        three[4] = 0xfe;
        assert!(
            StreamConfig::from_avcc(&three).is_none(),
            "3-byte lengths do not exist"
        );
    }

    #[test]
    fn annex_b_streams_split_into_their_units() {
        let stream = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 0, 0,
        ];
        let units: Vec<&[u8]> = annex_b_units(&stream).collect();
        assert_eq!(units, [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4]]);
        assert_eq!(
            annex_b_units(&[0x65, 1, 2]).count(),
            0,
            "no start code, no units"
        );
        assert_eq!(
            annex_b_units(&[0, 0, 1, 0, 0, 1]).count(),
            0,
            "empty units are skipped"
        );
        let prefixed = length_prefixed(&stream);
        assert_eq!(
            prefixed,
            [0, 0, 0, 3, 0x67, 1, 2, 0, 0, 0, 2, 0x68, 3, 0, 0, 0, 2, 0x65, 4]
        );
        let unit = AccessUnit {
            key: true,
            data: &prefixed,
            length_size: 4,
        };
        let mut back = Vec::new();
        unit.annex_b(&mut back).unwrap();
        assert_eq!(
            back,
            [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4]
        );
    }

    #[test]
    fn parameter_sets_make_a_record_the_config_reads_back() {
        let parameter_set = sps(66, 80, 45, None, false);
        let record = avcc_record(&parameter_set, &[0x68, 0xce]).unwrap();
        let config = StreamConfig::from_avcc(&record).unwrap();
        assert_eq!(config.sps, vec![parameter_set]);
        assert_eq!(config.pps, vec![vec![0x68, 0xce]]);
        assert_eq!(config.length_size, 4);
        assert_eq!(config.size, Some((1280, 720)));
        assert!(
            avcc_record(&[0x67, 66], &[0x68]).is_none(),
            "too short for profile and level"
        );
    }

    #[test]
    fn length_prefixed_units_become_annex_b_and_broken_ones_are_refused() {
        let unit = AccessUnit {
            key: true,
            data: &[0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x41],
            length_size: 4,
        };
        assert!(unit.valid());
        let mut out = Vec::new();
        unit.annex_b(&mut out).unwrap();
        assert_eq!(out, [0, 0, 0, 1, 0x65, 9, 0, 0, 0, 1, 0x41]);
        assert_eq!(unit.units().count(), 2);
        let short = AccessUnit {
            key: false,
            data: &[0, 0, 0, 9, 0x65],
            length_size: 4,
        };
        assert!(!short.valid());
        assert!(short.annex_b(&mut Vec::new()).is_none());
        let two = AccessUnit {
            key: false,
            data: &[0, 1, 0x41, 0, 2, 0x41, 7],
            length_size: 2,
        };
        assert!(two.valid());
        let empty = AccessUnit {
            key: false,
            data: &[0, 0, 0, 0],
            length_size: 4,
        };
        assert!(!empty.valid(), "an empty unit is not a unit");
    }
}
