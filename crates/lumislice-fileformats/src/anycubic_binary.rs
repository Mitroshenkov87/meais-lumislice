//! Shared binary Anycubic Photon Workshop container, versions 1 and 515-518.

use crate::{anycubic, ctb};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};

pub const MAGIC: &[u8; 12] = b"ANYCUBIC\0\0\0\0";
pub const VERSION_1: u32 = 1;
pub const VERSION_515: u32 = 515;
pub const VERSION_516: u32 = 516;
pub const VERSION_517: u32 = 517;
pub const VERSION_518: u32 = 518;

pub const BINARY_FORMATS: &[&str] = &[
    "dl2p", "pm3m", "pwmb", "pm3r", "pm3", "pm3n", "pm4n", "pwma", "pm5", "m5sp", "pm5s", "pwms",
    "pwmx", "pmx2", "px6s", "pwmo", "pwx", "pw0", "dlp", "pws", "pmsq", "pwc",
];

const VERSIONS_ALL: &[u32] = &[
    VERSION_1,
    VERSION_515,
    VERSION_516,
    VERSION_517,
    VERSION_518,
];
const VERSIONS_1: &[u32] = &[VERSION_1];
const VERSIONS_TO_516: &[u32] = &[VERSION_1, VERSION_515, VERSION_516];
const VERSIONS_515_516: &[u32] = &[VERSION_515, VERSION_516];
const VERSIONS_TO_517: &[u32] = &[VERSION_515, VERSION_516, VERSION_517];
const VERSIONS_517: &[u32] = &[VERSION_517];
const VERSIONS_518: &[u32] = &[VERSION_518];

const TABLE_NAME_LEN: usize = 12;
const TABLE_BASE_LEN: usize = 16;
const LAYER_DEF_LEN: usize = 32;
const SUB_LAYER_DEF_LEN: usize = 44;
const SOFTWARE_LEN: usize = 164;
const PREVIEW_SIZE: (u32, u32) = (224, 168);
const PREVIEW2_SIZE: (u32, u32) = (320, 190);
const MAX_PWS_RUN: usize = 125;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FormatPolicy {
    pub suffix: &'static str,
    pub versions: &'static [u32],
    pub default_version: u32,
}

pub fn policy(suffix: &str) -> Option<FormatPolicy> {
    let (versions, default_version) = match suffix {
        "pws" | "pw0" | "pwx" => (VERSIONS_1, VERSION_1),
        "pwmx" | "pwmo" | "pwms" | "pmsq" | "dlp" => (VERSIONS_TO_516, VERSION_516),
        "pwma" | "pm3" | "pm3m" => (VERSIONS_515_516, VERSION_516),
        "pwmb" | "dl2p" | "pmx2" | "pm3r" => (VERSIONS_TO_517, VERSION_517),
        "pm3n" | "pm5" | "px6s" => (VERSIONS_517, VERSION_517),
        "pm5s" | "m5sp" => (VERSIONS_518, VERSION_518),
        "pm4n" | "pwc" => (VERSIONS_ALL, VERSION_1),
        _ => return None,
    };
    Some(FormatPolicy {
        suffix: match suffix {
            "dl2p" => "dl2p",
            "pm3m" => "pm3m",
            "pwmb" => "pwmb",
            "pm3r" => "pm3r",
            "pm3" => "pm3",
            "pm3n" => "pm3n",
            "pm4n" => "pm4n",
            "pwma" => "pwma",
            "pm5" => "pm5",
            "m5sp" => "m5sp",
            "pm5s" => "pm5s",
            "pwms" => "pwms",
            "pwmx" => "pwmx",
            "pmx2" => "pmx2",
            "px6s" => "px6s",
            "pwmo" => "pwmo",
            "pwx" => "pwx",
            "pw0" => "pw0",
            "dlp" => "dlp",
            "pmsq" => "pmsq",
            "pwc" => "pwc",
            _ => "pws",
        },
        versions,
        default_version,
    })
}

pub fn file_version(data: &[u8]) -> Result<u32> {
    if bytes_at(data, 0, MAGIC.len(), "Anycubic file mark")? != MAGIC {
        return Err(Error::Invalid("not an Anycubic binary container".into()));
    }
    u32_at(data, 12)
}

pub fn write(job: &PrintJob, suffix: &str) -> Result<Vec<u8>> {
    let policy = policy(suffix)
        .ok_or_else(|| Error::Invalid(format!("unsupported Anycubic binary suffix: {suffix}")))?;
    write_with_version(job, suffix, policy.default_version)
}

pub fn write_with_version(job: &PrintJob, suffix: &str, version: u32) -> Result<Vec<u8>> {
    let policy = policy(suffix)
        .ok_or_else(|| Error::Invalid(format!("unsupported Anycubic binary suffix: {suffix}")))?;
    if !policy.versions.contains(&version) {
        return Err(Error::UnsupportedVersion(version));
    }
    validate_job(job, version)?;

    let codec = if suffix == "pws" {
        Codec::Pws
    } else {
        Codec::Pw0
    };
    let mut encoded = Vec::with_capacity(job.layers.len());
    for layer in &job.layers {
        encoded.push(match codec {
            Codec::Pws => encode_pws(&layer.image.pixels.to_vec(), job.anti_alias_level),
            Codec::Pw0 => anycubic::encode_pw0_rle(&layer.image.pixels.to_vec()),
        });
    }

    let mark_len = file_mark_len(version);
    let header_len = header_len(version);
    let mut out = vec![0; mark_len];
    let header_address = out.len() as u32;
    write_header(&mut out, job, version, header_len)?;

    let preview_address = offset(&out)?;
    write_preview(&mut out, PREVIEW_SIZE, job, false)?;
    let color_address = if version >= VERSION_515 {
        let address = offset(&out)?;
        write_color_table(&mut out, job.anti_alias_level);
        address
    } else {
        0
    };

    let layer_definition_address = offset(&out)?;
    let layer_table_len = layer_table_len(job.layers.len())?;
    out.resize(
        out.len()
            .checked_add(layer_table_len)
            .ok_or_else(|| Error::Invalid("Anycubic layer table size overflow".into()))?,
        0,
    );

    let extra_address = if version >= VERSION_516 {
        let address = offset(&out)?;
        write_extra(&mut out, job);
        address
    } else {
        0
    };
    let machine_address = if version >= VERSION_516 {
        let address = offset(&out)?;
        write_machine(&mut out, job, suffix, version, policy.versions)?;
        address
    } else {
        0
    };
    let software_address = if version >= VERSION_517 {
        let address = offset(&out)?;
        write_software(&mut out);
        address
    } else {
        0
    };
    let model_address = if version >= VERSION_517 {
        let address = offset(&out)?;
        write_model(&mut out, job)?;
        address
    } else {
        0
    };
    let sub_layer_address = if version >= VERSION_518 {
        let address = offset(&out)?;
        let len = sub_layer_table_len(job.layers.len())?;
        out.resize(
            out.len()
                .checked_add(len)
                .ok_or_else(|| Error::Invalid("Anycubic sub-layer table size overflow".into()))?,
            0,
        );
        address
    } else {
        0
    };
    let preview2_address = if version >= VERSION_518 {
        let address = offset(&out)?;
        write_preview(&mut out, PREVIEW2_SIZE, job, true)?;
        address
    } else {
        0
    };
    let layer_image_address = offset(&out)?;

    let mut running = layer_image_address as usize;
    let mut records = Vec::with_capacity(job.layers.len());
    for (index, (layer, data)) in job.layers.iter().zip(&encoded).enumerate() {
        let data_len = u32::try_from(data.len())
            .map_err(|_| Error::Invalid(format!("Anycubic layer {index} is too large")))?;
        records.push(LayerRecord {
            data_address: u32::try_from(running)
                .map_err(|_| Error::Invalid("Anycubic layer address exceeds u32::MAX".into()))?,
            data_len,
            lift_height: layer.params.lift_height_mm + layer.params.lift_height_2_mm,
            lift_speed: layer.params.lift_speed_mm_min / 60.0,
            exposure: layer.params.exposure_s,
            height: layer.height_mm(
                index
                    .checked_sub(1)
                    .map_or(0.0, |previous| job.layers[previous].z_mm),
            ),
            nonzero: u32::try_from(layer.image.nonzero())
                .map_err(|_| Error::Invalid("Anycubic nonzero pixel count overflow".into()))?,
        });
        running = running
            .checked_add(data.len())
            .ok_or_else(|| Error::Invalid("Anycubic layer data size overflow".into()))?;
    }

    let layer_table = encode_layer_table(&records)?;
    out[layer_definition_address as usize..layer_definition_address as usize + layer_table.len()]
        .copy_from_slice(&layer_table);
    if version >= VERSION_518 {
        let table = encode_sub_layer_table(&records)?;
        out[sub_layer_address as usize..sub_layer_address as usize + table.len()]
            .copy_from_slice(&table);
    }
    for data in &encoded {
        out.extend_from_slice(data);
    }

    let mark = encode_file_mark(
        version,
        FileMark {
            version,
            header_address,
            software_address,
            preview_address,
            color_address,
            layer_definition_address,
            extra_address: if version == VERSION_515 {
                layer_image_address
            } else {
                extra_address
            },
            machine_address,
            layer_image_address,
            model_address,
            sub_layer_address,
            preview2_address,
        },
    );
    out[..mark_len].copy_from_slice(&mark);
    Ok(out)
}

pub fn read(data: &[u8], suffix: &str) -> Result<PrintJob> {
    policy(suffix)
        .ok_or_else(|| Error::Invalid(format!("unsupported Anycubic binary suffix: {suffix}")))?;
    let mark = parse_file_mark(data)?;
    read_parsed(data, suffix, mark)
}

