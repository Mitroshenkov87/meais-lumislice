//! Encrypted CTB container reader and writer, implemented from the public
//! UVtools format description. Encryption material is always supplied by the
//! caller; no key or IV is embedded in this crate.

use crate::ctb::{
    decode_rle, encode_preview_rle, encode_rle, encode_rle_grayscale, estimated_print_time,
    project_preview, resin_estimates,
};
use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use sha2::{Digest, Sha256};

pub const MAGIC_CTB_ENCRYPTED: u32 = 0x12FD0107;
pub const VERSION: u32 = 5;
pub const ENCRYPTION_MATERIAL_LEN: usize = 52;

const OUTER_HEADER_LEN: usize = 48;
const SETTINGS_LEN: usize = 288;
const SIGNATURE_LEN: usize = 32;
const PREVIEW_HEADER_LEN: usize = 16;
const NOTICE_LEN: usize = 320;
const LAYER_POINTER_LEN: usize = 16;
const LAYER_DEF_LEN: usize = 88;
const LARGE_PREVIEW_SIZE: (u32, u32) = (400, 300);
const SMALL_PREVIEW_SIZE: (u32, u32) = (200, 125);
const CHECKSUM_VALUE: u64 = 0xCAFEBABE;
const PAGE_SIZE: u64 = 1u64 << 32;

pub struct EncryptionMaterial {
    pub aes_key: [u8; 32],
    pub iv: [u8; 16],
    pub layer_xor_key: u32,
}

fn decode_base64(input: &str) -> Vec<u8> {
    fn value(byte: u8) -> u8 {
        match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    }

    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut accumulator = 0u32;
    let mut bits = 0u8;
    for &byte in input.as_bytes().iter().filter(|&&byte| byte != b'=') {
        accumulator = (accumulator << 6) | u32::from(value(byte));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1u32 << bits) - 1;
        }
    }
    out
}

impl EncryptionMaterial {
    /// Derive the fixed container material from UVtools' published obfuscated
    /// constants, and use its published nonzero default layer seed.
    pub fn uvtools_compatible() -> Self {
        fn xor_encoded(encoded: &str) -> Vec<u8> {
            let decoded = decode_base64(encoded);
            let password = b"UVtools";
            decoded
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ password[index % password.len()])
                .collect()
        }

        let aes_key: [u8; 32] = xor_encoded("hQ36XB6yTk+zO02ysyiowt8yC1buK+nbLWyfY40EXoU=")
            .try_into()
            .unwrap();
        let iv: [u8; 16] = xor_encoded("Wld+ampndVJecmVjYH5cWQ==").try_into().unwrap();
        Self {
            aes_key,
            iv,
            layer_xor_key: 0xEFBEADDE,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != ENCRYPTION_MATERIAL_LEN {
            return Err(Error::Invalid(format!(
                "encrypted CTB material must be {ENCRYPTION_MATERIAL_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let mut aes_key = [0u8; 32];
        let mut iv = [0u8; 16];
        aes_key.copy_from_slice(&bytes[..32]);
        iv.copy_from_slice(&bytes[32..48]);
        let layer_xor_key = u32::from_le_bytes(bytes[48..52].try_into().unwrap());
        Ok(Self {
            aes_key,
            iv,
            layer_xor_key,
        })
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("{name} exceeds u32::MAX")))
}

fn put_u16(out: &mut [u8], offset: usize, value: u16) {
    out[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_f32(out: &mut [u8], offset: usize, value: f32) {
    put_u32(out, offset, value.to_bits());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    push_u32(out, value.to_bits());
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflows usize")))?;
    data.get(offset..end)
        .ok_or_else(|| invalid(format!("{name} range {offset}..{end} is outside the file")))
}

fn bytes_at_mut<'a>(
    data: &'a mut [u8],
    offset: usize,
    len: usize,
    name: &str,
) -> Result<&'a mut [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflows usize")))?;
    data.get_mut(offset..end)
        .ok_or_else(|| invalid(format!("{name} range {offset}..{end} is outside the file")))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "u32")?.try_into().unwrap(),
    ))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        bytes_at(data, offset, 2, "u16")?.try_into().unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    Ok(f32::from_bits(u32_at(data, offset)?))
}

