//! Anycubic Photon Workshop archive and binary output, plus the PW0 layer codec.
//!
//! PM4U and related current models use a ZIP container with JSON machine
//! settings, per-layer motion parameters, PNG previews, and nibble RLE images.

use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use serde_json::json;
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const ARCHIVE_FORMATS: &[&str] = &["pm4u", "pm7", "pm7m", "pwsz", "pp1", "pp1m"];

const SETTINGS_FILE: &str = "anycubic_photon_resins.pwsp";
const LAYERS_FILE: &str = "layers_controller.conf";
const PRINT_INFO_FILE: &str = "print_info.json";
const SOFTWARE_INFO_FILE: &str = "software_info.conf";
const MAX_UNIFORM_RUN: usize = 0x0FFF;
const MAX_GRAY_RUN: usize = 0x0F;

pub fn write(job: &PrintJob, suffix: &str) -> Result<Vec<u8>> {
    if !ARCHIVE_FORMATS.contains(&suffix) {
        if crate::anycubic_binary::BINARY_FORMATS.contains(&suffix) {
            return crate::anycubic_binary::write(job, suffix);
        }
        return Err(Error::Invalid(format!(
            "unsupported Anycubic suffix: {suffix}; supported archive formats: {}",
            ARCHIVE_FORMATS.join(", ")
        )));
    }
    if job.layers.is_empty() {
        return Err(Error::Invalid(
            "Anycubic output requires at least one layer".into(),
        ));
    }
    for layer in &job.layers {
        layer.image.validate()?;
    }

    let cursor = Cursor::new(Vec::new());
    let mut archive = ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    add_json_entry(
        &mut archive,
        SETTINGS_FILE,
        &settings_json(job, suffix),
        options,
    )?;
    add_json_entry(&mut archive, LAYERS_FILE, &layers_json(job), options)?;
    add_json_entry(
        &mut archive,
        PRINT_INFO_FILE,
        &print_info_json(job),
        options,
    )?;
    add_json_entry(
        &mut archive,
        SOFTWARE_INFO_FILE,
        &software_info_json(),
        options,
    )?;
    add_entry(
        &mut archive,
        "preview_images/preview_0.png",
        &preview_png(job, (224, 168))?,
        options,
    )?;
    add_entry(
        &mut archive,
        "preview_images/preview_1.png",
        &preview_png(job, (336, 252))?,
        options,
    )?;
    for (index, layer) in job.layers.iter().enumerate() {
        add_entry(
            &mut archive,
            &format!("layer_images/layer_{index}.pw0Img"),
            &encode_pw0_rle(&layer.image.pixels.to_vec()),
            options,
        )?;
    }
    Ok(archive
        .finish()
        .map_err(|error| Error::Invalid(format!("failed to finish Anycubic archive: {error}")))?
        .into_inner())
}

fn add_json_entry(
    archive: &mut ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    value: &serde_json::Value,
    options: SimpleFileOptions,
) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| Error::Invalid(format!("failed to serialize {name}: {error}")))?;
    add_entry(archive, name, &bytes, options)
}

fn add_entry(
    archive: &mut ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    bytes: &[u8],
    options: SimpleFileOptions,
) -> Result<()> {
    archive
        .start_file(name, options)
        .map_err(|error| Error::Invalid(format!("failed to start {name}: {error}")))?;
    archive
        .write_all(bytes)
        .map_err(|error| Error::Invalid(format!("failed to write {name}: {error}")))
}