pub fn read_auto(data: &[u8]) -> Result<(PrintJob, String)> {
    let mark = parse_file_mark(data)?;
    let suffix = infer_suffix(data, &mark)?;
    Ok((read_parsed(data, suffix, mark)?, suffix.to_owned()))
}

fn read_parsed(data: &[u8], suffix: &str, mark: FileMark) -> Result<PrintJob> {
    let header = parse_header(data, &mark)?;
    let expected_pixels = pixel_count(header.resolution, data.len())?;
    validate_preview(data, mark.preview_address, false)?;
    if mark.version >= VERSION_515 {
        parse_color_table(data, mark.color_address)?;
    }
    if mark.version >= VERSION_516 {
        parse_extra(data, mark.extra_address)?;
        parse_machine(data, mark.machine_address)?;
    }
    if mark.version >= VERSION_517 {
        if mark.software_address != 0 {
            bytes_at(
                data,
                mark.software_address as usize,
                SOFTWARE_LEN,
                "Anycubic software table",
            )?;
        }
        if mark.model_address != 0 {
            let base = validate_named_table(data, mark.model_address, "MODEL", None)?;
            let len = u32_at(data, base + 12)?;
            if !matches!(len, 0 | 32 | 48) {
                return Err(Error::Invalid("invalid Anycubic MODEL table length".into()));
            }
            bytes_at(data, base, 48, "Anycubic model table")?;
        }
    }
    if mark.version >= VERSION_518 {
        if mark.sub_layer_address != 0 {
            validate_sub_layers(data, mark.sub_layer_address)?;
        }
        if mark.preview2_address != 0 {
            validate_preview(data, mark.preview2_address, true)?;
        }
    }

    let records = parse_layer_table(data, mark.layer_definition_address)?;
    if records.is_empty() {
        return Err(Error::Invalid("Anycubic file has no layers".into()));
    }
    if mark.version >= VERSION_518 && mark.sub_layer_address != 0 {
        let count = u32_at(data, mark.sub_layer_address as usize + TABLE_BASE_LEN)? as usize;
        if count != records.len() {
            return Err(Error::Invalid(
                "Anycubic layer and sub-layer counts differ".into(),
            ));
        }
    }

    let extra = if mark.version >= VERSION_516 {
        parse_extra(data, mark.extra_address)?
    } else {
        Extra::default()
    };
    let machine = if mark.version >= VERSION_516 {
        Some(parse_machine(data, mark.machine_address)?)
    } else {
        None
    };
    let advanced = header.advanced_mode != 0;
    let normal = LayerParams {
        exposure_s: header.exposure,
        lift_height_mm: if advanced {
            extra.normal_height_1
        } else {
            header.lift_height
        },
        lift_speed_mm_min: if advanced {
            extra.normal_speed_1
        } else {
            header.lift_speed
        } * 60.0,
        retract_speed_mm_min: if advanced {
            extra.normal_retract_1
        } else {
            header.retract_speed
        } * 60.0,
        light_off_delay_s: header.wait_before_cure,
        rest_before_lift_s: 0.0,
        rest_after_lift_s: 0.0,
        lift_height_2_mm: if advanced { extra.normal_height_2 } else { 0.0 },
        lift_speed_2_mm_min: if advanced {
            extra.normal_speed_2 * 60.0
        } else {
            0.0
        },
        retract_height_2_mm: 0.0,
        retract_speed_2_mm_min: if advanced {
            extra.normal_retract_2
        } else {
            0.0
        } * 60.0,
        light_pwm: 255,
    };
    let first = records[0];
    let mut bottom = LayerParams {
        exposure_s: header.bottom_exposure,
        lift_height_mm: if mark.version >= VERSION_516 {
            if advanced {
                extra.bottom_height_1
            } else {
                normal.lift_height_mm
            }
        } else {
            first.lift_height
        },
        lift_speed_mm_min: if mark.version >= VERSION_516 {
            if advanced {
                extra.bottom_speed_1
            } else {
                normal.lift_speed_mm_min / 60.0
            }
        } else {
            first.lift_speed
        } * 60.0,
        retract_speed_mm_min: if advanced {
            extra.bottom_retract_1 * 60.0
        } else {
            normal.retract_speed_mm_min
        },
        lift_height_2_mm: if advanced { extra.bottom_height_2 } else { 0.0 },
        lift_speed_2_mm_min: if advanced {
            extra.bottom_speed_2 * 60.0
        } else {
            normal.lift_speed_2_mm_min
        },
        retract_speed_2_mm_min: if advanced {
            extra.bottom_retract_2 * 60.0
        } else {
            normal.retract_speed_2_mm_min
        },
        ..normal
    };
    if mark.version < VERSION_516 {
        bottom.lift_height_2_mm = 0.0;
        bottom.lift_speed_2_mm_min = 0.0;
        bottom.retract_speed_2_mm_min = 0.0;
    }

    let codec = if suffix == "pws" {
        Codec::Pws
    } else {
        Codec::Pw0
    };
    let mut layers = Vec::new();
    layers
        .try_reserve_exact(records.len())
        .map_err(|_| Error::Invalid("Anycubic layer allocation failed".into()))?;
    let mut z = 0.0f64;
    for (index, record) in records.iter().enumerate() {
        if !record.height.is_finite() || record.height < 0.0 {
            return Err(Error::Invalid(format!(
                "Anycubic layer {index} has invalid height"
            )));
        }
        z += f64::from(record.height);
        if !z.is_finite() || z > f64::from(f32::MAX) {
            return Err(Error::Invalid("Anycubic layer Z overflow".into()));
        }
        let encoded = bytes_at(
            data,
            record.data_address as usize,
            record.data_len as usize,
            "Anycubic layer image",
        )?;
        let pixels = match codec {
            Codec::Pws => decode_pws(encoded, expected_pixels, header.anti_aliasing)?,
            Codec::Pw0 => anycubic::decode_pw0_rle(encoded, expected_pixels)?,
        };
        let stage_2 = if index < header.bottom_layers as usize {
            bottom.lift_height_2_mm
        } else {
            normal.lift_height_2_mm
        };
        let lift_height = record.lift_height - stage_2;
        if !lift_height.is_finite() || lift_height < 0.0 {
            return Err(Error::Invalid(format!(
                "Anycubic layer {index} has invalid lift height"
            )));
        }
        layers.push(Layer {
            image: LayerImage {
                width: header.resolution.0,
                height: header.resolution.1,
                pixels: pixels.into(),
            },
            z_mm: z as f32,
            params: LayerParams {
                exposure_s: record.exposure,
                lift_height_mm: lift_height,
                lift_speed_mm_min: record.lift_speed * 60.0,
                ..if index < header.bottom_layers as usize {
                    bottom
                } else {
                    normal
                }
            },
        });
    }

    let geometry = machine
        .as_ref()
        .map(|machine| (machine.display, machine.z))
        .unwrap_or_else(|| legacy_geometry(suffix, header.resolution, header.pixel_size_um));
    Ok(PrintJob {
        machine_name: machine.map_or_else(
            || format!("Imported Anycubic .{suffix}"),
            |machine| machine.name,
        ),
        resolution: header.resolution,
        display_mm: geometry.0,
        machine_z_mm: geometry.1,
        layer_height_mm: header.layer_height,
        bottom_layers: header.bottom_layers,
        bottom,
        normal,
        transition_layers: header.transition_layers,
        anti_alias_level: header.anti_aliasing,
        blur_level: u32::from(header.blur_level),
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    })
}

#[derive(Clone, Copy)]
enum Codec {
    Pws,
    Pw0,
}

#[derive(Clone, Copy, Default)]
struct FileMark {
    version: u32,
    header_address: u32,
    software_address: u32,
    preview_address: u32,
    color_address: u32,
    layer_definition_address: u32,
    extra_address: u32,
    machine_address: u32,
    layer_image_address: u32,
    model_address: u32,
    sub_layer_address: u32,
    preview2_address: u32,
}

#[derive(Clone, Copy)]
struct Header {
    pixel_size_um: f32,
    layer_height: f32,
    exposure: f32,
    wait_before_cure: f32,
    bottom_exposure: f32,
    bottom_layers: u32,
    lift_height: f32,
    lift_speed: f32,
    retract_speed: f32,
    anti_aliasing: u32,
    resolution: (u32, u32),
    transition_layers: u32,
    advanced_mode: u32,
    blur_level: u16,
}

#[derive(Clone, Copy, Default)]
struct Extra {
    bottom_height_1: f32,
    bottom_speed_1: f32,
    bottom_retract_2: f32,
    bottom_height_2: f32,
    bottom_speed_2: f32,
    bottom_retract_1: f32,
    normal_height_1: f32,
    normal_speed_1: f32,
    normal_retract_2: f32,
    normal_height_2: f32,
    normal_speed_2: f32,
    normal_retract_1: f32,
}

struct Machine {
    name: String,
    display: (f32, f32),
    z: f32,
}

#[derive(Clone, Copy)]
struct LayerRecord {
    data_address: u32,
    data_len: u32,
    lift_height: f32,
    lift_speed: f32,
    exposure: f32,
    height: f32,
    nonzero: u32,
}