fn aes256_cbc(data: &mut [u8], material: &EncryptionMaterial, encrypt: bool) -> Result<()> {
    if data.len() % 16 != 0 {
        return Err(invalid("AES-CBC input is not a multiple of 16 bytes"));
    }
    let cipher = Aes256::new_from_slice(&material.aes_key)
        .map_err(|_| invalid("invalid AES-256 key length"))?;
    let mut previous = material.iv;
    for block in data.chunks_exact_mut(16) {
        if encrypt {
            for (byte, prior) in block.iter_mut().zip(previous) {
                *byte ^= prior;
            }
            cipher.encrypt_block(GenericArray::from_mut_slice(block));
            previous.copy_from_slice(block);
        } else {
            let mut ciphertext = [0u8; 16];
            ciphertext.copy_from_slice(block);
            cipher.decrypt_block(GenericArray::from_mut_slice(block));
            for (byte, prior) in block.iter_mut().zip(previous) {
                *byte ^= prior;
            }
            previous = ciphertext;
        }
    }
    Ok(())
}

fn layer_rle_crypt(seed: u32, layer_index: u32, input: &mut [u8]) {
    if seed == 0 {
        return;
    }
    let init = seed.wrapping_mul(0x2D83CDAC).wrapping_add(0xD8A83423);
    let mut key = layer_index
        .wrapping_mul(0x1E1530CD)
        .wrapping_add(0xEC3D47CD)
        .wrapping_mul(init);
    for (index, byte) in input.iter_mut().enumerate() {
        *byte ^= (key >> (8 * (index & 3))) as u8;
        if index & 3 == 3 {
            key = key.wrapping_add(init);
        }
    }
}

fn signature(material: &EncryptionMaterial) -> Result<[u8; SIGNATURE_LEN]> {
    let mut encrypted = <[u8; SIGNATURE_LEN]>::from(Sha256::digest(CHECKSUM_VALUE.to_le_bytes()));
    aes256_cbc(&mut encrypted, material, true)?;
    Ok(encrypted)
}

fn write_preview(out: &mut Vec<u8>, pixels: &[u16], size: (u32, u32)) -> Result<(u32, u32)> {
    let offset = as_u32(out.len(), "preview offset")?;
    let encoded = encode_preview_rle(pixels);
    push_u32(out, size.0);
    push_u32(out, size.1);
    push_u32(out, offset + PREVIEW_HEADER_LEN as u32);
    push_u32(out, as_u32(encoded.len(), "preview payload size")?);
    out.extend_from_slice(&encoded);
    Ok((offset, as_u32(encoded.len(), "preview payload size")?))
}

fn total_height(job: &PrintJob) -> f32 {
    job.layers
        .iter()
        .map(|layer| layer.z_mm)
        .fold(0.0, f32::max)
}

fn validate_job(job: &PrintJob) -> Result<()> {
    let (width, height) = job.resolution;
    if width == 0 || height == 0 {
        return Err(invalid("encrypted CTB resolution must be non-zero"));
    }
    width
        .checked_mul(height)
        .ok_or_else(|| invalid("encrypted CTB resolution overflows pixel count"))?;
    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(invalid("encrypted CTB anti-alias level must be in 1..=16"));
    }
    if !job.resin_density_g_ml.is_finite()
        || job.resin_density_g_ml <= 0.0
        || !job.resin_cost_per_kg.is_finite()
        || job.resin_cost_per_kg < 0.0
    {
        return Err(invalid("invalid resin density or cost"));
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != width || layer.image.height != height {
            return Err(invalid(format!(
                "layer {index} dimensions do not match job resolution"
            )));
        }
    }
    Ok(())
}