fn settings_json(job: &PrintJob, suffix: &str) -> serde_json::Value {
    let pixel_x = job.display_mm.0 * 1000.0 / job.resolution.0 as f32;
    let pixel_y = job.display_mm.1 * 1000.0 / job.resolution.1 as f32;
    let picture = format!("{}.png", job.machine_name.replace(' ', ""));
    json!({
        "version": "3",
        "machine_type": {
            "version": "3",
            "name": job.machine_name,
            "key_suffix": suffix,
            "key_image_format": "pw0Img",
            "res_x": job.resolution.0,
            "res_y": job.resolution.1,
            "xy_pixel": pixel_x,
            "xy_pixel_y": pixel_y,
            "rotate_z": 0.0,
            "max_samples": 16,
            "property": 119,
            "print_xsize": job.display_mm.0,
            "print_ysize": job.display_mm.1,
            "print_zsize": job.machine_z_mm,
            "max_file_version": 518,
            "prev_back_color": [0.0, 0.28, 0.39],
            "prev_model_color": [0.8, 0.8, 0.8],
            "prev_supports_color": [0.07, 0.93, 0.93],
            "prev_image_size": [224, 168],
            "child_screen": [{ "x": 0, "y": 0, "width": 0, "height": 0 }],
            "prev2_back_color": [0.08, 0.11, 0.16],
            "prev2_image_size": [336, 252],
            "raster_segments_capacity": 0,
            "raster_antialiasing": 8,
            "cloudprev_back_color": [0.0, 0.28,0.39],
            "cloudprev_imag_size": [800, 600],
            "print_platform_zheights": [0.0]
        },
        "machine_extern": {
            "version": "3",
            "alias": job.machine_name,
            "picture": picture,
            "cloud_property": 0,
            "device_cn_code": "",
            "factory_resins": [],
            "user_resins": [{
                "version": "3",
                "property": {
                    "version": "3",
                    "code": "10",
                    "currency": "USD",
                    "price": job.resin_cost_per_kg,
                    "type": "Standard resin",
                    "volume": 1000.0,
                    "subfunc_code": 0,
                    "density": job.resin_density_g_ml,
                    "target_temperature": 25.0,
                    "film_name": "NFEP",
                    "name": "default_resin"
                },
                "slicepara": {
                    "anti_count": job.anti_alias_level,
                    "blur_level": job.blur_level,
                    "bottom_layer_count": job.bottom_layers,
                    "bottom_wait_time_before_cure": job.bottom.light_off_delay_s,
                    "bottom_exposure_time": job.bottom.exposure_s,
                    "bottom_wait_time_after_cure": job.bottom.rest_before_lift_s,
                    "bottom_wait_time_after_lift": job.bottom.rest_after_lift_s,
                    "bottom_exposure_time_dual": job.bottom.exposure_s,
                    "exposure_time": job.normal.exposure_s,
                    "wait_time_after_cure": job.normal.rest_before_lift_s,
                    "gray_level": 0,
                    "wait_time_before_cure": job.normal.light_off_delay_s,
                    "use_individual_layer_para": 1,
                    "use_random_erode": 0,
                    "layer_height": job.layer_height_mm,
                    "lift_height": job.normal.lift_height_mm,
                    "lift_speed": job.normal.lift_speed_mm_min / 60.0,
                    "zdown_speed": job.normal.retract_speed_mm_min / 60.0,
                    "wait_time_after_lift": job.normal.rest_after_lift_s,
                    "light_pwm": job.normal.light_pwm,
                    "bottom_light_pwm": job.bottom.light_pwm,
                    "lift_height2": job.normal.lift_height_2_mm,
                    "lift_speed2": job.normal.lift_speed_2_mm_min / 60.0,
                    "retract_height2": job.normal.retract_height_2_mm,
                    "retract_speed2": job.normal.retract_speed_2_mm_min / 60.0
                }
            }],
            "active_resins": ["default_resin"],
            "firmware_calc_print_time": 1
        }
    })
}

fn layers_json(job: &PrintJob) -> serde_json::Value {
    let layers: Vec<_> = job
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| {
            let previous_z = index
                .checked_sub(1)
                .map_or(0.0, |previous| job.layers[previous].z_mm);
            json!({
                "exposure_time": layer.params.exposure_s,
                "layer_index": index,
                "layer_minheight": previous_z,
                "layer_thickness": layer.height_mm(previous_z),
                "zup_height": layer.params.lift_height_mm,
                "zup_speed": layer.params.lift_speed_mm_min / 60.0,
                "zup_height2": layer.params.lift_height_2_mm,
                "zup_speed2": layer.params.lift_speed_2_mm_min / 60.0,
                "zdown_height2": layer.params.retract_height_2_mm,
                "zdown_speed2": layer.params.retract_speed_2_mm_min / 60.0,
                "wait_time_after_cure": layer.params.rest_before_lift_s,
                "wait_time_after_lift": layer.params.rest_after_lift_s,
                "wait_time_before_cure": layer.params.light_off_delay_s,
                "light_pwm": layer.params.light_pwm
            })
        })
        .collect();
    json!({ "count": layers.len(), "paras": layers })
}