fn validate_job(job: &PrintJob, version: u32) -> Result<()> {
    if job.layers.is_empty() {
        return Err(Error::Invalid(
            "Anycubic output requires at least one layer".into(),
        ));
    }
    let count = job
        .resolution
        .0
        .checked_mul(job.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid Anycubic resolution".into()))?;
    if version >= VERSION_518
        && (job.resolution.0 > u32::from(u16::MAX) || job.resolution.1 > u32::from(u16::MAX))
    {
        return Err(Error::Invalid(
            "Anycubic v518 machine resolution exceeds 16-bit fields".into(),
        ));
    }
    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(Error::Invalid(
            "Anycubic anti-alias level is outside 1..=16".into(),
        ));
    }
    if job.blur_level > u32::from(u16::MAX) {
        return Err(Error::Invalid(
            "Anycubic blur level exceeds u16::MAX".into(),
        ));
    }
    if !job.display_mm.0.is_finite()
        || !job.display_mm.1.is_finite()
        || job.display_mm.0 <= 0.0
        || job.display_mm.1 <= 0.0
        || !job.machine_z_mm.is_finite()
        || job.machine_z_mm < 0.0
        || !job.layer_height_mm.is_finite()
        || job.layer_height_mm <= 0.0
    {
        return Err(Error::Invalid("invalid Anycubic machine geometry".into()));
    }
    if !job.resin_density_g_ml.is_finite()
        || job.resin_density_g_ml <= 0.0
        || !job.resin_cost_per_kg.is_finite()
        || job.resin_cost_per_kg < 0.0
    {
        return Err(Error::Invalid(
            "Anycubic resin density must be positive and cost non-negative".into(),
        ));
    }
    for params in [job.normal, job.bottom] {
        if !params.exposure_s.is_finite()
            || params.exposure_s < 0.0
            || !params.lift_height_mm.is_finite()
            || params.lift_height_mm < 0.0
            || !params.lift_speed_mm_min.is_finite()
            || params.lift_speed_mm_min < 0.0
            || !params.retract_speed_mm_min.is_finite()
            || params.retract_speed_mm_min < 0.0
            || !params.light_off_delay_s.is_finite()
            || params.light_off_delay_s < 0.0
            || !params.lift_height_2_mm.is_finite()
            || params.lift_height_2_mm < 0.0
            || !params.lift_speed_2_mm_min.is_finite()
            || params.lift_speed_2_mm_min < 0.0
            || !params.retract_speed_2_mm_min.is_finite()
            || params.retract_speed_2_mm_min < 0.0
        {
            return Err(Error::Invalid("invalid Anycubic print parameters".into()));
        }
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != job.resolution.0 || layer.image.height != job.resolution.1 {
            return Err(Error::Invalid(format!(
                "Anycubic layer {index} dimensions do not match the job resolution"
            )));
        }
        if layer.image.pixels.len() != count
            || !layer.z_mm.is_finite()
            || layer.z_mm < 0.0
            || !layer.params.exposure_s.is_finite()
            || layer.params.exposure_s < 0.0
            || !layer.params.lift_height_mm.is_finite()
            || !layer.params.lift_height_2_mm.is_finite()
            || layer.params.lift_height_mm + layer.params.lift_height_2_mm < 0.0
            || !layer.params.lift_speed_mm_min.is_finite()
            || layer.params.lift_speed_mm_min < 0.0
        {
            return Err(Error::Invalid(format!("invalid Anycubic layer {index}")));
        }
        let previous = index
            .checked_sub(1)
            .map_or(0.0, |previous| job.layers[previous].z_mm);
        if !layer.height_mm(previous).is_finite() || layer.z_mm < previous {
            return Err(Error::Invalid(format!(
                "Anycubic layer {index} has invalid relative height"
            )));
        }
    }
    u32::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("Anycubic layer count exceeds u32::MAX".into()))?;
    Ok(())
}

fn file_mark_len(version: u32) -> usize {
    match version {
        VERSION_1 | VERSION_515 => 48,
        VERSION_516 => 52,
        VERSION_517 => 56,
        VERSION_518 => 64,
        _ => 0,
    }
}

fn header_len(version: u32) -> u32 {
    match version {
        VERSION_518 => 96,
        VERSION_517 => 92,
        VERSION_516 => 84,
        _ => 80,
    }
}

fn table_count(version: u32) -> u32 {
    match version {
        VERSION_1 => 4,
        VERSION_515 => 5,
        VERSION_516 => 8,
        VERSION_517 => 9,
        VERSION_518 => 11,
        _ => 0,
    }
}

fn encode_file_mark(version: u32, mark: FileMark) -> Vec<u8> {
    let mut out = Vec::with_capacity(file_mark_len(version));
    out.extend_from_slice(MAGIC);
    push_u32(&mut out, version);
    push_u32(&mut out, table_count(version));
    push_u32(&mut out, mark.header_address);
    push_u32(&mut out, mark.software_address);
    push_u32(&mut out, mark.preview_address);
    push_u32(&mut out, mark.color_address);
    push_u32(&mut out, mark.layer_definition_address);
    push_u32(&mut out, mark.extra_address);
    if version >= VERSION_516 {
        push_u32(&mut out, mark.machine_address);
    }
    push_u32(&mut out, mark.layer_image_address);
    if version >= VERSION_517 {
        push_u32(&mut out, mark.model_address);
    }
    if version >= VERSION_518 {
        push_u32(&mut out, mark.sub_layer_address);
        push_u32(&mut out, mark.preview2_address);
    }
    out
}

fn parse_file_mark(data: &[u8]) -> Result<FileMark> {
    if bytes_at(data, 0, MAGIC.len(), "Anycubic file mark")? != MAGIC {
        return Err(Error::Invalid("not an Anycubic binary container".into()));
    }
    let version = u32_at(data, 12)?;
    let mark_len = file_mark_len(version);
    if mark_len == 0 {
        return Err(Error::UnsupportedVersion(version));
    }
    bytes_at(data, 0, mark_len, "Anycubic file mark")?;
    let count = u32_at(data, 16)?;
    if count != table_count(version) {
        return Err(Error::Invalid("invalid Anycubic table count".into()));
    }
    let mut mark = FileMark {
        version,
        header_address: u32_at(data, 20)?,
        software_address: u32_at(data, 24)?,
        preview_address: u32_at(data, 28)?,
        color_address: u32_at(data, 32)?,
        layer_definition_address: u32_at(data, 36)?,
        extra_address: u32_at(data, 40)?,
        ..FileMark::default()
    };
    let mut cursor = 44;
    if version >= VERSION_516 {
        mark.machine_address = u32_at(data, cursor)?;
        cursor += 4;
    }
    mark.layer_image_address = u32_at(data, cursor)?;
    cursor += 4;
    if version >= VERSION_517 {
        mark.model_address = u32_at(data, cursor)?;
        cursor += 4;
    }
    if version >= VERSION_518 {
        mark.sub_layer_address = u32_at(data, cursor)?;
        mark.preview2_address = u32_at(data, cursor + 4)?;
    }
    Ok(mark)
}

fn write_header(out: &mut Vec<u8>, job: &PrintJob, version: u32, derived_len: u32) -> Result<()> {
    push_table_name(out, "HEADER");
    push_u32(out, derived_len);
    let pixel_x = job.display_mm.0 * 1000.0 / job.resolution.0 as f32;
    let pixel_y = job.display_mm.1 * 1000.0 / job.resolution.1 as f32;
    push_f32(out, pixel_x.max(pixel_y));
    push_f32(out, job.layer_height_mm);
    push_f32(out, job.normal.exposure_s);
    push_f32(out, job.normal.light_off_delay_s);
    push_f32(out, job.bottom.exposure_s);
    push_f32(out, job.bottom_layers as f32);
    push_f32(out, job.normal.lift_height_mm + job.normal.lift_height_2_mm);
    push_f32(out, job.normal.lift_speed_mm_min / 60.0);
    push_f32(out, job.normal.retract_speed_mm_min / 60.0);
    let (volume, weight, cost) = ctb::resin_estimates(job);
    push_f32(out, volume);
    push_u32(out, job.anti_alias_level);
    push_u32(out, job.resolution.0);
    push_u32(out, job.resolution.1);
    push_f32(out, weight);
    push_f32(out, cost);
    out.extend_from_slice(b"$\0\0\0");
    push_u32(out, 1);
    push_u32(out, ctb::estimated_print_time(job));
    push_u32(out, job.transition_layers);
    push_u32(out, 0);
    if version >= VERSION_516 {
        let advanced = job.normal.lift_height_2_mm != 0.0
            || job.bottom.lift_height_2_mm != 0.0
            || job.normal.retract_speed_2_mm_min != 0.0
            || job.bottom.retract_speed_2_mm_min != 0.0;
        push_u32(out, u32::from(advanced));
    }
    if version >= VERSION_517 {
        push_u16(out, 0);
        push_u16(out, job.blur_level as u16);
        push_u32(out, 0);
    }
    if version >= VERSION_518 {
        push_u32(out, 0);
    }
    Ok(())
}

