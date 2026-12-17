//! CBDDLP writer (magic 0x12FD0019), the simplest unencrypted file in the
//! Chitubox/Photon family. Field layout follows the public format description
//! documented by UVtools. Anti-alias level 1, single image set.
//!
//! Layout written here (all little-endian):
//!   Header (0x70 bytes) -> small preview -> large preview -> layer table ->
//!   per-layer RLE1 data.

use crate::{ctb, rle};
use byteorder::{LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const MAGIC_CBDDLP: u32 = 0x12FD0019;
pub const VERSION: u32 = 2;
const HEADER_LEN: u32 = 0x70;
const PREVIEW_HEADER_LEN: u32 = 32; // 8 * u32
const LAYER_DEF_LEN: u32 = 36; // 9 * u32/f32
const SMALL_PREVIEW_SIZE: (u32, u32) = (116, 116);
const LARGE_PREVIEW_SIZE: (u32, u32) = (290, 290);

fn write_preview<W: Write>(
    w: &mut W,
    preview_off: u32,
    size: (u32, u32),
    pixels: &[u16],
) -> Result<u32> {
    let expected = (size.0 as usize)
        .checked_mul(size.1 as usize)
        .ok_or_else(|| Error::Invalid("preview dimensions overflow pixel count".into()))?;
    if pixels.len() != expected {
        return Err(Error::Invalid(
            "preview pixel count does not match dimensions".into(),
        ));
    }
    let image_data_offset = preview_off
        .checked_add(PREVIEW_HEADER_LEN)
        .ok_or_else(|| Error::Invalid("preview image offset overflow".into()))?;
    let image_data_len = u32::try_from(pixels.len() * 2)
        .map_err(|_| Error::Invalid("preview image exceeds u32::MAX bytes".into()))?;
    let total_size = PREVIEW_HEADER_LEN
        .checked_add(image_data_len)
        .ok_or_else(|| Error::Invalid("preview block size overflow".into()))?;

    w.write_u32::<LittleEndian>(size.0)?;
    w.write_u32::<LittleEndian>(size.1)?;
    w.write_u32::<LittleEndian>(image_data_offset)?;
    w.write_u32::<LittleEndian>(image_data_len)?;
    for _ in 0..4 {
        w.write_u32::<LittleEndian>(0)?;
    }
    for pixel in pixels {
        w.write_u16::<LittleEndian>(*pixel)?;
    }
    Ok(total_size)
}

/// Serialize a [`PrintJob`] to CBDDLP bytes.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    if job.anti_alias_level != 1 {
        return Err(Error::Invalid(
            "CBDDLP writer supports anti-alias level 1 only".into(),
        ));
    }
    let (px_w, px_h) = job.resolution;
    if px_w == 0 || px_h == 0 {
        return Err(Error::Invalid(format!(
            "invalid CBDDLP resolution: {}x{}",
            px_w, px_h
        )));
    }
    let n = u32::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("layer count exceeds u32::MAX".into()))?;

    // Validate and encode all layers first so we know sizes.
    let mut encoded: Vec<Vec<u8>> = Vec::with_capacity(job.layers.len());
    for (i, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != px_w || layer.image.height != px_h {
            return Err(Error::Invalid(format!(
                "layer {} dimensions {}x{} do not match job resolution {}x{}",
                i, layer.image.width, layer.image.height, px_w, px_h
            )));
        }
        let pixels = layer.image.pixels.to_vec();
        if pixels.iter().any(|pixel| *pixel != 0 && *pixel != 255) {
            return Err(Error::Invalid(
                "CBDDLP writer does not support grayscale pixels; use CTB or PM4U output".into(),
            ));
        }
        encoded.push(rle::encode(&pixels));
    }

    let small_pixels = ctb::project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let large_pixels = ctb::project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let mut previews = Vec::new();
    let small_off = HEADER_LEN;
    let small_size = write_preview(&mut previews, small_off, SMALL_PREVIEW_SIZE, &small_pixels)?;
    let large_off = small_off
        .checked_add(small_size)
        .ok_or_else(|| Error::Invalid("large preview offset overflow".into()))?;
    let large_size = write_preview(&mut previews, large_off, LARGE_PREVIEW_SIZE, &large_pixels)?;

    let layer_table_off = large_off
        .checked_add(large_size)
        .ok_or_else(|| Error::Invalid("layer table offset overflow".into()))?;
    let table_bytes = n
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| Error::Invalid("layer table size overflow".into()))?;
    let layer_data_off = layer_table_off
        .checked_add(table_bytes)
        .ok_or_else(|| Error::Invalid("layer data offset overflow".into()))?;

    // Header.
    let mut buf = Vec::new();
    buf.write_u32::<LittleEndian>(MAGIC_CBDDLP)?;
    buf.write_u32::<LittleEndian>(VERSION)?;
    buf.write_f32::<LittleEndian>(job.display_mm.0)?;
    buf.write_f32::<LittleEndian>(job.display_mm.1)?;
    buf.write_f32::<LittleEndian>(job.machine_z_mm)?;
    buf.write_f32::<LittleEndian>(0.0)?; // unknown/reserved
    buf.write_f32::<LittleEndian>(0.0)?;
    buf.write_f32::<LittleEndian>(job.layer_height_mm)?;
    buf.write_f32::<LittleEndian>(job.normal.exposure_s)?;
    buf.write_f32::<LittleEndian>(job.bottom.exposure_s)?;
    buf.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?;
    buf.write_u32::<LittleEndian>(job.bottom_layers)?;
    buf.write_u32::<LittleEndian>(px_w)?;
    buf.write_u32::<LittleEndian>(px_h)?;
    buf.write_u32::<LittleEndian>(large_off)?; // large preview offset
    buf.write_u32::<LittleEndian>(layer_table_off)?;
    buf.write_u32::<LittleEndian>(n)?;
    buf.write_u32::<LittleEndian>(small_off)?; // small preview offset
    buf.write_u32::<LittleEndian>(0)?; // print time (s), filled later if known
    buf.write_u32::<LittleEndian>(1)?; // projector type
    buf.write_u32::<LittleEndian>(1)?; // AA level
                                       // pad header out to HEADER_LEN
    while (buf.len() as u32) < HEADER_LEN {
        buf.write_u8(0)?;
    }

    buf.extend_from_slice(&previews);

    // Layer definition table.
    let mut running = layer_data_off;
    for (i, enc) in encoded.iter().enumerate() {
        let enc_len = u32::try_from(enc.len())
            .map_err(|_| Error::Invalid(format!("layer {} encoded size exceeds u32::MAX", i)))?;
        let next_running = running
            .checked_add(enc_len)
            .ok_or_else(|| Error::Invalid(format!("layer {} data offset overflow", i)))?;
        let z = job.layers[i].z_mm;
        let p = &job.layers[i].params;
        buf.write_f32::<LittleEndian>(z)?;
        buf.write_f32::<LittleEndian>(p.exposure_s)?;
        buf.write_f32::<LittleEndian>(p.light_off_delay_s)?;
        buf.write_u32::<LittleEndian>(running)?;
        buf.write_u32::<LittleEndian>(enc_len)?;
        buf.write_u32::<LittleEndian>(0)?; // reserved
        buf.write_u32::<LittleEndian>(0)?;
        buf.write_u32::<LittleEndian>(0)?;
        buf.write_u32::<LittleEndian>(0)?;
        running = next_running;
    }

    // Layer image data.
    for enc in &encoded {
        buf.write_all(enc)?;
    }

    Ok(buf)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    if u32_at(data, 0)? != MAGIC_CBDDLP {
        return Err(Error::Invalid("not a CBDDLP container".into()));
    }
    let version = u32_at(data, 4)?;
    if !(1..=2).contains(&version) {
        return Err(Error::UnsupportedVersion(version));
    }
    let resolution = (u32_at(data, 0x30)?, u32_at(data, 0x34)?);
    let expected_pixels = resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid CBDDLP resolution".into()))?;
    let layer_count = u32_at(data, 0x40)? as usize;
    let table_offset = u32_at(data, 0x3C)? as usize;
    bytes_at(
        data,
        table_offset,
        layer_count
            .checked_mul(LAYER_DEF_LEN as usize)
            .ok_or_else(|| Error::Invalid("CBDDLP layer table overflow".into()))?,
        "CBDDLP layer table",
    )?;
    let normal = LayerParams {
        exposure_s: f32_at(data, 0x20)?,
        lift_height_mm: 0.0,
        lift_speed_mm_min: 0.0,
        retract_speed_mm_min: 0.0,
        light_off_delay_s: f32_at(data, 0x28)?,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: f32_at(data, 0x24)?,
        ..normal
    };
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let record = table_offset + index * LAYER_DEF_LEN as usize;
        let data_offset = u32_at(data, record + 12)? as usize;
        let data_len = u32_at(data, record + 16)? as usize;
        let pixels = rle::decode(
            bytes_at(data, data_offset, data_len, "CBDDLP layer RLE")?,
            expected_pixels,
        )?;
        layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: f32_at(data, record)?,
            params: LayerParams {
                exposure_s: f32_at(data, record + 4)?,
                light_off_delay_s: f32_at(data, record + 8)?,
                ..normal
            },
        });
    }
    Ok(PrintJob {
        machine_name: "Imported CBDDLP".into(),
        resolution,
        display_mm: (f32_at(data, 0x08)?, f32_at(data, 0x0C)?),
        machine_z_mm: f32_at(data, 0x10)?,
        layer_height_mm: f32_at(data, 0x1C)?,
        bottom_layers: u32_at(data, 0x2C)?,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: u32_at(data, 0x54)?,
        blur_level: 0,
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    })
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::Invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| Error::Invalid(format!("{name} is outside the file")))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "CBDDLP field")?
            .try_into()
            .unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "CBDDLP field at {offset:#x} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use byteorder::ReadBytesExt;
    use lumislice_core::{Layer, LayerImage, LayerParams};
    use std::io::{Cursor, Read, Seek, SeekFrom};

    fn demo_job() -> PrintJob {
        let lp = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let mut img = LayerImage::new(64, 64);
        for y in 20..40 {
            for x in 20..40 {
                img.pixels[(y * 64 + x) as usize] = 0xFF;
            }
        }
        let layers = (0..3)
            .map(|i| Layer {
                image: img.clone(),
                z_mm: 0.05 * (i + 1) as f32,
                params: lp,
            })
            .collect();
        PrintJob {
            machine_name: "Demo".into(),
            resolution: (64, 64),
            display_mm: (68.04, 120.96),
            machine_z_mm: 160.0,
            layer_height_mm: 0.05,
            bottom_layers: 4,
            bottom: LayerParams {
                exposure_s: 30.0,
                ..lp
            },
            normal: lp,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1_234_567,
            layers,
        }
    }

    fn check_preview_block(bytes: &[u8], header_field_offset: u64, size: (u32, u32)) {
        let mut c = Cursor::new(bytes);
        c.seek(SeekFrom::Start(header_field_offset)).unwrap();
        let preview_off = c.read_u32::<LittleEndian>().unwrap();
        c.seek(SeekFrom::Start(preview_off as u64)).unwrap();
        let w = c.read_u32::<LittleEndian>().unwrap();
        let h = c.read_u32::<LittleEndian>().unwrap();
        let img_off = c.read_u32::<LittleEndian>().unwrap();
        let img_len = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!((w, h), size);
        assert_eq!(img_off, preview_off + 32);
        assert_eq!(img_len, w * h * 2);
        assert!((img_off as usize) + (img_len as usize) <= bytes.len());
        let pixels = &bytes[img_off as usize..(img_off + img_len) as usize];
        assert!(pixels.chunks_exact(2).any(|pixel| pixel != [0, 0]));
    }

    #[test]
    fn header_and_layers_round_trip() {
        let job = demo_job();
        let bytes = write(&job).unwrap();
        let mut c = Cursor::new(&bytes);
        assert_eq!(c.read_u32::<LittleEndian>().unwrap(), MAGIC_CBDDLP);
        assert_eq!(c.read_u32::<LittleEndian>().unwrap(), VERSION);

        // Verify both large (0x38) and small (0x44) preview headers.
        check_preview_block(&bytes, 0x38, LARGE_PREVIEW_SIZE);
        check_preview_block(&bytes, 0x44, SMALL_PREVIEW_SIZE);

        // layer count field at offset 0x40 (see header layout).
        c.seek(SeekFrom::Start(0x40)).unwrap();
        let n = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(n, 3);

        // layer table offset at 0x3C.
        c.seek(SeekFrom::Start(0x3C)).unwrap();
        let table_off = c.read_u32::<LittleEndian>().unwrap();

        // Check every layer-table entry is in bounds and decodes back to its thresholded image.
        for i in 0..n {
            c.seek(SeekFrom::Start(
                table_off as u64 + (i * LAYER_DEF_LEN) as u64,
            ))
            .unwrap();
            let _z = c.read_f32::<LittleEndian>().unwrap();
            let _exp = c.read_f32::<LittleEndian>().unwrap();
            let _off_delay = c.read_f32::<LittleEndian>().unwrap();
            let data_off = c.read_u32::<LittleEndian>().unwrap();
            let data_len = c.read_u32::<LittleEndian>().unwrap();

            assert!((data_off as usize) + (data_len as usize) <= bytes.len());

            c.seek(SeekFrom::Start(data_off as u64)).unwrap();
            let mut raw = vec![0u8; data_len as usize];
            c.read_exact(&mut raw).unwrap();
            let decoded = rle::decode(&raw, 64 * 64).unwrap();
            let expect: Vec<u8> = job.layers[i as usize]
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(|p| if p >= 0x80 { 0xFF } else { 0x00 })
                .collect();
            assert_eq!(decoded, expect);
        }
    }

    #[test]
    fn rejects_unsupported_anti_alias_level() {
        let mut job = demo_job();
        job.anti_alias_level = 4;
        assert!(write(&job).is_err());
    }

    #[test]
    fn rejects_zero_resolution() {
        let mut job = demo_job();
        job.resolution = (0, 64);
        assert!(write(&job).is_err());
        job.resolution = (64, 0);
        assert!(write(&job).is_err());
    }

    #[test]
    fn rejects_mismatched_layer_dimensions() {
        let mut job = demo_job();
        job.layers[0].image = LayerImage::new(32, 64);
        assert!(write(&job).is_err());
    }

    #[test]
    fn rejects_wrong_pixel_buffer_length() {
        let mut job = demo_job();
        job.layers[0].image.pixels.pop();
        assert!(write(&job).is_err());
    }
}