fn print_info_json(job: &PrintJob) -> serde_json::Value {
    json!({
        "model_layers_count": job.layers.len(),
        "cost": 0.0,
        "currency": "USD",
        "print_time": 0.0,
        "volume": 0.0,
        "weight": 0.0,
        "sub_estimated_infos": []
    })
}

fn software_info_json() -> serde_json::Value {
    json!({
        "mark": "Lumislice",
        "opengl": "3.3-CoreProfile",
        "os": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION")
    })
}

fn preview_png(job: &PrintJob, size: (u32, u32)) -> Result<Vec<u8>> {
    let preview = crate::ctb::project_preview(&job.layers, job.resolution, size);
    let mut rgb = Vec::with_capacity(preview.len() * 3);
    for pixel in preview {
        let red = ((pixel >> 11) & 0x1F) as u8;
        let green = ((pixel >> 5) & 0x3F) as u8;
        let blue = (pixel & 0x1F) as u8;
        rgb.extend_from_slice(&[
            (red << 3) | (red >> 2),
            (green << 2) | (green >> 4),
            (blue << 3) | (blue >> 2),
        ]);
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), size.0, size.1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| Error::Invalid(format!("failed to write preview header: {error}")))?;
        writer
            .write_image_data(&rgb)
            .map_err(|error| Error::Invalid(format!("failed to write preview pixels: {error}")))?;
    }
    Ok(bytes)
}