fn parse_header(data: &[u8], mark: &FileMark) -> Result<Header> {
    let expected_len = header_len(mark.version);
    let base = validate_named_table(data, mark.header_address, "HEADER", Some(expected_len))?;
    let pixel_size_um = f32_at(data, base + 16)?;
    let layer_height = f32_at(data, base + 20)?;
    let exposure = f32_at(data, base + 24)?;
    let wait_before_cure = f32_at(data, base + 28)?;
    let bottom_exposure = f32_at(data, base + 32)?;
    let bottom_layers = float_count(f32_at(data, base + 36)?, "bottom layer count")?;
    let lift_height = f32_at(data, base + 40)?;
    let lift_speed = f32_at(data, base + 44)?;
    let retract_speed = f32_at(data, base + 48)?;
    let anti_aliasing = u32_at(data, base + 56)?;
    let resolution = (u32_at(data, base + 60)?, u32_at(data, base + 64)?);
    if !(1..=16).contains(&anti_aliasing)
        || layer_height <= 0.0
        || exposure < 0.0
        || bottom_exposure < 0.0
        || lift_height < 0.0
        || lift_speed < 0.0
        || retract_speed < 0.0
    {
        return Err(Error::Invalid("invalid Anycubic header values".into()));
    }
    Ok(Header {
        pixel_size_um,
        layer_height,
        exposure,
        wait_before_cure,
        bottom_exposure,
        bottom_layers,
        lift_height,
        lift_speed,
        retract_speed,
        anti_aliasing,
        resolution,
        transition_layers: u32_at(data, base + 88)?,
        advanced_mode: if mark.version >= VERSION_516 {
            u32_at(data, base + 96)?
        } else {
            0
        },
        blur_level: if mark.version >= VERSION_517 {
            u16_at(data, base + 102)?
        } else {
            0
        },
    })
}

fn write_preview(out: &mut Vec<u8>, size: (u32, u32), job: &PrintJob, second: bool) -> Result<()> {
    let pixels = ctb::project_preview(&job.layers, job.resolution, size);
    let data_len = pixels
        .len()
        .checked_mul(2)
        .and_then(|len| u32::try_from(len).ok())
        .ok_or_else(|| Error::Invalid("Anycubic preview size overflow".into()))?;
    push_table_name(out, if second { "PREVIEW2" } else { "PREVIEW" });
    push_u32(out, (TABLE_BASE_LEN + 12) as u32 + data_len);
    push_u32(out, size.0);
    if second {
        push_u16(out, 4293);
        push_u16(out, 0);
    } else {
        out.extend_from_slice(b"x\0\0\0");
    }
    push_u32(out, size.1);
    for pixel in pixels {
        push_u16(out, pixel);
    }
    Ok(())
}

fn validate_preview(data: &[u8], address: u32, second: bool) -> Result<()> {
    if address == 0 {
        return Ok(());
    }
    let base = validate_named_table(
        data,
        address,
        if second { "PREVIEW2" } else { "PREVIEW" },
        None,
    )?;
    let width = u32_at(data, base + 16)?;
    let height = u32_at(data, base + 24)?;
    if !second {
        let mark = bytes_at(data, base + 20, 4, "Anycubic preview mark")?;
        if !matches!(mark[0], b'x' | b'*') || mark[1..].iter().any(|byte| *byte != 0) {
            return Err(Error::Invalid("invalid Anycubic preview mark".into()));
        }
    }
    let data_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|count| count.checked_mul(2))
        .filter(|len| *len > 0)
        .ok_or_else(|| Error::Invalid("invalid Anycubic preview dimensions".into()))?;
    let expected_table_len = TABLE_BASE_LEN
        .checked_add(12)
        .and_then(|len| len.checked_add(data_len))
        .ok_or_else(|| Error::Invalid("Anycubic preview table overflow".into()))?;
    let stored_len = u32_at(data, base + 12)? as usize;
    let without_base = 12usize
        .checked_add(data_len)
        .ok_or_else(|| Error::Invalid("Anycubic preview table overflow".into()))?;
    if stored_len != expected_table_len && stored_len != without_base {
        return Err(Error::Invalid(
            "invalid Anycubic preview table length".into(),
        ));
    }
    bytes_at(data, base + 28, data_len, "Anycubic preview pixels")?;
    Ok(())
}

fn write_color_table(out: &mut Vec<u8>, anti_aliasing: u32) {
    push_u32(out, 0);
    push_u32(out, 16);
    for index in 1..=16 {
        out.push(((index * 255 / anti_aliasing).min(255)) as u8);
    }
    push_u32(out, 0);
}

fn parse_color_table(data: &[u8], address: u32) -> Result<()> {
    if address == 0 {
        return Err(Error::Invalid("Anycubic color table is missing".into()));
    }
    let base = address as usize;
    let count = u32_at(data, base + 4)? as usize;
    if count == 0 || count > 4096 {
        return Err(Error::Invalid("invalid Anycubic color table length".into()));
    }
    bytes_at(
        data,
        base,
        count
            .checked_add(12)
            .ok_or_else(|| Error::Invalid("Anycubic color table overflow".into()))?,
        "Anycubic color table",
    )?;
    Ok(())
}

fn write_extra(out: &mut Vec<u8>, job: &PrintJob) {
    push_table_name(out, "EXTRA");
    push_u32(out, 24);
    push_u32(out, 2);
    push_f32(out, job.bottom.lift_height_mm);
    push_f32(out, job.bottom.lift_speed_mm_min / 60.0);
    push_f32(out, job.bottom.retract_speed_2_mm_min / 60.0);
    push_f32(out, job.bottom.lift_height_2_mm);
    push_f32(out, job.bottom.lift_speed_2_mm_min / 60.0);
    push_f32(out, job.bottom.retract_speed_mm_min / 60.0);
    push_u32(out, 2);
    push_f32(out, job.normal.lift_height_mm);
    push_f32(out, job.normal.lift_speed_mm_min / 60.0);
    push_f32(out, job.normal.retract_speed_2_mm_min / 60.0);
    push_f32(out, job.normal.lift_height_2_mm);
    push_f32(out, job.normal.lift_speed_2_mm_min / 60.0);
    push_f32(out, job.normal.retract_speed_mm_min / 60.0);
}

fn parse_extra(data: &[u8], address: u32) -> Result<Extra> {
    let base = address as usize;
    let name = bytes_at(data, base, TABLE_NAME_LEN, "Anycubic extra table")?;
    let base = if name.iter().all(|byte| *byte == 0) {
        if u32_at(data, base + 12)? != 24 {
            return Err(Error::Invalid("invalid Anycubic EXTRA table length".into()));
        }
        bytes_at(data, base, TABLE_BASE_LEN + 56, "Anycubic extra table")?;
        base
    } else {
        validate_named_table(data, address, "EXTRA", Some(24))?
    };
    Ok(Extra {
        bottom_height_1: f32_at(data, base + 20)?,
        bottom_speed_1: f32_at(data, base + 24)?,
        bottom_retract_2: f32_at(data, base + 28)?,
        bottom_height_2: f32_at(data, base + 32)?,
        bottom_speed_2: f32_at(data, base + 36)?,
        bottom_retract_1: f32_at(data, base + 40)?,
        normal_height_1: f32_at(data, base + 48)?,
        normal_speed_1: f32_at(data, base + 52)?,
        normal_retract_2: f32_at(data, base + 56)?,
        normal_height_2: f32_at(data, base + 60)?,
        normal_speed_2: f32_at(data, base + 64)?,
        normal_retract_1: f32_at(data, base + 68)?,
    })
}

fn write_machine(
    out: &mut Vec<u8>,
    job: &PrintJob,
    suffix: &str,
    version: u32,
    versions: &[u32],
) -> Result<()> {
    push_table_name(out, "MACHINE");
    push_u32(out, if version >= VERSION_518 { 224 } else { 156 });
    push_fixed_string(out, &job.machine_name, 96)?;
    push_fixed_string(out, if suffix == "pws" { "pwsImg" } else { "pw0Img" }, 16)?;
    push_u32(out, 16);
    push_u32(
        out,
        match version {
            VERSION_518 => 15,
            VERSION_517 => 7,
            _ => 1,
        },
    );
    push_f32(out, job.display_mm.0);
    push_f32(out, job.display_mm.1);
    push_f32(out, job.machine_z_mm);
    push_u32(out, *versions.last().unwrap_or(&version));
    push_u32(out, 6_506_241);
    if version >= VERSION_518 {
        push_f32(out, job.display_mm.0 * 1000.0 / job.resolution.0 as f32);
        push_f32(out, job.display_mm.1 * 1000.0 / job.resolution.1 as f32);
        for _ in 0..8 {
            push_u32(out, 0);
        }
        push_u32(out, 1);
        push_u32(out, 0);
        push_u16(out, job.resolution.0 as u16);
        push_u16(out, job.resolution.1 as u16);
        for _ in 0..4 {
            push_u32(out, 0);
        }
    }
    Ok(())
}

fn parse_machine(data: &[u8], address: u32) -> Result<Machine> {
    let base = validate_named_table(data, address, "MACHINE", None)?;
    let table_len = u32_at(data, base + 12)? as usize;
    if !matches!(table_len, 156 | 224) {
        return Err(Error::Invalid(
            "unsupported Anycubic machine table length".into(),
        ));
    }
    bytes_at(data, base, table_len, "Anycubic machine table")?;
    let name = fixed_string(data, base + 16, 96, "Anycubic machine name")?;
    let display = (f32_at(data, base + 136)?, f32_at(data, base + 140)?);
    let z = f32_at(data, base + 144)?;
    if display.0 <= 0.0 || display.1 <= 0.0 || z < 0.0 {
        return Err(Error::Invalid("invalid Anycubic machine geometry".into()));
    }
    Ok(Machine { name, display, z })
}

fn write_software(out: &mut Vec<u8>) {
    push_fixed_string(out, "Lumislice", 32).unwrap();
    push_u32(out, SOFTWARE_LEN as u32);
    push_fixed_string(out, env!("CARGO_PKG_VERSION"), 32).unwrap();
    push_fixed_string(out, std::env::consts::OS, 64).unwrap();
    push_fixed_string(out, "3.3-CoreProfile", 32).unwrap();
}