/// Serialize a job as an encrypted CTB v5 container.
pub fn write(job: &PrintJob, material: &EncryptionMaterial) -> Result<Vec<u8>> {
    validate_job(job)?;
    let layer_count = as_u32(job.layers.len(), "layer count")?;
    let (volume, weight, cost) = resin_estimates(job);
    let mut out = vec![0u8; OUTER_HEADER_LEN + SETTINGS_LEN];

    let large_pixels = project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let small_pixels = project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let (large_preview_off, _) = write_preview(&mut out, &large_pixels, LARGE_PREVIEW_SIZE)?;
    let (small_preview_off, _) = write_preview(&mut out, &small_pixels, SMALL_PREVIEW_SIZE)?;

    let machine_name = job.machine_name.as_bytes();
    let machine_name_off = as_u32(out.len(), "machine-name offset")?;
    out.extend_from_slice(machine_name);
    let notice_off = as_u32(out.len(), "notice offset")?;
    out.resize(out.len() + NOTICE_LEN, 0);

    let resin_off = as_u32(out.len(), "resin-parameters offset")?;
    let resin_machine_name_off = resin_off + 40;
    push_u32(&mut out, 0);
    out.extend_from_slice(&[0, 0, 0, 0]);
    push_u32(&mut out, resin_machine_name_off);
    push_u32(&mut out, 0);
    push_u32(&mut out, resin_machine_name_off);
    push_u32(&mut out, 0);
    push_u32(&mut out, resin_machine_name_off);
    push_u32(&mut out, as_u32(machine_name.len(), "machine-name size")?);
    push_f32(&mut out, job.resin_density_g_ml);
    push_u32(&mut out, 0);
    out.extend_from_slice(machine_name);

    let pointers_off = as_u32(out.len(), "layer-pointer offset")?;
    out.resize(out.len() + job.layers.len() * LAYER_POINTER_LEN, 0);
    let mut pointers = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        let record_off = as_u32(out.len(), "layer-record offset")?;
        let data_off = record_off + LAYER_DEF_LEN as u32;
        let pixels = layer.image.pixels.to_vec();
        let grayscale =
            job.anti_alias_level > 1 || pixels.iter().any(|pixel| *pixel != 0 && *pixel != 255);
        let mut encoded = if grayscale {
            encode_rle_grayscale(&pixels)
        } else {
            encode_rle(&pixels)
        };
        layer_rle_crypt(material.layer_xor_key, index as u32, &mut encoded);
        let data_len = as_u32(encoded.len(), "layer RLE size")?;
        pointers.push((record_off, data_off, data_len));

        let mut record = [0u8; LAYER_DEF_LEN];
        put_u32(&mut record, 0x00, LAYER_DEF_LEN as u32);
        put_f32(&mut record, 0x04, layer.z_mm);
        put_f32(&mut record, 0x08, layer.params.exposure_s);
        put_f32(&mut record, 0x0C, 0.0);
        put_u32(&mut record, 0x10, data_off);
        put_u32(&mut record, 0x14, 0);
        put_u32(&mut record, 0x18, data_len);
        put_u32(&mut record, 0x1C, 0);
        put_u32(&mut record, 0x20, 0);
        put_u32(&mut record, 0x24, 0);
        put_f32(&mut record, 0x28, layer.params.lift_height_mm);
        put_f32(&mut record, 0x2C, layer.params.lift_speed_mm_min);
        put_f32(&mut record, 0x30, layer.params.lift_height_2_mm);
        put_f32(&mut record, 0x34, layer.params.lift_speed_2_mm_min);
        put_f32(&mut record, 0x38, layer.params.retract_speed_mm_min);
        put_f32(&mut record, 0x3C, layer.params.retract_height_2_mm);
        put_f32(&mut record, 0x40, layer.params.retract_speed_2_mm_min);
        put_f32(&mut record, 0x44, layer.params.rest_before_lift_s);
        put_f32(&mut record, 0x48, layer.params.rest_after_lift_s);
        put_f32(&mut record, 0x4C, layer.params.light_off_delay_s);
        put_f32(&mut record, 0x50, f32::from(layer.params.light_pwm));
        put_u32(&mut record, 0x54, 0);
        out.extend_from_slice(&record);
        out.extend_from_slice(&encoded);
    }

    push_u32(&mut out, 1_109_414_650);
    push_u32(&mut out, 0);
    let signature_off = as_u32(out.len(), "signature offset")?;
    let signature = signature(material)?;
    out.extend_from_slice(&signature);
    push_u32(&mut out, 1_833_054_899);

    for (index, (record_off, _, _)) in pointers.iter().enumerate() {
        let at = pointers_off as usize + index * LAYER_POINTER_LEN;
        put_u32(&mut out, at, *record_off);
        put_u32(&mut out, at + 4, 0);
        put_u32(&mut out, at + 8, LAYER_DEF_LEN as u32);
        put_u32(&mut out, at + 12, 0);
    }

    let settings = &mut out[OUTER_HEADER_LEN..OUTER_HEADER_LEN + SETTINGS_LEN];
    put_u64(settings, 0x00, CHECKSUM_VALUE);
    put_u32(settings, 0x08, pointers_off);
    put_f32(settings, 0x0C, job.display_mm.0);
    put_f32(settings, 0x10, job.display_mm.1);
    put_f32(settings, 0x14, job.machine_z_mm);
    put_f32(settings, 0x20, total_height(job));
    put_f32(settings, 0x24, job.layer_height_mm);
    put_f32(settings, 0x28, job.normal.exposure_s);
    put_f32(settings, 0x2C, job.bottom.exposure_s);
    put_f32(settings, 0x30, 0.0);
    put_u32(settings, 0x34, job.bottom_layers);
    put_u32(settings, 0x38, job.resolution.0);
    put_u32(settings, 0x3C, job.resolution.1);
    put_u32(settings, 0x40, layer_count);
    put_u32(settings, 0x44, large_preview_off);
    put_u32(settings, 0x48, small_preview_off);
    put_u32(settings, 0x4C, estimated_print_time(job));
    put_u32(settings, 0x50, 1);
    put_f32(settings, 0x54, job.bottom.lift_height_mm);
    put_f32(settings, 0x58, job.bottom.lift_speed_mm_min);
    put_f32(settings, 0x5C, job.normal.lift_height_mm);
    put_f32(settings, 0x60, job.normal.lift_speed_mm_min);
    put_f32(settings, 0x64, job.normal.retract_speed_mm_min);
    put_f32(settings, 0x68, volume);
    put_f32(settings, 0x6C, weight);
    put_f32(settings, 0x70, cost);
    put_f32(settings, 0x74, 0.0);
    put_u32(settings, 0x78, 1);
    put_u16(settings, 0x7C, job.normal.light_pwm);
    put_u16(settings, 0x7E, job.bottom.light_pwm);
    put_u32(settings, 0x80, material.layer_xor_key);
    put_f32(settings, 0x84, job.bottom.lift_height_2_mm);
    put_f32(settings, 0x88, job.bottom.lift_speed_2_mm_min);
    put_f32(settings, 0x8C, job.normal.lift_height_2_mm);
    put_f32(settings, 0x90, job.normal.lift_speed_2_mm_min);
    put_f32(settings, 0x94, job.normal.retract_height_2_mm);
    put_f32(settings, 0x98, job.normal.retract_speed_2_mm_min);
    put_f32(settings, 0x9C, job.normal.rest_after_lift_s);
    put_u32(settings, 0xA0, machine_name_off);
    put_u32(
        settings,
        0xA4,
        as_u32(machine_name.len(), "machine-name size")?,
    );
    settings[0xA8] = 0x0F;
    put_u16(settings, 0xA9, 0);
    settings[0xAB] = 0;
    put_u32(settings, 0xAC, job.modified_timestamp_minutes);
    put_u32(settings, 0xB0, job.anti_alias_level);
    put_f32(settings, 0xB4, job.normal.light_off_delay_s);
    put_f32(settings, 0xB8, 0.0);
    put_u32(settings, 0xBC, job.transition_layers);
    put_f32(settings, 0xC0, job.bottom.retract_speed_mm_min);
    put_f32(settings, 0xC4, job.bottom.retract_speed_2_mm_min);
    put_u32(settings, 0xC8, 0);
    put_f32(settings, 0xCC, 4.0);
    put_u32(settings, 0xD0, 0);
    put_f32(settings, 0xD4, 4.0);
    put_f32(settings, 0xD8, job.normal.light_off_delay_s);
    put_f32(settings, 0xDC, job.normal.rest_after_lift_s);
    put_f32(settings, 0xE0, job.normal.rest_before_lift_s);
    put_f32(settings, 0xE4, job.bottom.retract_height_2_mm);
    put_u32(settings, 0xE8, 0);
    put_u32(settings, 0xEC, 0);
    put_u32(settings, 0xF0, 4);
    put_u32(settings, 0xF4, layer_count.saturating_sub(1));
    put_u32(settings, 0x108, notice_off);
    put_u32(settings, 0x10C, NOTICE_LEN as u32);
    put_u32(settings, 0x110, 0);
    put_u32(settings, 0x114, resin_off);
    put_u32(settings, 0x118, 0);
    put_u32(settings, 0x11C, 0);
    aes256_cbc(settings, material, true)?;

    put_u32(&mut out, 0x00, MAGIC_CTB_ENCRYPTED);
    put_u32(&mut out, 0x04, SETTINGS_LEN as u32);
    put_u32(&mut out, 0x08, OUTER_HEADER_LEN as u32);
    put_u32(&mut out, 0x0C, 0);
    put_u32(&mut out, 0x10, VERSION);
    put_u32(&mut out, 0x14, SIGNATURE_LEN as u32);
    put_u32(&mut out, 0x18, signature_off);
    put_u32(&mut out, 0x1C, 0);
    put_u16(&mut out, 0x20, 1);
    put_u16(&mut out, 0x22, 1);
    put_u32(&mut out, 0x24, 0);
    put_u32(&mut out, 0x28, 42);
    put_u32(&mut out, 0x2C, 0);
    Ok(out)
}