pub fn read(data: &[u8]) -> Result<(PrintJob, String)> {
    if data.starts_with(crate::anycubic_binary::MAGIC) {
        return crate::anycubic_binary::read_auto(data);
    }
    let mut archive = ZipArchive::new(Cursor::new(data))
        .map_err(|error| Error::Invalid(format!("invalid Anycubic archive: {error}")))?;
    let settings = read_json_entry(&mut archive, SETTINGS_FILE)?;
    let controller = read_json_entry(&mut archive, LAYERS_FILE)?;
    let machine = &settings["machine_type"];
    let suffix = machine["key_suffix"]
        .as_str()
        .ok_or_else(|| Error::Invalid("Anycubic machine key_suffix is missing".into()))?
        .to_owned();
    if !ARCHIVE_FORMATS.contains(&suffix.as_str()) {
        return Err(Error::Invalid(format!(
            "unsupported Anycubic archive suffix: {suffix}"
        )));
    }
    let resolution = (
        json_u32(&machine["res_x"], "Anycubic res_x")?,
        json_u32(&machine["res_y"], "Anycubic res_y")?,
    );
    let expected_pixels = resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid Anycubic resolution".into()))?;
    let resin = settings["machine_extern"]["user_resins"]
        .as_array()
        .and_then(|resins| resins.first())
        .ok_or_else(|| Error::Invalid("Anycubic archive has no resin settings".into()))?;
    let slice = &resin["slicepara"];
    let normal = LayerParams {
        exposure_s: json_f32(&slice["exposure_time"], "exposure_time")?,
        lift_height_mm: json_f32(&slice["lift_height"], "lift_height")?,
        lift_speed_mm_min: json_f32(&slice["lift_speed"], "lift_speed")? * 60.0,
        retract_speed_mm_min: json_f32(&slice["zdown_speed"], "zdown_speed")? * 60.0,
        light_off_delay_s: json_f32(&slice["wait_time_before_cure"], "wait_time_before_cure")?,
        rest_before_lift_s: json_f32_or(
            &slice["wait_time_after_cure"],
            "wait_time_after_cure",
            0.0,
        )?,
        rest_after_lift_s: json_f32_or(
            &slice["wait_time_after_lift"],
            "wait_time_after_lift",
            0.0,
        )?,
        lift_height_2_mm: json_f32_or(&slice["lift_height2"], "lift_height2", 0.0)?,
        lift_speed_2_mm_min: json_f32_or(&slice["lift_speed2"], "lift_speed2", 0.0)? * 60.0,
        retract_height_2_mm: json_f32_or(&slice["retract_height2"], "retract_height2", 0.0)?,
        retract_speed_2_mm_min: json_f32_or(&slice["retract_speed2"], "retract_speed2", 0.0)?
            * 60.0,
        light_pwm: json_u16_or(&slice["light_pwm"], "light_pwm", 255)?,
    };
    let bottom = LayerParams {
        exposure_s: json_f32(&slice["bottom_exposure_time"], "bottom_exposure_time")?,
        light_off_delay_s: json_f32(
            &slice["bottom_wait_time_before_cure"],
            "bottom_wait_time_before_cure",
        )?,
        rest_before_lift_s: json_f32_or(
            &slice["bottom_wait_time_after_cure"],
            "bottom_wait_time_after_cure",
            0.0,
        )?,
        rest_after_lift_s: json_f32_or(
            &slice["bottom_wait_time_after_lift"],
            "bottom_wait_time_after_lift",
            0.0,
        )?,
        light_pwm: json_u16_or(&slice["bottom_light_pwm"], "bottom_light_pwm", 255)?,
        ..normal
    };
    let parameters = controller["paras"]
        .as_array()
        .ok_or_else(|| Error::Invalid("Anycubic layer parameters are missing".into()))?;
    let layer_height_mm = json_f32(&slice["layer_height"], "layer_height")?;
    let mut layers = Vec::with_capacity(parameters.len());
    for (index, values) in parameters.iter().enumerate() {
        let name = format!("layer_images/layer_{index}.pw0Img");
        let encoded = read_entry(&mut archive, &name)?;
        let pixels = decode_pw0_rle(&encoded, expected_pixels)?;
        let thickness = values["layer_thickness"]
            .as_f64()
            .map_or(Ok(layer_height_mm), |value| {
                finite_f32(value, "layer_thickness")
            })?;
        let minimum_z = json_f32(&values["layer_minheight"], "layer_minheight")?;
        layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: minimum_z + thickness,
            params: LayerParams {
                exposure_s: json_f32(&values["exposure_time"], "layer exposure_time")?,
                lift_height_mm: json_f32(&values["zup_height"], "zup_height")?,
                lift_speed_mm_min: json_f32(&values["zup_speed"], "zup_speed")? * 60.0,
                rest_before_lift_s: json_f32_or(
                    &values["wait_time_after_cure"],
                    "wait_time_after_cure",
                    normal.rest_before_lift_s,
                )?,
                rest_after_lift_s: json_f32_or(
                    &values["wait_time_after_lift"],
                    "wait_time_after_lift",
                    normal.rest_after_lift_s,
                )?,
                lift_height_2_mm: json_f32_or(
                    &values["zup_height2"],
                    "zup_height2",
                    normal.lift_height_2_mm,
                )?,
                lift_speed_2_mm_min: json_f32_or(
                    &values["zup_speed2"],
                    "zup_speed2",
                    normal.lift_speed_2_mm_min / 60.0,
                )? * 60.0,
                retract_height_2_mm: json_f32_or(
                    &values["zdown_height2"],
                    "zdown_height2",
                    normal.retract_height_2_mm,
                )?,
                retract_speed_2_mm_min: json_f32_or(
                    &values["zdown_speed2"],
                    "zdown_speed2",
                    normal.retract_speed_2_mm_min / 60.0,
                )? * 60.0,
                light_pwm: json_u16_or(&values["light_pwm"], "light_pwm", normal.light_pwm)?,
                ..normal
            },
        });
    }
    Ok((
        PrintJob {
            machine_name: machine["name"]
                .as_str()
                .unwrap_or("Imported Anycubic")
                .into(),
            resolution,
            display_mm: (
                json_f32(&machine["print_xsize"], "print_xsize")?,
                json_f32(&machine["print_ysize"], "print_ysize")?,
            ),
            machine_z_mm: json_f32(&machine["print_zsize"], "print_zsize")?,
            layer_height_mm,
            bottom_layers: json_u32(&slice["bottom_layer_count"], "bottom_layer_count")?,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: json_u32(&slice["anti_count"], "anti_count")?,
            blur_level: json_u32(&slice["blur_level"], "blur_level")?,
            resin_density_g_ml: json_f32(&resin["property"]["density"], "resin density")?,
            resin_cost_per_kg: json_f32(&resin["property"]["price"], "resin price")?,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers,
        },
        suffix,
    ))
}