fn write_model(out: &mut Vec<u8>, job: &PrintJob) -> Result<()> {
    push_table_name(out, "MODEL");
    push_u32(out, 48);
    let mut min_x = job.resolution.0;
    let mut min_y = job.resolution.1;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut any = false;
    let width = job.resolution.0 as usize;
    for layer in &job.layers {
        for (index, &pixel) in layer.image.pixels.to_vec().iter().enumerate() {
            if pixel == 0 {
                continue;
            }
            let x = (index % width) as u32;
            let y = (index / width) as u32;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + 1);
            max_y = max_y.max(y + 1);
            any = true;
        }
    }
    let pixel_x = job.display_mm.0 / job.resolution.0 as f32;
    let pixel_y = job.display_mm.1 / job.resolution.1 as f32;
    let (x0, y0, x1, y1) = if any {
        (
            min_x as f32 * pixel_x - job.display_mm.0 / 2.0,
            min_y as f32 * pixel_y - job.display_mm.1 / 2.0,
            max_x as f32 * pixel_x - job.display_mm.0 / 2.0,
            max_y as f32 * pixel_y - job.display_mm.1 / 2.0,
        )
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };
    push_f32(out, x0);
    push_f32(out, y0);
    push_f32(out, 0.0);
    push_f32(out, x1);
    push_f32(out, y1);
    push_f32(out, job.layers.last().map_or(0.0, |layer| layer.z_mm));
    push_u32(out, u32::from(job.support_volume_ml > 0.0));
    push_f32(out, 0.0);
    Ok(())
}

fn layer_table_len(count: usize) -> Result<usize> {
    count
        .checked_mul(LAYER_DEF_LEN)
        .and_then(|len| len.checked_add(TABLE_BASE_LEN + 4))
        .ok_or_else(|| Error::Invalid("Anycubic layer table size overflow".into()))
}

fn sub_layer_table_len(count: usize) -> Result<usize> {
    count
        .checked_mul(SUB_LAYER_DEF_LEN)
        .and_then(|len| len.checked_add(TABLE_BASE_LEN + 8))
        .ok_or_else(|| Error::Invalid("Anycubic sub-layer table size overflow".into()))
}

fn encode_layer_table(records: &[LayerRecord]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(layer_table_len(records.len())?);
    push_table_name(&mut out, "LAYERDEF");
    push_u32(&mut out, 4 + records.len() as u32 * LAYER_DEF_LEN as u32);
    push_u32(&mut out, records.len() as u32);
    for record in records {
        push_u32(&mut out, record.data_address);
        push_u32(&mut out, record.data_len);
        push_f32(&mut out, record.lift_height);
        push_f32(&mut out, record.lift_speed);
        push_f32(&mut out, record.exposure);
        push_f32(&mut out, record.height);
        push_u32(&mut out, record.nonzero);
        push_u32(&mut out, 0);
    }
    Ok(out)
}

fn encode_sub_layer_table(records: &[LayerRecord]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(sub_layer_table_len(records.len())?);
    push_table_name(&mut out, "SUBIMGS");
    push_u32(
        &mut out,
        (TABLE_BASE_LEN + 8 + records.len() * SUB_LAYER_DEF_LEN) as u32,
    );
    push_u32(&mut out, records.len() as u32);
    push_u32(&mut out, 1);
    for record in records {
        push_u32(&mut out, record.data_address);
        push_u32(&mut out, record.data_len);
        push_u32(&mut out, record.nonzero);
        for _ in 0..8 {
            push_u32(&mut out, 0);
        }
    }
    Ok(out)
}

fn parse_layer_table(data: &[u8], address: u32) -> Result<Vec<LayerRecord>> {
    let base = validate_named_table(data, address, "LAYERDEF", None)?;
    let count = u32_at(data, base + 16)? as usize;
    let table_len = layer_table_len(count)?;
    if u32_at(data, base + 12)? as usize != table_len - TABLE_BASE_LEN {
        return Err(Error::Invalid("invalid Anycubic layer table length".into()));
    }
    bytes_at(data, base, table_len, "Anycubic layer table")?;
    let mut records = Vec::new();
    records
        .try_reserve_exact(count)
        .map_err(|_| Error::Invalid("Anycubic layer table allocation failed".into()))?;
    for index in 0..count {
        let record = base + TABLE_BASE_LEN + 4 + index * LAYER_DEF_LEN;
        let lift_speed = f32_at(data, record + 12)?;
        let exposure = f32_at(data, record + 16)?;
        if lift_speed < 0.0 || exposure < 0.0 {
            return Err(Error::Invalid(format!(
                "invalid Anycubic layer {index} parameters"
            )));
        }
        records.push(LayerRecord {
            data_address: u32_at(data, record)?,
            data_len: u32_at(data, record + 4)?,
            lift_height: f32_at(data, record + 8)?,
            lift_speed,
            exposure,
            height: f32_at(data, record + 20)?,
            nonzero: u32_at(data, record + 24)?,
        });
    }
    Ok(records)
}

fn validate_sub_layers(data: &[u8], address: u32) -> Result<()> {
    let base = validate_named_table(data, address, "SUBIMGS", None)?;
    let count = u32_at(data, base + 16)? as usize;
    let table_len = sub_layer_table_len(count)?;
    if u32_at(data, base + 12)? as usize != table_len {
        return Err(Error::Invalid(
            "invalid Anycubic sub-layer table length".into(),
        ));
    }
    bytes_at(data, base, table_len, "Anycubic sub-layer table")?;
    Ok(())
}

fn infer_suffix<'a>(data: &[u8], mark: &FileMark) -> Result<&'a str> {
    let resolution = (
        u32_at(data, mark.header_address as usize + 60)?,
        u32_at(data, mark.header_address as usize + 64)?,
    );
    if mark.version >= VERSION_516 && mark.machine_address != 0 {
        let base = mark.machine_address as usize;
        let name = fixed_string(data, base + 16, 96, "Anycubic machine name")?;
        let codec = fixed_string(data, base + 112, 16, "Anycubic layer codec")?;
        if codec.eq_ignore_ascii_case("pwsImg") {
            return Ok("pws");
        }
        let normalized = name.to_ascii_lowercase().replace(['_', '-'], " ");
        let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
        let inferred = if normalized.contains("m5s pro") {
            Some("m5sp")
        } else if normalized.contains("m5s") {
            Some("pm5s")
        } else if normalized.contains("mono m5") {
            Some("pm5")
        } else if normalized.contains("mono 4k") {
            Some("pwma")
        } else if normalized.contains("mono 4") {
            Some("pm4n")
        } else if normalized.contains("mono 2") {
            Some("pm3n")
        } else if normalized.contains("mono se") {
            Some("pwms")
        } else if normalized.contains("x 6ks") {
            Some("px6s")
        } else if normalized.contains("x 6k") || normalized.contains("m3 plus") {
            Some("pwmb")
        } else if normalized.contains("mono x2") {
            Some("pmx2")
        } else if normalized.contains("mono x") {
            Some("pwmx")
        } else if normalized.contains("mono sq") || normalized.contains("photon sq") {
            Some("pmsq")
        } else if normalized.contains("m3 max") {
            Some("pm3m")
        } else if normalized.contains("m3 premium") {
            Some("pm3r")
        } else if normalized.contains("m3") {
            Some("pm3")
        } else if normalized.contains("d2") {
            Some("dl2p")
        } else if normalized.contains("ultra") {
            Some("dlp")
        } else if normalized.contains("zero") {
            Some("pw0")
        } else if normalized.contains("mono") {
            Some("pwmo")
        } else if normalized.contains("photon x") {
            Some("pwx")
        } else if normalized.contains("photon s") {
            Some("pws")
        } else if normalized.contains("custom") {
            Some("pwc")
        } else {
            None
        };
        if let Some(suffix) = inferred {
            return Ok(suffix);
        }
    }
    let suffix = match resolution {
        (1440, 2560) => "pws",
        (480, 854) => "pw0",
        (2560, 1600) => "pwx",
        (1280, 720) => "dlp",
        (2560, 1440) => "dl2p",
        (1620, 2560) => "pwmo",
        (3840, 2400) => {
            if mark.version == VERSION_515 {
                "pwma"
            } else {
                "pwmx"
            }
        }
        (5760, 3600) => "pwmb",
        (4096, 2560) => {
            if mark.version >= VERSION_517 {
                "pmx2"
            } else {
                "pm3"
            }
        }
        (6480, 3600) => "pm3m",
        (7680, 4320) => "pm3r",
        (9024, 5120) => "pm4n",
        (11520, 5120) => "pm5",
        (13312, 5120) => "m5sp",
        (2400, 2560) => "pmsq",
        _ => {
            return Err(Error::Invalid(
                "cannot infer Anycubic suffix; use the suffix-aware reader".into(),
            ))
        }
    };
    Ok(suffix)
}

fn legacy_geometry(suffix: &str, resolution: (u32, u32), pixel_size_um: f32) -> ((f32, f32), f32) {
    let known = match suffix {
        "pws" => Some(((68.04, 120.96), 165.0)),
        "pw0" => Some(((55.44, 98.64), 150.0)),
        "pwx" => Some(((192.0, 120.0), 245.0)),
        "dlp" => Some(((102.4, 57.6), 165.0)),
        "dl2p" => Some(((130.56, 73.44), 165.0)),
        "pwmx" => Some(((192.0, 120.0), 245.0)),
        "pwmo" => Some(((82.62, 130.56), 165.0)),
        "pm4n" => Some(((153.408, 87.04), 165.0)),
        "pwms" => Some(((82.62, 130.56), 160.0)),
        "pwma" => Some(((134.4, 84.0), 165.0)),
        "pmsq" => Some(((120.0, 128.0), 200.0)),
        "pm3" => Some(((163.92, 102.4), 180.0)),
        "pm3m" => Some(((298.08, 165.6), 300.0)),
        "pm3r" => Some(((218.88, 123.12), 250.0)),
        "pwmb" => Some(((198.144, 123.84), 245.0)),
        _ => None,
    };
    known.unwrap_or((
        (
            resolution.0 as f32 * pixel_size_um / 1000.0,
            resolution.1 as f32 * pixel_size_um / 1000.0,
        ),
        0.0,
    ))
}

