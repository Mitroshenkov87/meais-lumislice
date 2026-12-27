//! RLE1 codec for Photon-family resin files (anti-alias level 1).
//!
//! Encoding:
//! the layer bitmap is thresholded to 1 bit per pixel (cured / not cured) and
//! run-length encoded. Each output byte holds one run: bit 7 is the colour
//! (1 = cured / white, 0 = off / black) and bits 0..6 are the literal run
//! length in `1..=125` (not length minus one). Runs longer than 125 are split
//! into consecutive bytes of the same colour. The total of all run lengths
//! equals `width * height`.

/// Encode a grayscale buffer (threshold at 0x80) into RLE1 bytes.
pub fn encode(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / 4 + 1);
    if pixels.is_empty() {
        return out;
    }
    let mut color = pixels[0] >= 0x80;
    let mut run: usize = 0;
    let flush = |out: &mut Vec<u8>, color: bool, mut run: usize| {
        while run > 0 {
            let chunk = run.min(125) as u8; // 1..=125
            out.push(((color as u8) << 7) | chunk);
            run -= chunk as usize;
        }
    };
    for &p in pixels {
        let c = p >= 0x80;
        if c == color {
            run += 1;
        } else {
            flush(&mut out, color, run);
            color = c;
            run = 1;
        }
    }
    flush(&mut out, color, run);
    out
}

/// Decode RLE1 bytes back into a grayscale buffer of exactly `expected` pixels
/// (cured pixels become 0xFF, off pixels 0x00).
pub fn decode(data: &[u8], expected: usize) -> crate::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    for &b in data {
        let color = if (b & 0x80) != 0 { 0xFFu8 } else { 0x00u8 };
        let run = (b & 0x7F) as usize;
        if run == 0 {
            return Err(lumislice_core::Error::Invalid(
                "RLE1 encountered zero-length run".into(),
            ));
        }
        if out.len().checked_add(run).map_or(true, |n| n > expected) {
            return Err(lumislice_core::Error::Invalid(format!(
                "RLE1 run of {} pixels exceeds expected length {}",
                run, expected
            )));
        }
        out.extend(std::iter::repeat(color).take(run));
    }
    if out.len() != expected {
        return Err(lumislice_core::Error::Invalid(format!(
            "RLE1 decoded {} pixels, expected {}",
            out.len(),
            expected
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_patterns() {
        let cases: Vec<Vec<u8>> = vec![
            vec![0; 1000],
            vec![255; 1000],
            (0..5000)
                .map(|i| if (i / 300) % 2 == 0 { 0 } else { 255 })
                .collect(),
            (0..4096)
                .map(|i| if i % 2 == 0 { 0 } else { 200 })
                .collect(),
        ];
        for px in cases {
            let enc = encode(&px);
            let dec = decode(&enc, px.len()).unwrap();
            let expect: Vec<u8> = px
                .iter()
                .map(|&p| if p >= 0x80 { 0xFF } else { 0x00 })
                .collect();
            assert_eq!(dec, expect);
        }
    }

    #[test]
    fn long_run_splits_into_bytes() {
        let px = vec![255u8; 300];
        let enc = encode(&px);
        // 300 = 125 + 125 + 50 -> 3 bytes with literal run lengths
        assert_eq!(enc, vec![0x80 | 125, 0x80 | 125, 0x80 | 50]);
        assert_eq!(decode(&enc, 300).unwrap(), vec![0xFF; 300]);
    }

    #[test]
    fn black_run_encodes_literal_length() {
        let enc = encode(&[0u8; 10]);
        assert_eq!(enc, vec![10]);
        assert_eq!(decode(&enc, 10).unwrap(), vec![0x00; 10]);
    }

    #[test]
    fn zero_length_runs_are_rejected() {
        assert!(decode(&[0x00], 1).is_err());
        assert!(decode(&[0x80], 1).is_err());
    }

    #[test]
    fn overlong_payload_is_rejected() {
        assert!(decode(&[0x80 | 10], 5).is_err());
    }
}