fn absolute_offset(page: u32, offset: u32) -> Result<usize> {
    let absolute = u64::from(page)
        .checked_mul(PAGE_SIZE)
        .and_then(|base| base.checked_add(u64::from(offset)))
        .ok_or_else(|| invalid("layer offset overflow"))?;
    usize::try_from(absolute).map_err(|_| invalid("layer offset does not fit usize"))
}

/// Read an encrypted CTB container and reconstruct its job and decoded layers.
pub fn read(data: &[u8], material: &EncryptionMaterial) -> Result<PrintJob> {
    if u32_at(data, 0)? != MAGIC_CTB_ENCRYPTED {
        return Err(invalid("not an encrypted CTB container"));
    }
    let version = u32_at(data, 0x10)?;
    if !(4..=5).contains(&version) {
        return Err(Error::UnsupportedVersion(version));
    }
    if u32_at(data, 0x04)? as usize != SETTINGS_LEN {
        return Err(invalid("encrypted CTB settings block is not 288 bytes"));
    }
    let settings_off = u32_at(data, 0x08)? as usize;
    let signature_off = u32_at(data, 0x18)? as usize;
    let signature_size = u32_at(data, 0x14)? as usize;
    if signature_size != SIGNATURE_LEN {
        return Err(invalid("encrypted CTB signature is not 32 bytes"));
    }
    let expected_signature = signature(material)?;
    if bytes_at(data, signature_off, SIGNATURE_LEN, "signature")? != expected_signature {
        return Err(invalid("encrypted CTB signature mismatch"));
    }
    let mut settings = bytes_at(data, settings_off, SETTINGS_LEN, "settings")?.to_vec();
    aes256_cbc(&mut settings, material, false)?;

    let width = u32_at(&settings, 0x38)?;
    let height = u32_at(&settings, 0x3C)?;
    let expected_pixels = usize::try_from(
        width
            .checked_mul(height)
            .ok_or_else(|| invalid("encrypted CTB resolution overflows pixel count"))?,
    )
    .map_err(|_| invalid("encrypted CTB pixel count does not fit usize"))?;
    let layer_count = u32_at(&settings, 0x40)? as usize;
    let pointers_off = u32_at(&settings, 0x08)? as usize;
    bytes_at(
        data,
        pointers_off,
        layer_count
            .checked_mul(LAYER_POINTER_LEN)
            .ok_or_else(|| invalid("layer-pointer table overflow"))?,
        "layer-pointer table",
    )?;
    let machine_name_off = u32_at(&settings, 0xA0)? as usize;
    let machine_name_size = u32_at(&settings, 0xA4)? as usize;
    let machine_name = if machine_name_size == 0 {
        String::new()
    } else {
        std::str::from_utf8(bytes_at(
            data,
            machine_name_off,
            machine_name_size,
            "machine name",
        )?)
        .map_err(|_| invalid("machine name is not UTF-8"))?
        .to_owned()
    };
    let normal = LayerParams {
        exposure_s: f32_at(&settings, 0x28)?,
        lift_height_mm: f32_at(&settings, 0x5C)?,
        lift_speed_mm_min: f32_at(&settings, 0x60)?,
        retract_speed_mm_min: f32_at(&settings, 0x64)?,
        light_off_delay_s: f32_at(&settings, 0xB4)?,
        rest_before_lift_s: f32_at(&settings, 0xE0)?,
        rest_after_lift_s: f32_at(&settings, 0xDC)?,
        lift_height_2_mm: f32_at(&settings, 0x8C)?,
        lift_speed_2_mm_min: f32_at(&settings, 0x90)?,
        retract_height_2_mm: f32_at(&settings, 0x94)?,
        retract_speed_2_mm_min: f32_at(&settings, 0x98)?,
        light_pwm: u16_at(&settings, 0x7C)?,
    };
    let bottom = LayerParams {
        exposure_s: f32_at(&settings, 0x2C)?,
        lift_height_mm: f32_at(&settings, 0x54)?,
        lift_speed_mm_min: f32_at(&settings, 0x58)?,
        retract_speed_mm_min: f32_at(&settings, 0xC0)?,
        lift_height_2_mm: f32_at(&settings, 0x84)?,
        lift_speed_2_mm_min: f32_at(&settings, 0x88)?,
        retract_height_2_mm: f32_at(&settings, 0xE4)?,
        retract_speed_2_mm_min: f32_at(&settings, 0xC4)?,
        light_pwm: u16_at(&settings, 0x7E)?,
        ..normal
    };
    let layer_xor_key = u32_at(&settings, 0x80)?;
    let anti_alias_level = u32_at(&settings, 0xB0)?;
    if !(1..=16).contains(&anti_alias_level) {
        return Err(invalid("encrypted CTB anti-alias level is outside 1..=16"));
    }
    let weight = f32_at(&settings, 0x6C)?;
    let cost = f32_at(&settings, 0x70)?;
    let resin_off = u32_at(&settings, 0x114)? as usize;
    let resin_density_g_ml = if version >= 5 && resin_off != 0 {
        f32_at(data, resin_off + 0x20)?
    } else {
        1.1
    };
    let resin_cost_per_kg = if weight > 0.0 {
        cost * 1000.0 / weight
    } else {
        30.0
    };

    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let pointer = pointers_off + index * LAYER_POINTER_LEN;
        if u32_at(data, pointer + 8)? as usize != LAYER_DEF_LEN {
            return Err(invalid(format!("layer {index} record size is not 88")));
        }
        let record_off = absolute_offset(u32_at(data, pointer + 4)?, u32_at(data, pointer)?)?;
        let record = bytes_at(data, record_off, LAYER_DEF_LEN, "layer record")?;
        if u32_at(record, 0)? as usize != LAYER_DEF_LEN {
            return Err(invalid(format!("layer {index} definition size is not 88")));
        }
        let data_off = absolute_offset(u32_at(record, 0x14)?, u32_at(record, 0x10)?)?;
        let data_len = u32_at(record, 0x18)? as usize;
        let mut rle = bytes_at(data, data_off, data_len, "layer RLE")?.to_vec();
        let encrypted_off = u32_at(record, 0x20)? as usize;
        let encrypted_len = u32_at(record, 0x24)? as usize;
        if encrypted_len > 0 {
            let encrypted = bytes_at_mut(
                &mut rle,
                encrypted_off,
                encrypted_len,
                "encrypted layer range",
            )?;
            aes256_cbc(encrypted, material, false)?;
        }
        layer_rle_crypt(layer_xor_key, index as u32, &mut rle);
        let pixels = decode_rle(&rle, expected_pixels)?;
        layers.push(Layer {
            image: LayerImage {
                width,
                height,
                pixels: pixels.into(),
            },
            z_mm: f32_at(record, 0x04)?,
            params: LayerParams {
                exposure_s: f32_at(record, 0x08)?,
                lift_height_mm: f32_at(record, 0x28)?,
                lift_speed_mm_min: f32_at(record, 0x2C)?,
                retract_speed_mm_min: f32_at(record, 0x38)?,
                light_off_delay_s: f32_at(record, 0x4C)?,
                rest_before_lift_s: f32_at(record, 0x44)?,
                rest_after_lift_s: f32_at(record, 0x48)?,
                lift_height_2_mm: f32_at(record, 0x30)?,
                lift_speed_2_mm_min: f32_at(record, 0x34)?,
                retract_height_2_mm: f32_at(record, 0x3C)?,
                retract_speed_2_mm_min: f32_at(record, 0x40)?,
                light_pwm: f32_at(record, 0x50)? as u16,
            },
        });
    }

    Ok(PrintJob {
        machine_name,
        resolution: (width, height),
        display_mm: (f32_at(&settings, 0x0C)?, f32_at(&settings, 0x10)?),
        machine_z_mm: f32_at(&settings, 0x14)?,
        layer_height_mm: f32_at(&settings, 0x24)?,
        bottom_layers: u32_at(&settings, 0x34)?,
        bottom,
        normal,
        transition_layers: u32_at(&settings, 0xBC)?,
        anti_alias_level,
        blur_level: 0,
        resin_density_g_ml,
        resin_cost_per_kg,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: u32_at(&settings, 0xAC)?,
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material() -> EncryptionMaterial {
        let mut state = 0x9E37_79B9u32;
        let mut bytes = [0u8; ENCRYPTION_MATERIAL_LEN];
        for byte in &mut bytes {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        EncryptionMaterial::from_bytes(&bytes).unwrap()
    }

    fn demo_job() -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(16, 16);
        for y in 3..11 {
            for x in 2..13 {
                image.pixels[y * 16 + x] = 255;
            }
        }
        let layers = (0..3)
            .map(|index| Layer {
                image: image.clone(),
                z_mm: (index + 1) as f32 * 0.05,
                params: if index == 0 {
                    LayerParams {
                        exposure_s: 35.0,
                        ..normal
                    }
                } else {
                    normal
                },
            })
            .collect();
        PrintJob {
            machine_name: "Encrypted demo".into(),
            resolution: (16, 16),
            display_mm: (16.0, 16.0),
            machine_z_mm: 20.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: LayerParams {
                exposure_s: 35.0,
                ..normal
            },
            normal,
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

    #[test]
    fn material_length_is_checked() {
        assert!(EncryptionMaterial::from_bytes(&[0; 3]).is_err());
    }

    #[test]
    fn cbc_and_layer_crypt_are_symmetric() {
        let material = material();
        let mut data: Vec<u8> = (0..64).map(|value| value as u8).collect();
        let original = data.clone();
        aes256_cbc(&mut data, &material, true).unwrap();
        assert_ne!(data, original);
        aes256_cbc(&mut data, &material, false).unwrap();
        assert_eq!(data, original);

        let mut layer = original.clone();
        layer_rle_crypt(material.layer_xor_key, 7, &mut layer);
        assert_ne!(layer, original);
        layer_rle_crypt(material.layer_xor_key, 7, &mut layer);
        assert_eq!(layer, original);
    }

    #[test]
    fn encrypted_job_round_trip_preserves_layers_and_settings() {
        let job = demo_job();
        let compatible = EncryptionMaterial::uvtools_compatible();
        assert_ne!(compatible.layer_xor_key, 0);
        let bytes = write(&job, &compatible).unwrap();
        assert_eq!(u32_at(&bytes, 0).unwrap(), MAGIC_CTB_ENCRYPTED);
        assert_eq!(u32_at(&bytes, 0x10).unwrap(), VERSION);
        assert_ne!(
            &bytes[OUTER_HEADER_LEN..OUTER_HEADER_LEN + SETTINGS_LEN],
            &vec![0; SETTINGS_LEN][..]
        );
        let decoded = read(&bytes, &compatible).unwrap();
        assert_eq!(decoded.machine_name, job.machine_name);
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.display_mm, job.display_mm);
        assert_eq!(decoded.layer_height_mm, job.layer_height_mm);
        assert_eq!(decoded.bottom_layers, job.bottom_layers);
        assert_eq!(decoded.anti_alias_level, job.anti_alias_level);
        assert_eq!(
            decoded.modified_timestamp_minutes,
            job.modified_timestamp_minutes
        );
        assert_eq!(decoded.layers.len(), job.layers.len());
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.image.pixels, expected.image.pixels);
            assert_eq!(actual.z_mm, expected.z_mm);
            assert_eq!(actual.params.exposure_s, expected.params.exposure_s);
            assert_eq!(
                actual.params.light_off_delay_s,
                expected.params.light_off_delay_s
            );
        }
        let settings_off = OUTER_HEADER_LEN;
        let mut settings = bytes[settings_off..settings_off + SETTINGS_LEN].to_vec();
        aes256_cbc(&mut settings, &compatible, false).unwrap();
        assert_eq!(settings[0xA8], 0x0F);
        assert_eq!(u32_at(&settings, 0xF0).unwrap(), 4);
        assert_eq!(u32_at(&settings, 0xF4).unwrap(), 2);
    }

    #[test]
    fn aa1_grayscale_pixels_use_grayscale_rle() {
        let mut job = demo_job();
        job.layers[0].image.pixels.raw_mut()[5] = 200;
        let material = EncryptionMaterial::uvtools_compatible();
        let bytes = write(&job, &material).unwrap();
        let decoded = read(&bytes, &material).unwrap();
        assert_eq!(decoded.layers[0].image.pixels[5], 201);
    }

    #[test]
    fn reader_accepts_optional_layer_aes_ranges() {
        let material = material();
        let mut bytes = write(&demo_job(), &material).unwrap();
        let mut settings = bytes[OUTER_HEADER_LEN..OUTER_HEADER_LEN + SETTINGS_LEN].to_vec();
        aes256_cbc(&mut settings, &material, false).unwrap();
        let pointers_off = u32_at(&settings, 0x08).unwrap() as usize;
        let record_off = u32_at(&bytes, pointers_off).unwrap() as usize;
        let data_off = u32_at(&bytes, record_off + 0x10).unwrap() as usize;
        let encrypted_len = 16;
        aes256_cbc(
            &mut bytes[data_off..data_off + encrypted_len],
            &material,
            true,
        )
        .unwrap();
        put_u32(&mut bytes, record_off + 0x20, 0);
        put_u32(&mut bytes, record_off + 0x24, encrypted_len as u32);
        let decoded = read(&bytes, &material).unwrap();
        assert_eq!(
            decoded.layers[0].image.pixels,
            demo_job().layers[0].image.pixels
        );
    }

    #[test]
    fn reader_rejects_a_bad_signature() {
        let material = material();
        let mut bytes = write(&demo_job(), &material).unwrap();
        let signature_off = u32_at(&bytes, 0x18).unwrap() as usize;
        bytes[signature_off] ^= 1;
        assert!(read(&bytes, &material).is_err());
    }
}