pub fn encode_pws(pixels: &[u8], anti_aliasing: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / 4 + anti_aliasing as usize);
    for level in 1..=anti_aliasing {
        let threshold = (255 * level / (anti_aliasing + 1) + 1) as u8;
        let mut index = 0;
        while index < pixels.len() {
            let on = pixels[index] >= threshold;
            let mut run = 1;
            while index + run < pixels.len() && (pixels[index + run] >= threshold) == on {
                run += 1;
            }
            let mut remaining = run;
            while remaining > 0 {
                let chunk = remaining.min(MAX_PWS_RUN);
                out.push((if on { 0x80 } else { 0 }) | chunk as u8);
                remaining -= chunk;
            }
            index += run;
        }
    }
    out
}

pub fn decode_pws(data: &[u8], expected: usize, anti_aliasing: u32) -> Result<Vec<u8>> {
    if expected == 0 || !(1..=16).contains(&anti_aliasing) {
        return Err(Error::Invalid(
            "invalid PWS image dimensions or AA level".into(),
        ));
    }
    let mut counts = Vec::new();
    counts
        .try_reserve_exact(expected)
        .map_err(|_| Error::Invalid("PWS image allocation failed".into()))?;
    counts.resize(expected, 0u8);
    let mut cursor = 0;
    for _ in 0..anti_aliasing {
        let mut pixel = 0usize;
        while pixel < expected {
            let encoded = data.get(cursor).copied().ok_or_else(|| {
                Error::Invalid("PWS RLE is truncated before the image is complete".into())
            })?;
            cursor += 1;
            let run = usize::from(encoded & 0x7F);
            if pixel
                .checked_add(run)
                .filter(|end| *end <= expected)
                .is_none()
            {
                return Err(Error::Invalid(
                    "PWS RLE exceeds the layer dimensions".into(),
                ));
            }
            let end = pixel + run;
            if encoded & 0x80 != 0 {
                for count in &mut counts[pixel..end] {
                    *count = count.saturating_add(1);
                }
            }
            pixel = end;
        }
    }
    if cursor != data.len() {
        return Err(Error::Invalid("PWS RLE has trailing bytes".into()));
    }
    let step = 256 / anti_aliasing;
    for count in &mut counts {
        let gray = u32::from(*count) * step;
        *count = if gray == 0 { 0 } else { (gray - 1) as u8 };
    }
    Ok(counts)
}

fn pixel_count(resolution: (u32, u32), file_len: usize) -> Result<usize> {
    let count = resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid Anycubic resolution".into()))?;
    let maximum = file_len
        .checked_mul(4095)
        .ok_or_else(|| Error::Invalid("Anycubic image bound overflow".into()))?;
    if count > maximum {
        return Err(Error::Invalid(
            "Anycubic dimensions exceed the possible encoded pixel count".into(),
        ));
    }
    Ok(count)
}

fn float_count(value: f32, name: &str) -> Result<u32> {
    if value < 0.0 || value > u32::MAX as f32 || value.fract() != 0.0 {
        return Err(Error::Invalid(format!("invalid Anycubic {name}")));
    }
    Ok(value as u32)
}

fn validate_named_table(
    data: &[u8],
    address: u32,
    expected_name: &str,
    expected_len: Option<u32>,
) -> Result<usize> {
    let base = address as usize;
    let name = bytes_at(data, base, TABLE_NAME_LEN, "Anycubic table name")?;
    let expected = expected_name.as_bytes();
    if name.get(..expected.len()) != Some(expected)
        || name.get(expected.len()) != Some(&0)
        || name[expected.len()..].iter().any(|byte| *byte != 0)
    {
        return Err(Error::Invalid(format!(
            "expected Anycubic {expected_name} table"
        )));
    }
    let len = u32_at(data, base + 12)?;
    if expected_len.is_some_and(|expected| expected != len) {
        return Err(Error::Invalid(format!(
            "invalid Anycubic {expected_name} table length"
        )));
    }
    let whole_len = match expected_name {
        "HEADER" | "LAYERDEF" => TABLE_BASE_LEN + len as usize,
        "EXTRA" => TABLE_BASE_LEN + 56,
        _ => len as usize,
    };
    bytes_at(data, base, whole_len, "Anycubic table")?;
    Ok(base)
}

fn push_table_name(out: &mut Vec<u8>, name: &str) {
    out.extend_from_slice(name.as_bytes());
    out.resize(out.len() + TABLE_NAME_LEN - name.len(), 0);
}

fn push_fixed_string(out: &mut Vec<u8>, value: &str, len: usize) -> Result<()> {
    if value.len() >= len {
        return Err(Error::Invalid(format!(
            "Anycubic string exceeds {} bytes",
            len - 1
        )));
    }
    out.extend_from_slice(value.as_bytes());
    out.resize(out.len() + len - value.len(), 0);
    Ok(())
}

fn fixed_string(data: &[u8], offset: usize, len: usize, name: &str) -> Result<String> {
    let bytes = bytes_at(data, offset, len, name)?;
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(len);
    std::str::from_utf8(&bytes[..end])
        .map(str::to_owned)
        .map_err(|_| Error::Invalid(format!("{name} is not UTF-8")))
}