fn read_entry(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|error| Error::Invalid(format!("missing Anycubic entry {name}: {error}")))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).map_err(|error| {
        Error::Invalid(format!("failed to read Anycubic entry {name}: {error}"))
    })?;
    Ok(bytes)
}

fn read_json_entry(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<serde_json::Value> {
    serde_json::from_slice(&read_entry(archive, name)?)
        .map_err(|error| Error::Invalid(format!("invalid Anycubic JSON entry {name}: {error}")))
}

fn json_u32(value: &serde_json::Value, name: &str) -> Result<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| Error::Invalid(format!("invalid Anycubic {name}")))
}

fn json_f32(value: &serde_json::Value, name: &str) -> Result<f32> {
    value
        .as_f64()
        .ok_or_else(|| Error::Invalid(format!("invalid Anycubic {name}")))
        .and_then(|value| finite_f32(value, name))
}

fn json_f32_or(value: &serde_json::Value, name: &str, default: f32) -> Result<f32> {
    if value.is_null() {
        Ok(default)
    } else {
        json_f32(value, name)
    }
}

fn json_u16_or(value: &serde_json::Value, name: &str, default: u16) -> Result<u16> {
    if value.is_null() {
        return Ok(default);
    }
    value
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| Error::Invalid(format!("invalid Anycubic {name}")))
}

fn finite_f32(value: f64, name: &str) -> Result<f32> {
    let value = value as f32;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!("invalid Anycubic {name}")))
    }
}

pub fn encode_pw0_rle(pixels: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(pixels.len() / 16 + 2);
    let mut index = 0;
    while index < pixels.len() {
        let color = pixels[index] >> 4;
        let mut run = 1;
        while index + run < pixels.len()
            && pixels[index + run] >> 4 == color
            && run < MAX_UNIFORM_RUN
        {
            run += 1;
        }
        if matches!(color, 0 | 0x0F) {
            let encoded = ((color as u16) << 12) | run as u16;
            output.extend_from_slice(&encoded.to_be_bytes());
        } else {
            let mut remaining = run;
            while remaining > 0 {
                let chunk = remaining.min(MAX_GRAY_RUN);
                output.push((color << 4) | chunk as u8);
                remaining -= chunk;
            }
        }
        index += run;
    }
    output
}