fn offset(out: &[u8]) -> Result<u32> {
    u32::try_from(out.len()).map_err(|_| Error::Invalid("Anycubic file exceeds 4 GiB".into()))
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::Invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| Error::Invalid(format!("{name} is outside the file")))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        bytes_at(data, offset, 2, "Anycubic field")?
            .try_into()
            .unwrap(),
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "Anycubic field")?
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
            "Anycubic field at {offset:#x} is not finite"
        )))
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    push_u32(out, value.to_bits());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine_name(suffix: &str) -> &'static str {
        match suffix {
            "pws" => "Anycubic Photon S",
            "pw0" => "Anycubic Photon Zero",
            "pwx" => "Anycubic Photon X",
            "dlp" => "Anycubic Photon Ultra",
            "dl2p" => "Anycubic Photon D2",
            "pwmo" => "Anycubic Photon Mono",
            "pm3n" => "Anycubic Photon Mono 2",
            "pm4n" => "Anycubic Photon Mono 4",
            "pwms" => "Anycubic Photon Mono SE",
            "pwma" => "Anycubic Photon Mono 4K",
            "pwmx" => "Anycubic Photon Mono X",
            "pmx2" => "Anycubic Photon Mono X2",
            "pwmb" => "Anycubic Photon Mono X 6K",
            "px6s" => "Anycubic Photon Mono X 6Ks",
            "pmsq" => "Anycubic Photon SQ",
            "pm3" => "Anycubic Photon M3",
            "pm3m" => "Anycubic Photon M3 Max",
            "pm3r" => "Anycubic Photon M3 Premium",
            "pm5" => "Anycubic Photon Mono M5",
            "pm5s" => "Anycubic Photon Mono M5s",
            "m5sp" => "Anycubic Photon Mono M5s Pro",
            "pwc" => "Anycubic Custom",
            _ => unreachable!(),
        }
    }

    fn job(suffix: &str) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 120.0,
            retract_speed_mm_min: 180.0,
            light_off_delay_s: 0.5,
            lift_height_2_mm: 2.0,
            lift_speed_2_mm_min: 90.0,
            retract_speed_2_mm_min: 210.0,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.0,
            lift_height_mm: 4.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 120.0,
            lift_height_2_mm: 1.0,
            lift_speed_2_mm_min: 30.0,
            retract_speed_2_mm_min: 150.0,
            ..normal
        };
        let mut first = LayerImage::new(8, 6);
        first.pixels[0] = 0;
        first.pixels[1] = 15;
        first.pixels[2] = 16;
        first.pixels[3] = 127;
        first.pixels[4] = 128;
        first.pixels[5] = 255;
        for index in 16..32 {
            first.pixels[index] = 255;
        }
        let mut second = LayerImage::new(8, 6);
        for index in 0..48 {
            second.pixels[index] = (index * 5) as u8;
        }
        PrintJob {
            machine_name: machine_name(suffix).into(),
            resolution: (8, 6),
            display_mm: (8.0, 6.0),
            machine_z_mm: 200.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 3,
            anti_alias_level: 4,
            blur_level: 2,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.25,
            modified_timestamp_minutes: 123,
            layers: vec![
                Layer {
                    image: first,
                    z_mm: 0.05,
                    params: bottom,
                },
                Layer {
                    image: second,
                    z_mm: 0.1,
                    params: normal,
                },
            ],
        }
    }

    #[test]
    fn suffix_version_policy_matches_format_generations() {
        assert_eq!(BINARY_FORMATS.len(), 22);
        for suffix in BINARY_FORMATS {
            assert!(policy(suffix).is_some(), "{suffix}");
            assert!(policy(&suffix.to_ascii_uppercase()).is_none());
        }
        for suffix in ["pws", "pw0", "pwx", "pm4n", "pwc"] {
            assert_eq!(policy(suffix).unwrap().default_version, VERSION_1);
        }
        for suffix in ["pwmx", "pwmo", "pwms", "pmsq", "dlp", "pwma", "pm3", "pm3m"] {
            assert_eq!(policy(suffix).unwrap().default_version, VERSION_516);
        }
        for suffix in ["pwmb", "dl2p", "pmx2", "pm3r", "pm3n", "pm5", "px6s"] {
            assert_eq!(policy(suffix).unwrap().default_version, VERSION_517);
        }
        for suffix in ["pm5s", "m5sp"] {
            assert_eq!(policy(suffix).unwrap().default_version, VERSION_518);
        }
        assert_eq!(policy("photon"), None);
        assert_eq!(policy("photons"), None);
        assert!(write_with_version(&job("pw0"), "pw0", VERSION_516).is_err());
        assert!(write_with_version(&job("pm5s"), "pm5s", VERSION_517).is_err());
    }

    #[test]
    fn pws_known_byte_vectors() {
        assert_eq!(encode_pws(&[0, 255, 0, 255], 1), [1, 0x81, 1, 0x81]);
        assert_eq!(encode_pws(&[255; 300], 1), [0xFD, 0xFD, 0xB2]);
        assert_eq!(encode_pws(&[0; 126], 1), [125, 1]);
        assert_eq!(encode_pws(&[0, 64, 128, 255], 2), [2, 0x82, 3, 0x81]);
        assert_eq!(
            decode_pws(&[2, 0x82, 3, 0x81], 4, 2).unwrap(),
            [0, 0, 127, 255]
        );
        assert_eq!(
            anycubic::encode_pw0_rle(&[0, 0, 255, 255, 0x11, 0x22, 0x7F]),
            [0x00, 0x02, 0xF0, 0x02, 0x11, 0x21, 0x71]
        );
    }

    #[test]
    fn pws_grayscale_and_long_runs_round_trip() {
        let mut pixels = Vec::new();
        for run in 0..80usize {
            let value = (run * 3) as u8;
            pixels.extend(std::iter::repeat_n(value, run * 37 + 1));
        }
        pixels.extend(std::iter::repeat_n(255, 10_000));
        pixels.extend(std::iter::repeat_n(0, 10_000));
        for anti_aliasing in [1, 2, 4, 8, 16] {
            let encoded = encode_pws(&pixels, anti_aliasing);
            let decoded = decode_pws(&encoded, pixels.len(), anti_aliasing).unwrap();
            let step = 256 / anti_aliasing;
            let expected: Vec<u8> = pixels
                .iter()
                .map(|pixel| {
                    let count = (1..=anti_aliasing)
                        .filter(|level| *pixel >= (255 * level / (anti_aliasing + 1) + 1) as u8)
                        .count() as u32;
                    let gray = count * step;
                    if gray == 0 {
                        0
                    } else {
                        (gray - 1) as u8
                    }
                })
                .collect();
            assert_eq!(decoded, expected, "AA={anti_aliasing}");
        }
    }

    #[test]
    fn pws_rejects_malformed_streams() {
        assert!(decode_pws(&[], 1, 1).is_err());
        assert_eq!(decode_pws(&[0, 1], 1, 1).unwrap(), [0]);
        assert!(decode_pws(&[2], 1, 1).is_err());
        assert!(decode_pws(&[1], 2, 1).is_err());
        assert!(decode_pws(&[1, 1], 1, 1).is_err());
        assert!(decode_pws(&[1], 1, 0).is_err());
        assert!(decode_pws(&[1], 0, 1).is_err());
        assert!(decode_pws(&[0x81, 0x80], 1, 2).is_err());
    }

    #[test]
    fn version_1_file_mark_known_bytes() {
        let bytes = write_with_version(&job("pws"), "pws", VERSION_1).unwrap();
        let mut expected = Vec::new();
        expected.extend_from_slice(MAGIC);
        for value in [1u32, 4, 48, 0, 144, 0, 75_436, 0, 75_520] {
            expected.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(&bytes[..48], expected);
        assert_eq!(&bytes[48..60], b"HEADER\0\0\0\0\0\0");
        assert_eq!(u32_at(&bytes, 60).unwrap(), 80);
        assert_eq!(u32_at(&bytes, 104).unwrap(), 4);
        assert_eq!(u32_at(&bytes, 108).unwrap(), 8);
        assert_eq!(u32_at(&bytes, 112).unwrap(), 6);
        assert_eq!(&bytes[144..156], b"PREVIEW\0\0\0\0\0");
        assert_eq!(u32_at(&bytes, 156).unwrap(), 75_292);
    }

    #[test]
    fn every_header_generation_round_trips() {
        for version in [
            VERSION_1,
            VERSION_515,
            VERSION_516,
            VERSION_517,
            VERSION_518,
        ] {
            let bytes = write_with_version(&job("pwc"), "pwc", version).unwrap();
            let mark = parse_file_mark(&bytes).unwrap();
            assert_eq!(mark.version, version);
            assert_eq!(
                u32_at(&bytes, mark.header_address as usize + 12).unwrap(),
                header_len(version)
            );
            assert_eq!(mark.color_address != 0, version >= VERSION_515);
            assert_eq!(mark.machine_address != 0, version >= VERSION_516);
            assert_eq!(mark.model_address != 0, version >= VERSION_517);
            assert_eq!(mark.sub_layer_address != 0, version >= VERSION_518);
            let decoded = read(&bytes, "pwc").unwrap();
            assert_eq!(decoded.layers.len(), 2, "v{version}");
            assert_eq!(decoded.layers[0].image.pixels.len(), 48, "v{version}");
        }
    }

    #[test]
    fn every_binary_suffix_round_trips_layers_and_metadata() {
        for suffix in BINARY_FORMATS {
            let source = job(suffix);
            let bytes = write(&source, suffix).unwrap();
            assert_eq!(
                file_version(&bytes).unwrap(),
                policy(suffix).unwrap().default_version
            );
            let decoded = read(&bytes, suffix).unwrap_or_else(|error| panic!("{suffix}: {error}"));
            assert_eq!(decoded.resolution, source.resolution, "{suffix}");
            assert_eq!(decoded.layers.len(), 2, "{suffix}");
            assert_eq!(decoded.layer_height_mm, 0.05, "{suffix}");
            assert_eq!(decoded.bottom_layers, 1, "{suffix}");
            assert_eq!(decoded.layers[0].params.exposure_s, 30.0, "{suffix}");
            assert_eq!(decoded.layers[1].params.exposure_s, 2.5, "{suffix}");
            assert!((decoded.layers[1].z_mm - 0.1).abs() < 1e-6, "{suffix}");
            let expected: Vec<Vec<u8>> = source
                .layers
                .iter()
                .map(|layer| {
                    let pixels = layer.image.pixels.to_vec();
                    if *suffix == "pws" {
                        let step = 256 / source.anti_alias_level;
                        pixels
                            .into_iter()
                            .map(|pixel| {
                                let count = (1..=source.anti_alias_level)
                                    .filter(|level| {
                                        pixel
                                            >= (255 * level / (source.anti_alias_level + 1) + 1)
                                                as u8
                                    })
                                    .count() as u32;
                                let gray = count * step;
                                if gray == 0 {
                                    0
                                } else {
                                    (gray - 1) as u8
                                }
                            })
                            .collect()
                    } else {
                        pixels.into_iter().map(|pixel| (pixel >> 4) * 17).collect()
                    }
                })
                .collect();
            assert_eq!(
                decoded.layers[0].image.pixels.to_vec(),
                expected[0],
                "{suffix}"
            );
            assert_eq!(
                decoded.layers[1].image.pixels.to_vec(),
                expected[1],
                "{suffix}"
            );
            if file_version(&bytes).unwrap() >= VERSION_516 {
                assert_eq!(decoded.machine_name, source.machine_name, "{suffix}");
                assert_eq!(decoded.display_mm, source.display_mm, "{suffix}");
                assert_eq!(decoded.machine_z_mm, source.machine_z_mm, "{suffix}");
                assert_eq!(decoded.normal.lift_height_mm, 6.0, "{suffix}");
                assert_eq!(decoded.normal.lift_height_2_mm, 2.0, "{suffix}");
                assert_eq!(decoded.normal.lift_speed_mm_min, 120.0, "{suffix}");
                assert_eq!(decoded.normal.retract_speed_mm_min, 180.0, "{suffix}");
                assert_eq!(decoded.bottom.lift_height_mm, 4.0, "{suffix}");
                assert_eq!(decoded.bottom.lift_height_2_mm, 1.0, "{suffix}");
                assert_eq!(decoded.transition_layers, 3, "{suffix}");
                if file_version(&bytes).unwrap() >= VERSION_517 {
                    assert_eq!(decoded.blur_level, 2, "{suffix}");
                }
            }
        }
    }

    #[test]
    fn automatic_suffix_detection_uses_machine_and_legacy_geometry() {
        for suffix in ["pwmx", "pwmb", "pm3n", "pm5s", "m5sp"] {
            let bytes = write(&job(suffix), suffix).unwrap();
            let (_, detected) = read_auto(&bytes).unwrap();
            assert_eq!(detected, suffix);
        }
        let mut legacy = job("pw0");
        legacy.resolution = (480, 854);
        legacy.display_mm = (55.44, 98.64);
        legacy.machine_z_mm = 150.0;
        legacy.layers = vec![Layer {
            image: LayerImage::new(480, 854),
            z_mm: 0.05,
            params: legacy.bottom,
        }];
        let bytes = write(&legacy, "pw0").unwrap();
        let (decoded, detected) = read_auto(&bytes).unwrap();
        assert_eq!(detected, "pw0");
        assert_eq!(decoded.resolution, (480, 854));
        assert_eq!(decoded.display_mm, (55.44, 98.64));
        assert_eq!(decoded.machine_z_mm, 150.0);
    }

    #[test]
    fn v518_previews_tables_and_layer_addresses_are_real() {
        let bytes = write(&job("pm5s"), "pm5s").unwrap();
        let mark = parse_file_mark(&bytes).unwrap();
        assert_eq!(mark.version, VERSION_518);
        assert_ne!(mark.preview_address, 0);
        assert_ne!(mark.preview2_address, 0);
        assert_ne!(mark.software_address, 0);
        assert_ne!(mark.model_address, 0);
        assert_ne!(mark.sub_layer_address, 0);
        assert_eq!(
            u32_at(&bytes, mark.preview_address as usize + 16).unwrap(),
            224
        );
        assert_eq!(
            u32_at(&bytes, mark.preview_address as usize + 24).unwrap(),
            168
        );
        assert_eq!(
            u32_at(&bytes, mark.preview2_address as usize + 16).unwrap(),
            320
        );
        assert_eq!(
            u32_at(&bytes, mark.preview2_address as usize + 24).unwrap(),
            190
        );
        validate_preview(&bytes, mark.preview_address, false).unwrap();
        validate_preview(&bytes, mark.preview2_address, true).unwrap();
        validate_sub_layers(&bytes, mark.sub_layer_address).unwrap();
        let records = parse_layer_table(&bytes, mark.layer_definition_address).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].data_address, mark.layer_image_address);
        assert_eq!(records[0].nonzero, 21);
        assert_eq!(records[1].nonzero, 47);
        assert_eq!(
            records[1].data_address,
            records[0].data_address + records[0].data_len
        );
        assert_eq!(
            &bytes[mark.software_address as usize..][..10],
            b"Lumislice\0"
        );
        assert_eq!(
            u32_at(&bytes, mark.machine_address as usize + 12).unwrap(),
            224
        );
    }

    #[test]
    fn reader_accepts_observed_table_length_and_name_variants() {
        let mut bytes = write(&job("pwmx"), "pwmx").unwrap();
        let mark = parse_file_mark(&bytes).unwrap();
        let preview_len = u32_at(&bytes, mark.preview_address as usize + 12).unwrap();
        bytes[mark.preview_address as usize + 12..mark.preview_address as usize + 16]
            .copy_from_slice(&(preview_len - TABLE_BASE_LEN as u32).to_le_bytes());
        bytes[mark.extra_address as usize..mark.extra_address as usize + TABLE_NAME_LEN].fill(0);
        assert_eq!(read(&bytes, "pwmx").unwrap().layers.len(), 2);

        let mut bytes = write(&job("pm5"), "pm5").unwrap();
        let mark = parse_file_mark(&bytes).unwrap();
        bytes[mark.model_address as usize + 12..mark.model_address as usize + 16].fill(0);
        assert_eq!(read(&bytes, "pm5").unwrap().layers.len(), 2);
    }

    #[test]
    fn reader_rejects_truncation_bad_offsets_and_overflow() {
        let source = job("pm5s");
        let bytes = write(&source, "pm5s").unwrap();
        for end in [0, 4, 12, 48, 63, 64, 79, bytes.len() - 1] {
            assert!(read(&bytes[..end], "pm5s").is_err(), "length {end}");
        }
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(read(&bad_magic, "pm5s").is_err());
        let mut bad_version = bytes.clone();
        bad_version[12..16].copy_from_slice(&999u32.to_le_bytes());
        assert!(matches!(
            read(&bad_version, "pm5s"),
            Err(Error::UnsupportedVersion(999))
        ));
        let mut bad_count = bytes.clone();
        bad_count[16..20].copy_from_slice(&10u32.to_le_bytes());
        assert!(read(&bad_count, "pm5s").is_err());
        let mut bad_header = bytes.clone();
        bad_header[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_header, "pm5s").is_err());
        let mark = parse_file_mark(&bytes).unwrap();
        let mut bad_table = bytes.clone();
        bad_table[36..40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_table, "pm5s").is_err());
        let mut bad_layer_data = bytes.clone();
        let record = mark.layer_definition_address as usize + TABLE_BASE_LEN + 4;
        bad_layer_data[record..record + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_layer_data, "pm5s").is_err());
        let mut bad_layer_count = bytes.clone();
        bad_layer_count[record + 16..record + 20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_layer_count, "pm5s").is_err());
        let mut bad_resolution = bytes.clone();
        bad_resolution[mark.header_address as usize + 60..][..4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        bad_resolution[mark.header_address as usize + 64..][..4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_resolution, "pm5s").is_err());
        let mut zero_resolution = bytes.clone();
        zero_resolution[mark.header_address as usize + 60..][..4]
            .copy_from_slice(&0u32.to_le_bytes());
        assert!(read(&zero_resolution, "pm5s").is_err());
        let mut nan_exposure = bytes.clone();
        nan_exposure[mark.header_address as usize + 24..][..4]
            .copy_from_slice(&f32::NAN.to_bits().to_le_bytes());
        assert!(read(&nan_exposure, "pm5s").is_err());
        let mut empty = bytes;
        let layer_base = mark.layer_definition_address as usize;
        empty[layer_base + 16..layer_base + 20].copy_from_slice(&0u32.to_le_bytes());
        empty[layer_base + 12..layer_base + 16].copy_from_slice(&4u32.to_le_bytes());
        assert!(read(&empty, "pm5s").is_err());
    }

    #[test]
    fn writer_rejects_empty_invalid_dimensions_and_buffers() {
        let mut empty = job("pm5");
        empty.layers.clear();
        assert!(write(&empty, "pm5").is_err());
        let mut zero = job("pm5");
        zero.resolution = (0, 6);
        assert!(write(&zero, "pm5").is_err());
        let mut overflow = job("pm5");
        overflow.resolution = (u32::MAX, u32::MAX);
        assert!(write(&overflow, "pm5").is_err());
        let mut mismatched = job("pm5");
        mismatched.layers[0].image = LayerImage::new(4, 6);
        assert!(write(&mismatched, "pm5").is_err());
        let mut short = job("pm5");
        short.layers[0].image.pixels.pop();
        assert!(write(&short, "pm5").is_err());
        for level in [0, 17] {
            let mut aa = job("pm5");
            aa.anti_alias_level = level;
            assert!(write(&aa, "pm5").is_err());
        }
        let mut long_name = job("pm5");
        long_name.machine_name = "x".repeat(96);
        assert!(write(&long_name, "pm5").is_err());
        assert!(write(&job("pm5"), "photon").is_err());
        assert!(write(&job("pm5"), "photons").is_err());
    }

    #[test]
    fn full_resolution_dl2p_profile_round_trip() {
        let params = LayerParams {
            exposure_s: 2.3,
            lift_height_mm: 2.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 180.0,
            light_off_delay_s: 1.0,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(2560, 1440);
        for y in 400..500 {
            for x in 1000..1400 {
                image.pixels[y * 2560 + x] = if (x + y) % 3 == 0 { 128 } else { 255 };
            }
        }
        let source = PrintJob {
            machine_name: machine_name("dl2p").into(),
            resolution: (2560, 1440),
            display_mm: (130.56, 73.44),
            machine_z_mm: 165.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: LayerParams {
                exposure_s: 28.0,
                ..params
            },
            normal: params,
            transition_layers: 0,
            anti_alias_level: 4,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![Layer {
                image,
                z_mm: 0.05,
                params,
            }],
        };
        let bytes = write(&source, "dl2p").unwrap();
        let (decoded, suffix) = read_auto(&bytes).unwrap();
        assert_eq!(suffix, "dl2p");
        assert_eq!(decoded.resolution, (2560, 1440));
        assert_eq!(decoded.display_mm, (130.56, 73.44));
        assert_eq!(decoded.layers[0].image.nonzero(), 40_000);
        assert_eq!(decoded.layers[0].image.pixels[400 * 2560 + 1000], 255);
        assert_eq!(decoded.layers[0].image.pixels[400 * 2560 + 1001], 136);
    }

    #[test]
    fn full_resolution_pm5_profile_round_trip() {
        let params = LayerParams {
            exposure_s: 2.8,
            lift_height_mm: 2.0,
            lift_speed_mm_min: 120.0,
            retract_speed_mm_min: 360.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(11520, 5120);
        for x in 5000..7000 {
            image.pixels[2000 * 11520 + x] = 255;
        }
        let source = PrintJob {
            machine_name: machine_name("pm5").into(),
            resolution: (11520, 5120),
            display_mm: (218.88, 122.88),
            machine_z_mm: 200.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: LayerParams {
                exposure_s: 25.0,
                ..params
            },
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![Layer {
                image,
                z_mm: 0.05,
                params,
            }],
        };
        let bytes = write(&source, "pm5").unwrap();
        assert!(bytes.len() < 2_000_000);
        let (decoded, suffix) = read_auto(&bytes).unwrap();
        assert_eq!(suffix, "pm5");
        assert_eq!(decoded.resolution, (11520, 5120));
        assert_eq!(decoded.layers[0].image.pixels.len(), 58_982_400);
        assert_eq!(decoded.layers[0].image.nonzero(), 2_000);
        assert_eq!(decoded.layers[0].image.pixels[2000 * 11520 + 5000], 255);
        assert_eq!(decoded.layers[0].image.pixels[2000 * 11520 + 6999], 255);
        assert_eq!(decoded.layers[0].image.pixels[2000 * 11520 + 7000], 0);
    }
}