pub fn decode_pw0_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(expected);
    let mut index = 0;
    while index < data.len() {
        let byte = data[index];
        index += 1;
        let color_code = byte >> 4;
        let (color, run) = if matches!(color_code, 0 | 0x0F) {
            let Some(length_byte) = data.get(index).copied() else {
                return Err(Error::Invalid("PW0 RLE is missing a length byte".into()));
            };
            index += 1;
            let run = ((byte & 0x0F) as usize) << 8 | length_byte as usize;
            (if color_code == 0 { 0 } else { 255 }, run)
        } else {
            ((color_code << 4) | color_code, (byte & 0x0F) as usize)
        };
        if run == 0 {
            return Err(Error::Invalid("PW0 RLE contains a zero-length run".into()));
        }
        if output
            .len()
            .checked_add(run)
            .is_none_or(|length| length > expected)
        {
            return Err(Error::Invalid(
                "PW0 RLE exceeds the layer dimensions".into(),
            ));
        }
        output.extend(std::iter::repeat_n(color, run));
    }
    if output.len() != expected {
        return Err(Error::Invalid(format!(
            "PW0 RLE produced {} pixels, expected {expected}",
            output.len()
        )));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Layer, LayerImage, LayerParams};
    use std::io::Read;
    use zip::ZipArchive;

    fn sample_job() -> PrintJob {
        let params = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.0,
            ..params
        };
        PrintJob {
            machine_name: "Anycubic Photon Mono 4 Ultra".into(),
            resolution: (4, 4),
            display_mm: (4.0, 4.0),
            machine_z_mm: 165.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![
                Layer {
                    image: LayerImage {
                        width: 4,
                        height: 4,
                        pixels: (0..16).collect::<Vec<u8>>().into(),
                    },
                    z_mm: 0.05,
                    params: bottom,
                },
                Layer {
                    image: LayerImage {
                        width: 4,
                        height: 4,
                        pixels: vec![255; 16].into(),
                    },
                    z_mm: 0.1,
                    params,
                },
            ],
        }
    }

    #[test]
    fn pw0_rle_round_trip_handles_colors_and_long_runs() {
        let mut pixels = vec![0; 5000];
        pixels.extend_from_slice(&[255; 20]);
        pixels.extend_from_slice(&[0x11; 16]);
        pixels.extend_from_slice(&[0x22; 16]);
        pixels.extend_from_slice(&[0x7F; 3]);
        let encoded = encode_pw0_rle(&pixels);
        let decoded = decode_pw0_rle(&encoded, pixels.len()).unwrap();
        let expected: Vec<u8> = pixels.iter().map(|pixel| (pixel >> 4) * 17).collect();
        assert_eq!(decoded, expected);
        assert!(encoded.windows(2).any(|window| window == [0x0F, 0xFF]));
    }

    #[test]
    fn pw0_rle_rejects_truncated_input() {
        assert!(decode_pw0_rle(&[0x01], 100).is_err());
        assert!(decode_pw0_rle(&[0x00, 0x01, 0x00], 1).is_err());
    }

    #[test]
    fn archive_contains_machine_settings_previews_and_layers() {
        let mut job = sample_job();
        job.anti_alias_level = 4;
        job.blur_level = 2;
        let bytes = write(&job, "pm4u").unwrap();
        assert_eq!(&bytes[..2], b"PK");
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let settings = read_json(&mut archive, SETTINGS_FILE);
        assert_eq!(settings["machine_type"]["res_x"], 4);
        assert_eq!(settings["machine_type"]["res_y"], 4);
        assert_eq!(settings["machine_type"]["print_zsize"], 165.0);
        assert_eq!(settings["machine_type"]["key_suffix"], "pm4u");
        let slice = &settings["machine_extern"]["user_resins"][0]["slicepara"];
        assert_eq!(slice["anti_count"], 4);
        assert_eq!(slice["blur_level"], 2);
        let layers = read_json(&mut archive, LAYERS_FILE);
        assert_eq!(layers["count"], 2);
        assert_eq!(layers["paras"][0]["exposure_time"], 30.0);
        assert_eq!(layers["paras"][1]["exposure_time"], 2.5);
        let layer = read_entry(&mut archive, "layer_images/layer_0.pw0Img");
        let expected: Vec<u8> = (0..16).map(|pixel| (pixel >> 4) * 17).collect();
        assert_eq!(decode_pw0_rle(&layer, 16).unwrap(), expected);
        assert!(read_entry(&mut archive, "preview_images/preview_0.png").starts_with(b"\x89PNG"));
    }

    #[test]
    fn binary_suffixes_use_the_binary_container() {
        let bytes = write(&sample_job(), "pm5").unwrap();
        assert!(bytes.starts_with(crate::anycubic_binary::MAGIC));
        assert_eq!(crate::anycubic_binary::file_version(&bytes).unwrap(), 517);
    }

    fn read_entry(archive: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    }

    fn read_json(archive: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> serde_json::Value {
        serde_json::from_slice(&read_entry(archive, name)).unwrap()
    }
}
