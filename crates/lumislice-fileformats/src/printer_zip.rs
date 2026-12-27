//! Printer ZIP archives with full-resolution PNG layers.
//!
//! Phrozen profiles use the PHZ-style ZIP layout: two previews and one-based
//! numbered layer images. Wanhao, Zortrax, and Carima profiles add `run.gcode`,
//! which stores machine settings and absolute-positioning print commands.

use crate::archive;
use lumislice_core::{
    Error, Layer, LayerImage, LayerParams, PrintEstimate, PrintJob, PrinterDatabase, Result,
};
use std::io::Cursor;
use zip::ZipWriter;

const GCODE_FILE: &str = "run.gcode";
const LARGE_PREVIEW: (u32, u32) = (954, 850);
const SMALL_PREVIEW: (u32, u32) = (168, 150);
const MAX_GCODE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZipMachine {
    PhrozenShuffle4K,
    PhrozenShuffleLite,
    PhrozenShuffle,
    PhrozenSonicXl4K,
    PhrozenSonic,
    PhrozenTransform,
    WanhaoD7,
    WanhaoD8,
    ZortraxInkspire,
    Carima(&'static CarimaMachine),
}

#[derive(Debug, PartialEq, Eq)]
pub struct CarimaMachine {
    pub id: &'static str,
    pub name: &'static str,
}

pub static CARIMA_MACHINES: &[CarimaMachine] = &[
    CarimaMachine {
        id: "carima-dm400",
        name: "Carima DM400",
    },
    CarimaMachine {
        id: "carima-imc-110",
        name: "Carima IMC-110",
    },
    CarimaMachine {
        id: "carima-imc-57",
        name: "Carima IMC-57",
    },
    CarimaMachine {
        id: "carima-imc-76",
        name: "Carima IMC-76",
    },
    CarimaMachine {
        id: "carima-imc-96",
        name: "Carima IMC-96",
    },
    CarimaMachine {
        id: "carima-imd-110",
        name: "Carima IMD-110",
    },
    CarimaMachine {
        id: "carima-imd-124",
        name: "Carima IMD-124",
    },
    CarimaMachine {
        id: "carima-imd-57",
        name: "Carima IMD-57",
    },
    CarimaMachine {
        id: "carima-imd-76",
        name: "Carima IMD-76",
    },
    CarimaMachine {
        id: "carima-imd-96",
        name: "Carima IMD-96",
    },
    CarimaMachine {
        id: "carima-iml",
        name: "Carima IML",
    },
    CarimaMachine {
        id: "carima-x1",
        name: "Carima X1",
    },
];

pub const MACHINES: &[ZipMachine] = &[
    ZipMachine::PhrozenShuffle4K,
    ZipMachine::PhrozenShuffleLite,
    ZipMachine::PhrozenShuffle,
    ZipMachine::PhrozenSonicXl4K,
    ZipMachine::PhrozenSonic,
    ZipMachine::PhrozenTransform,
    ZipMachine::WanhaoD7,
    ZipMachine::WanhaoD8,
    ZipMachine::ZortraxInkspire,
];

fn all_machines() -> impl Iterator<Item = ZipMachine> {
    MACHINES
        .iter()
        .copied()
        .chain(CARIMA_MACHINES.iter().map(ZipMachine::Carima))
}

impl ZipMachine {
    pub fn from_printer_id(id: &str) -> Option<Self> {
        all_machines().find(|machine| machine.printer_id() == id)
    }

    pub const fn printer_id(self) -> &'static str {
        match self {
            Self::PhrozenShuffle4K => "phrozen-shuffle-4k",
            Self::PhrozenShuffleLite => "phrozen-shuffle-lite",
            Self::PhrozenShuffle => "phrozen-shuffle",
            Self::PhrozenSonicXl4K => "phrozen-sonic-xl-4k",
            Self::PhrozenSonic => "phrozen-sonic",
            Self::PhrozenTransform => "phrozen-transform",
            Self::WanhaoD7 => "wanhao-d7",
            Self::WanhaoD8 => "wanhao-d8",
            Self::ZortraxInkspire => "zortrax-inkspire",
            Self::Carima(machine) => machine.id,
        }
    }

    pub const fn machine_name(self) -> &'static str {
        match self {
            Self::PhrozenShuffle4K => "Phrozen Shuffle 4K",
            Self::PhrozenShuffleLite => "Phrozen Shuffle Lite",
            Self::PhrozenShuffle => "Phrozen Shuffle",
            Self::PhrozenSonicXl4K => "Phrozen Sonic XL 4K",
            Self::PhrozenSonic => "Phrozen Sonic",
            Self::PhrozenTransform => "Phrozen Transform",
            Self::WanhaoD7 => "WanHao D7",
            Self::WanhaoD8 => "WanHao D8",
            Self::ZortraxInkspire => "Zortrax Inkspire",
            Self::Carima(machine) => machine.name,
        }
    }

    pub const fn has_gcode(self) -> bool {
        matches!(
            self,
            Self::WanhaoD7 | Self::WanhaoD8 | Self::ZortraxInkspire | Self::Carima(_)
        )
    }

    pub const fn is_carima(self) -> bool {
        matches!(self, Self::Carima(_))
    }
}

pub fn write(job: &PrintJob, machine: ZipMachine) -> Result<Vec<u8>> {
    archive::validate_job(job, "printer ZIP")?;
    let bottom_layers = u16::try_from(job.bottom_layers)
        .map_err(|_| Error::Invalid("printer ZIP bottom-layer count exceeds u16::MAX".into()))?;
    let anti_alias = u8::try_from(job.anti_alias_level)
        .ok()
        .filter(|level| *level >= 1)
        .ok_or_else(|| Error::Invalid("printer ZIP anti-alias level must be in 1..=16".into()))?;
    if anti_alias > 16 {
        return Err(Error::Invalid(
            "printer ZIP anti-alias level must be in 1..=16".into(),
        ));
    }
    checked_pwm(job.normal.light_pwm)?;
    checked_pwm(job.bottom.light_pwm)?;

    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    if machine.has_gcode() {
        archive::add_entry(
            &mut output,
            GCODE_FILE,
            &gcode(job, machine, bottom_layers)?,
        )?;
    }
    archive::add_entry(
        &mut output,
        "preview.png",
        &archive::preview_png(job, LARGE_PREVIEW)?,
    )?;
    archive::add_entry(
        &mut output,
        "preview_cropping.png",
        &archive::preview_png(job, SMALL_PREVIEW)?,
    )?;
    for (index, layer) in job.layers.iter().enumerate() {
        let name = format!("{}.png", index + 1);
        let pixels = layer.image.pixels.to_vec();
        let png = archive::encode_png(
            layer.image.width,
            layer.image.height,
            png::ColorType::Grayscale,
            &pixels,
        )?;
        archive::add_entry(&mut output, &name, &png)?;
    }
    archive::finish_archive(output, "printer ZIP")
}

pub fn read(data: &[u8], machine: ZipMachine) -> Result<PrintJob> {
    let mut input = archive::open_archive(data, "printer ZIP")?;
    let gcode = if machine.has_gcode() {
        let bytes = archive::read_entry(&mut input, GCODE_FILE, MAX_GCODE_BYTES, "printer ZIP")?;
        Some(
            String::from_utf8(bytes)
                .map_err(|_| Error::Invalid("printer ZIP run.gcode is not UTF-8".into()))?,
        )
    } else {
        None
    };

    let (mut job, layer_count, layer_settings) = if let Some(gcode) = &gcode {
        let mut job = machine_job(machine, (1, 1))?;
        let count = read_header(gcode, &mut job)?;
        archive::checked_layer_count(count, input.len(), "printer ZIP")?;
        let settings = parse_layers(gcode, count, job.bottom_layers, job.bottom, job.normal)?;
        (job, count, settings)
    } else {
        let count = discover_layer_count(&input)?;
        archive::checked_layer_count(count, input.len(), "printer ZIP")?;
        (machine_job(machine, (1, 1))?, count, Vec::new())
    };

    let first_bytes = archive::read_entry(&mut input, "1.png", 1024 * 1024 * 1024, "printer ZIP")?;
    let resolution = archive::png_dimensions(&first_bytes)?;
    let expected_pixels = resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0 && *count <= 250_000_000)
        .ok_or_else(|| {
            Error::Invalid("printer ZIP layer dimensions overflow or exceed 250 megapixels".into())
        })?;
    if gcode.is_some() && resolution != job.resolution {
        return Err(Error::Invalid(
            "printer ZIP layer dimensions do not match run.gcode".into(),
        ));
    }
    if gcode.is_none() {
        job = machine_job(machine, resolution)?;
    }
    let mut first = Some(archive::decode_png(&first_bytes, expected_pixels)?);
    job.layers = Vec::with_capacity(layer_count);

    for index in 0..layer_count {
        let decoded = if index == 0 {
            first.take().expect("first ZIP layer is present")
        } else {
            read_zip_layer(&mut input, index + 1, expected_pixels)?
        };
        let pixels = archive::gray_pixels(decoded, expected_pixels)?;
        let params = if layer_settings.is_empty() {
            if index < job.bottom_layers as usize {
                job.bottom
            } else {
                job.normal
            }
        } else {
            layer_settings[index].1
        };
        let z_mm = if layer_settings.is_empty() {
            (index + 1) as f32 * job.layer_height_mm
        } else {
            layer_settings[index].0
        };
        job.layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm,
            params,
        });
    }
    Ok(job)
}

pub fn read_auto(data: &[u8]) -> Result<PrintJob> {
    let mut input = archive::open_archive(data, "printer ZIP")?;
    let has_gcode = input
        .file_names()
        .any(|name| name.is_ok_and(|name| name == GCODE_FILE));
    let machine = if has_gcode {
        let bytes = archive::read_entry(&mut input, GCODE_FILE, MAX_GCODE_BYTES, "printer ZIP")?;
        let gcode = String::from_utf8(bytes)
            .map_err(|_| Error::Invalid("printer ZIP run.gcode is not UTF-8".into()))?;
        let name = header_value(&gcode, "machineType").unwrap_or_default();
        let by_name = all_machines().find(|machine| {
            machine.has_gcode() && machine.machine_name().eq_ignore_ascii_case(name)
        });
        if let Some(machine) = by_name {
            machine
        } else {
            let resolution = (
                header_u32(&gcode, "resolutionX")?,
                header_u32(&gcode, "resolutionY")?,
            );
            machine_for_resolution(resolution, true)?
        }
    } else {
        let first = archive::read_entry(&mut input, "1.png", 1024 * 1024 * 1024, "printer ZIP")?;
        let resolution = archive::png_dimensions(&first)?;
        machine_for_resolution(resolution, false)?
    };
    read(data, machine)
}

fn machine_for_resolution(resolution: (u32, u32), has_gcode: bool) -> Result<ZipMachine> {
    let database = PrinterDatabase::built_in()?;
    all_machines()
        .find(|machine| {
            machine.has_gcode() == has_gcode
                && database.get(machine.printer_id()).is_some_and(|printer| {
                    (printer.resolution_x, printer.resolution_y) == resolution
                })
        })
        .ok_or_else(|| {
            Error::Invalid(format!(
                "printer ZIP resolution {}x{} does not identify a supported machine",
                resolution.0, resolution.1
            ))
        })
}

fn read_zip_layer(
    input: &mut zip::ZipArchive<Cursor<&[u8]>>,
    number: usize,
    expected_pixels: usize,
) -> Result<archive::DecodedPng> {
    let name = format!("{number}.png");
    let max_size = expected_pixels
        .checked_mul(16)
        .and_then(|size| size.checked_add(1024 * 1024))
        .map(|size| size.min(1024 * 1024 * 1024))
        .ok_or_else(|| Error::Invalid("printer ZIP PNG size limit overflow".into()))?;
    let bytes = archive::read_entry(input, &name, max_size, "printer ZIP")?;
    archive::decode_png(&bytes, expected_pixels)
}

fn discover_layer_count(input: &zip::ZipArchive<Cursor<&[u8]>>) -> Result<usize> {
    let mut maximum = 0_usize;
    for name in input.file_names() {
        let name = name
            .map_err(|error| Error::Invalid(format!("invalid printer ZIP entry name: {error}")))?;
        let name = name.as_ref();
        let Some(stem) = name.strip_suffix(".png") else {
            continue;
        };
        if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let index = stem
            .parse::<usize>()
            .map_err(|_| Error::Invalid("printer ZIP layer index overflow".into()))?;
        if index == 0 {
            return Err(Error::Invalid(
                "printer ZIP layer numbering starts at one".into(),
            ));
        }
        maximum = maximum.max(index);
    }
    Ok(maximum)
}

fn machine_job(machine: ZipMachine, resolution: (u32, u32)) -> Result<PrintJob> {
    let database = PrinterDatabase::built_in()?;
    let printer = database
        .get(machine.printer_id())
        .ok_or_else(|| Error::Invalid("printer ZIP machine profile is unavailable".into()))?;
    let scale_x = if resolution.0 == printer.resolution_x {
        1.0
    } else {
        resolution.0 as f32 / printer.resolution_x as f32
    };
    let scale_y = if resolution.1 == printer.resolution_y {
        1.0
    } else {
        resolution.1 as f32 / printer.resolution_y as f32
    };
    let normal = LayerParams {
        exposure_s: printer.defaults.default_exposure_s.unwrap_or(2.5),
        lift_height_mm: printer.defaults.default_lift_height_mm.unwrap_or(5.0),
        lift_speed_mm_min: printer.defaults.default_lift_speed_mm_min.unwrap_or(60.0),
        retract_speed_mm_min: printer
            .defaults
            .default_retract_speed_mm_min
            .unwrap_or(150.0),
        light_off_delay_s: printer.defaults.default_light_off_delay_s.unwrap_or(0.0),
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: printer.defaults.default_bottom_exposure_s.unwrap_or(30.0),
        ..normal
    };
    Ok(PrintJob {
        machine_name: machine.machine_name().into(),
        resolution,
        display_mm: (
            printer.display_mm_x * scale_x,
            printer.display_mm_y * scale_y,
        ),
        machine_z_mm: printer.build_height_mm,
        layer_height_mm: printer.defaults.default_layer_height_mm.unwrap_or(0.05),
        bottom_layers: printer.defaults.default_bottom_layers.unwrap_or(4),
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: 1,
        blur_level: 0,
        resin_density_g_ml: printer.defaults.default_resin_density_g_ml.unwrap_or(1.1),
        resin_cost_per_kg: printer.defaults.default_resin_cost_per_kg.unwrap_or(30.0),
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers: Vec::new(),
    })
}

fn checked_pwm(value: u16) -> Result<u8> {
    u8::try_from(value).map_err(|_| Error::Invalid("printer ZIP light PWM exceeds 255".into()))
}

fn gcode(job: &PrintJob, machine: ZipMachine, bottom_layers: u16) -> Result<Vec<u8>> {
    let estimate = PrintEstimate::from_job(job);
    let database = PrinterDatabase::built_in()?;
    let printer = database
        .get(machine.printer_id())
        .ok_or_else(|| Error::Invalid("printer ZIP machine profile is unavailable".into()))?;
    let mirror = u8::from(printer.mirror != "Normal" && printer.mirror != "DLP_normal");
    let mut text = String::new();
    for (name, value) in [
        ("fileName", String::new()),
        ("machineType", machine.machine_name().into()),
        ("estimatedPrintTime", format!("{}", estimate.print_time_s)),
        ("volume", format!("{}", estimate.resin_volume_ml)),
        ("resin", "Normal".into()),
        ("weight", format!("{}", estimate.resin_weight_g)),
        ("price", format!("{}", estimate.resin_cost)),
        ("layerHeight", job.layer_height_mm.to_string()),
        ("resolutionX", job.resolution.0.to_string()),
        ("resolutionY", job.resolution.1.to_string()),
        ("machineX", job.display_mm.0.to_string()),
        ("machineY", job.display_mm.1.to_string()),
        ("machineZ", job.machine_z_mm.to_string()),
        ("projectType", printer.mirror.clone()),
        ("normalExposureTime", job.normal.exposure_s.to_string()),
        ("bottomLayExposureTime", job.bottom.exposure_s.to_string()),
        ("bottomLayerExposureTime", job.bottom.exposure_s.to_string()),
        (
            "normalDropSpeed",
            job.normal.retract_speed_mm_min.to_string(),
        ),
        (
            "normalLayerLiftSpeed",
            job.normal.lift_speed_mm_min.to_string(),
        ),
        (
            "normalLayerLiftHeight",
            job.normal.lift_height_mm.to_string(),
        ),
        ("zSlowUpDistance", "0".into()),
        ("bottomLayCount", bottom_layers.to_string()),
        ("bottomLayerCount", bottom_layers.to_string()),
        ("mirror", mirror.to_string()),
        ("totalLayer", job.layers.len().to_string()),
        (
            "bottomLayerLiftHeight",
            job.bottom.lift_height_mm.to_string(),
        ),
        (
            "bottomLayerLiftSpeed",
            job.bottom.lift_speed_mm_min.to_string(),
        ),
        (
            "bottomLightOffTime",
            job.bottom.light_off_delay_s.to_string(),
        ),
        ("lightOffTime", job.normal.light_off_delay_s.to_string()),
        ("bottomPWMLight", job.bottom.light_pwm.to_string()),
        ("PWMLight", job.normal.light_pwm.to_string()),
        ("antiAliasLevel", job.anti_alias_level.to_string()),
    ] {
        text.push_str(&format!(";{name}:{value}\n"));
    }
    text.push_str(
        "\n;START_GCODE_BEGIN\nG21;Set units to be mm\nG90;Absolute positioning\nM106 S0;Turn LED OFF\n;<Slice> Blank\nM17;Enable motors\nG28 Z0;Home Z\n;END_GCODE_BEGIN\n\n",
    );
    for (index, layer) in job.layers.iter().enumerate() {
        let p = layer.params;
        let exposure_ms = archive::milliseconds(p.exposure_s, "layer exposure")?;
        let before_cure_ms = archive::milliseconds(p.light_off_delay_s, "wait before cure")?;
        let after_cure_ms = archive::milliseconds(p.rest_before_lift_s, "wait after cure")?;
        let after_lift_ms = archive::milliseconds(p.rest_after_lift_s, "wait after lift")?;
        let lift_target = layer.z_mm + p.lift_height_mm + p.lift_height_2_mm;
        text.push_str(&format!(
            ";LAYER_START:{index}\n;PositionZ:{}mm\nM6054 \"{}.png\";Show image\n",
            layer.z_mm,
            index + 1
        ));
        text.push_str(&format!(
            "G0 Z{} F{};Z Lift (1)\n",
            layer.z_mm + p.lift_height_mm,
            p.lift_speed_mm_min
        ));
        if p.lift_height_2_mm != 0.0 {
            text.push_str(&format!(
                "G0 Z{lift_target} F{};Z Lift (2)\n",
                p.lift_speed_2_mm_min
            ));
        }
        if p.retract_height_2_mm != 0.0 {
            text.push_str(&format!(
                "G0 Z{} F{};Retract (2)\n",
                layer.z_mm + p.retract_height_2_mm,
                p.retract_speed_2_mm_min
            ));
        }
        text.push_str(&format!(
            "G0 Z{} F{};Retract (1)\nG4 P{after_lift_ms};Wait after lift\nG4 P{before_cure_ms};Wait before cure\nM106 S{};Turn LED ON\nG4 P{exposure_ms};Cure time/delay\nM106 S0;Turn LED OFF\nG4 P{after_cure_ms};Wait after cure\n;<Slice> Blank\n;LAYER_END\n\n",
            layer.z_mm, p.retract_speed_mm_min, p.light_pwm
        ));
    }
    text.push_str(
        "M106 S0;Turn LED OFF\nG1 Z40 F150;Final lift\nM18;Disable motors\n;END_GCODE_END\n",
    );
    Ok(text.into_bytes())
}

fn header_value<'a>(gcode: &'a str, key: &str) -> Option<&'a str> {
    gcode.lines().find_map(|line| {
        let value = line.strip_prefix(';')?.strip_prefix(key)?;
        value.strip_prefix(':').map(str::trim)
    })
}

fn read_header(gcode: &str, job: &mut PrintJob) -> Result<usize> {
    let required = [
        "layerHeight",
        "resolutionX",
        "resolutionY",
        "machineX",
        "machineY",
        "machineZ",
        "normalExposureTime",
        "bottomLayerExposureTime",
        "normalDropSpeed",
        "normalLayerLiftSpeed",
        "normalLayerLiftHeight",
        "bottomLayerCount",
        "totalLayer",
        "bottomLayerLiftHeight",
        "bottomLayerLiftSpeed",
        "bottomLightOffTime",
        "lightOffTime",
        "bottomPWMLight",
        "PWMLight",
        "antiAliasLevel",
    ];
    for key in required {
        if header_value(gcode, key).is_none() {
            return Err(Error::Invalid(format!(
                "printer ZIP run.gcode setting {key} is missing"
            )));
        }
    }
    job.machine_name = header_value(gcode, "machineType")
        .unwrap_or("Imported printer ZIP")
        .into();
    job.layer_height_mm = header_f32(gcode, "layerHeight")?;
    job.resolution = (
        header_u32(gcode, "resolutionX")?,
        header_u32(gcode, "resolutionY")?,
    );
    job.resolution
        .0
        .checked_mul(job.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0 && *count <= 250_000_000)
        .ok_or_else(|| Error::Invalid("invalid printer ZIP resolution".into()))?;
    job.display_mm = (
        header_f32(gcode, "machineX")?,
        header_f32(gcode, "machineY")?,
    );
    job.machine_z_mm = header_f32(gcode, "machineZ")?;
    job.bottom_layers = header_u32(gcode, "bottomLayerCount")?;
    job.anti_alias_level = header_u32(gcode, "antiAliasLevel")?;
    job.normal.exposure_s = header_f32(gcode, "normalExposureTime")?;
    job.normal.retract_speed_mm_min = header_f32(gcode, "normalDropSpeed")?;
    job.normal.lift_speed_mm_min = header_f32(gcode, "normalLayerLiftSpeed")?;
    job.normal.lift_height_mm = header_f32(gcode, "normalLayerLiftHeight")?;
    job.normal.light_off_delay_s = header_f32(gcode, "lightOffTime")?;
    job.normal.light_pwm = u16::try_from(header_u32(gcode, "PWMLight")?)
        .ok()
        .filter(|pwm| *pwm <= 255)
        .ok_or_else(|| Error::Invalid("printer ZIP light PWM exceeds 255".into()))?;
    job.bottom = LayerParams {
        exposure_s: header_f32(gcode, "bottomLayerExposureTime")?,
        lift_height_mm: header_f32(gcode, "bottomLayerLiftHeight")?,
        lift_speed_mm_min: header_f32(gcode, "bottomLayerLiftSpeed")?,
        light_off_delay_s: header_f32(gcode, "bottomLightOffTime")?,
        light_pwm: u16::try_from(header_u32(gcode, "bottomPWMLight")?)
            .ok()
            .filter(|pwm| *pwm <= 255)
            .ok_or_else(|| Error::Invalid("printer ZIP bottom PWM exceeds 255".into()))?,
        ..job.normal
    };
    if job.bottom.light_pwm > 255 {
        return Err(Error::Invalid("printer ZIP bottom PWM exceeds 255".into()));
    }
    Ok(header_u32(gcode, "totalLayer")? as usize)
}

fn header_f32(gcode: &str, key: &str) -> Result<f32> {
    archive::parse_f32(
        header_value(gcode, key)
            .ok_or_else(|| Error::Invalid(format!("missing printer ZIP setting {key}")))?,
        key,
    )
}

fn header_u32(gcode: &str, key: &str) -> Result<u32> {
    archive::parse_u32(
        header_value(gcode, key)
            .ok_or_else(|| Error::Invalid(format!("missing printer ZIP setting {key}")))?,
        key,
    )
}

#[derive(Clone, Copy)]
struct Move {
    z: f32,
    feed: f32,
    second_lift: bool,
    second_retract: bool,
}

fn parse_layers(
    gcode: &str,
    count: usize,
    bottom_layers: u32,
    bottom: LayerParams,
    normal: LayerParams,
) -> Result<Vec<(f32, LayerParams)>> {
    let mut output = Vec::with_capacity(count);
    let mut sections = gcode.split(";LAYER_START:");
    let _ = sections.next();
    for index in 0..count {
        let section = sections
            .next()
            .ok_or_else(|| Error::Invalid("printer ZIP run.gcode has too few layers".into()))?;
        let end = section
            .find(";LAYER_END")
            .ok_or_else(|| Error::Invalid("printer ZIP layer section is truncated".into()))?;
        let section = &section[..end];
        let mut params = if index < bottom_layers as usize {
            bottom
        } else {
            normal
        };
        let mut z = None;
        let mut moves = Vec::new();
        for line in section.lines() {
            if let Some(value) = line.strip_prefix(";PositionZ:") {
                z = Some(archive::parse_f32(value, "layer PositionZ")?);
            } else if let Some(command) = line.strip_prefix("G0 Z") {
                let mut parts = command.split_whitespace();
                let target = parts
                    .next()
                    .ok_or_else(|| Error::Invalid("printer ZIP move is missing Z".into()))?;
                let feed = parts
                    .next()
                    .and_then(|value| value.strip_prefix('F'))
                    .and_then(|value| value.split(';').next())
                    .ok_or_else(|| {
                        Error::Invalid("printer ZIP move is missing feed rate".into())
                    })?;
                moves.push(Move {
                    z: archive::parse_f32(target, "move Z")?,
                    feed: archive::parse_f32(feed, "move feed")?,
                    second_lift: line.contains("Z Lift (2)"),
                    second_retract: line.contains("Retract (2)"),
                });
            } else if let Some(value) = line.strip_prefix("M106 S") {
                let value = value
                    .split(';')
                    .next()
                    .ok_or_else(|| Error::Invalid("invalid printer ZIP PWM command".into()))?;
                let pwm = archive::parse_u32(value, "layer PWM")?;
                if pwm > 0 {
                    params.light_pwm = u16::try_from(pwm)
                        .ok()
                        .filter(|pwm| *pwm <= 255)
                        .ok_or_else(|| {
                            Error::Invalid("printer ZIP layer PWM exceeds 255".into())
                        })?;
                }
            } else if let Some(value) = line.strip_prefix("G4 P") {
                let milliseconds = archive::parse_u32(
                    value
                        .split(';')
                        .next()
                        .ok_or_else(|| Error::Invalid("invalid printer ZIP delay".into()))?,
                    "layer delay",
                )?;
                let seconds = milliseconds as f32 / 1000.0;
                if line.contains("Wait after lift") {
                    params.rest_after_lift_s = seconds;
                } else if line.contains("Wait before cure") {
                    params.light_off_delay_s = seconds;
                } else if line.contains("Cure time") {
                    params.exposure_s = seconds;
                } else if line.contains("Wait after cure") {
                    params.rest_before_lift_s = seconds;
                }
            }
        }
        let z = z.ok_or_else(|| Error::Invalid("printer ZIP layer PositionZ is missing".into()))?;
        if moves.is_empty() {
            return Err(Error::Invalid("printer ZIP layer has no Z moves".into()));
        }
        let first = moves[0];
        params.lift_height_mm = first.z - z;
        params.lift_speed_mm_min = first.feed;
        params.lift_height_2_mm = 0.0;
        params.retract_height_2_mm = 0.0;
        for movement in &moves[1..] {
            if movement.second_lift {
                params.lift_height_2_mm = movement.z - first.z;
                params.lift_speed_2_mm_min = movement.feed;
            } else if movement.second_retract {
                params.retract_height_2_mm = movement.z - z;
                params.retract_speed_2_mm_min = movement.feed;
            } else {
                params.retract_speed_mm_min = movement.feed;
            }
        }
        if moves.len() == 1 {
            return Err(Error::Invalid(
                "printer ZIP layer has no retract move".into(),
            ));
        }
        output.push((z, params));
    }
    if sections.next().is_some() {
        return Err(Error::Invalid(
            "printer ZIP run.gcode has extra layers".into(),
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipArchive, ZipWriter};

    fn sample_job(resolution: (u32, u32)) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            rest_before_lift_s: 0.25,
            rest_after_lift_s: 0.75,
            lift_height_2_mm: 1.0,
            lift_speed_2_mm_min: 30.0,
            retract_height_2_mm: 0.5,
            retract_speed_2_mm_min: 15.0,
            light_pwm: 200,
        };
        let bottom = LayerParams {
            exposure_s: 20.0,
            lift_height_mm: 5.0,
            lift_speed_mm_min: 50.0,
            light_off_delay_s: 1.0,
            light_pwm: 220,
            ..normal
        };
        let pixel_count = (resolution.0 * resolution.1) as usize;
        let first: Vec<u8> = (0..pixel_count).map(|index| (index % 256) as u8).collect();
        let mut second = vec![0; pixel_count];
        for (index, pixel) in second.iter_mut().enumerate() {
            if index % 7 < 3 {
                *pixel = 255 - (index % 256) as u8;
            }
        }
        PrintJob {
            machine_name: "Archive test".into(),
            resolution,
            display_mm: (resolution.0 as f32 * 0.05, resolution.1 as f32 * 0.05),
            machine_z_mm: 200.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 4,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![
                Layer {
                    image: LayerImage {
                        width: resolution.0,
                        height: resolution.1,
                        pixels: first.into(),
                    },
                    z_mm: 0.05,
                    params: bottom,
                },
                Layer {
                    image: LayerImage {
                        width: resolution.0,
                        height: resolution.1,
                        pixels: second.into(),
                    },
                    z_mm: 0.1,
                    params: normal,
                },
            ],
        }
    }

    fn entry(archive: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    }

    fn replace_entry(data: &[u8], target: &str, replacement: &[u8]) -> Vec<u8> {
        let mut input = ZipArchive::new(Cursor::new(data)).unwrap();
        let mut entries = Vec::new();
        for index in 0..input.len() {
            let mut entry = input.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            if name == target {
                bytes = replacement.to_vec();
            }
            entries.push((name, bytes));
        }
        let mut output = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            output
                .start_file(
                    name,
                    SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
                )
                .unwrap();
            output.write_all(&bytes).unwrap();
        }
        output.finish().unwrap().into_inner()
    }

    #[test]
    fn all_nine_machine_selectors_choose_the_required_variant() {
        let expected = [
            ("phrozen-shuffle-4k", ZipMachine::PhrozenShuffle4K, false),
            (
                "phrozen-shuffle-lite",
                ZipMachine::PhrozenShuffleLite,
                false,
            ),
            ("phrozen-shuffle", ZipMachine::PhrozenShuffle, false),
            ("phrozen-sonic-xl-4k", ZipMachine::PhrozenSonicXl4K, false),
            ("phrozen-sonic", ZipMachine::PhrozenSonic, false),
            ("phrozen-transform", ZipMachine::PhrozenTransform, false),
            ("wanhao-d7", ZipMachine::WanhaoD7, true),
            ("wanhao-d8", ZipMachine::WanhaoD8, true),
            ("zortrax-inkspire", ZipMachine::ZortraxInkspire, true),
        ];
        assert_eq!(MACHINES.len(), expected.len());
        for (id, machine, has_gcode) in expected {
            assert_eq!(ZipMachine::from_printer_id(id), Some(machine));
            assert_eq!(machine.printer_id(), id);
            assert_eq!(machine.has_gcode(), has_gcode);
            let job = sample_job((12, 8));
            let bytes = write(&job, machine).unwrap();
            let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
            assert_eq!(archive.by_name(GCODE_FILE).is_ok(), has_gcode);
            assert!(archive.by_name("preview.png").is_ok());
            assert!(archive.by_name("preview_cropping.png").is_ok());
            assert!(archive.by_name("1.png").is_ok());
            assert!(archive.by_name("2.png").is_ok());
            let decoded = read(&bytes, machine).unwrap();
            assert_eq!(decoded.resolution, job.resolution);
            assert_eq!(decoded.layers.len(), 2);
            for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
                assert_eq!(actual.image.pixels, expected.image.pixels);
            }
        }
        assert_eq!(ZipMachine::from_printer_id("phrozen-sonic-mini"), None);
    }

    #[test]
    fn all_twelve_carima_profiles_round_trip_gcode_zip_archives() {
        assert_eq!(CARIMA_MACHINES.len(), 12);
        for profile in CARIMA_MACHINES {
            let machine = ZipMachine::from_printer_id(profile.id).unwrap();
            assert_eq!(machine, ZipMachine::Carima(profile));
            assert!(machine.has_gcode());
            assert!(machine.is_carima());
            let job = sample_job((12, 8));
            let bytes = write(&job, machine).unwrap();
            let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
            for name in [
                "preview.png",
                "preview_cropping.png",
                "1.png",
                "2.png",
                GCODE_FILE,
            ] {
                assert!(archive.by_name(name).is_ok(), "{}: {name}", profile.id);
            }
            let gcode = String::from_utf8(entry(&mut archive, GCODE_FILE)).unwrap();
            assert!(gcode.contains(&format!(";machineType:{}", profile.name)));
            let decoded = read(&bytes, machine).unwrap();
            assert_eq!(decoded.machine_name, profile.name);
            assert_eq!(decoded.layers.len(), job.layers.len());
            assert_eq!(decoded.layers[1].params, job.normal);
            for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
                assert_eq!(actual.image.pixels, expected.image.pixels, "{}", profile.id);
            }
        }
    }

    #[test]
    fn run_gcode_contains_native_header_images_and_motion() {
        let job = sample_job((12, 8));
        let bytes = write(&job, ZipMachine::WanhaoD7).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let gcode = String::from_utf8(entry(&mut archive, GCODE_FILE)).unwrap();
        assert!(gcode.contains(";machineType:WanHao D7"));
        assert!(gcode.contains(";resolutionX:12"));
        assert!(gcode.contains(";totalLayer:2"));
        assert!(gcode.contains(";bottomLayerCount:1"));
        assert!(gcode.contains("M6054 \"1.png\";Show image"));
        assert!(gcode.contains("G90;Absolute positioning"));
        assert!(gcode.contains("G4 P2500;Cure time/delay"));
        assert_eq!(
            archive::png_dimensions(&entry(&mut archive, "1.png")).unwrap(),
            (12, 8)
        );
        assert_eq!(
            archive::png_dimensions(&entry(&mut archive, "preview.png")).unwrap(),
            LARGE_PREVIEW
        );
        assert_eq!(
            archive::png_dimensions(&entry(&mut archive, "preview_cropping.png")).unwrap(),
            SMALL_PREVIEW
        );
    }

    #[test]
    fn gcode_variant_roundtrips_global_and_per_layer_settings() {
        let job = sample_job((12, 8));
        let bytes = write(&job, ZipMachine::ZortraxInkspire).unwrap();
        let decoded = read(&bytes, ZipMachine::ZortraxInkspire).unwrap();
        assert_eq!(decoded.machine_name, "Zortrax Inkspire");
        assert_eq!(decoded.display_mm, job.display_mm);
        assert_eq!(decoded.machine_z_mm, job.machine_z_mm);
        assert_eq!(decoded.bottom_layers, 1);
        assert_eq!(decoded.anti_alias_level, 4);
        assert_eq!(decoded.normal.exposure_s, 2.5);
        assert_eq!(decoded.bottom.exposure_s, 20.0);
        assert_eq!(decoded.layers[0].params.exposure_s, 20.0);
        let params = decoded.layers[1].params;
        assert_eq!(params, job.normal);
        assert_eq!(decoded.layers[1].z_mm, 0.1);
    }

    #[test]
    fn phz_variant_has_no_manifest_or_gcode() {
        let bytes = write(&sample_job((12, 8)), ZipMachine::PhrozenShuffle4K).unwrap();
        let archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let names: Vec<_> = archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        assert_eq!(
            names,
            ["preview.png", "preview_cropping.png", "1.png", "2.png"]
        );
    }

    #[test]
    fn native_resolution_layer_is_not_scaled() {
        let mut job = sample_job((1080, 1920));
        job.layers.truncate(1);
        job.bottom_layers = 0;
        let bytes = write(&job, ZipMachine::PhrozenSonic).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
        let png = entry(&mut archive, "1.png");
        assert_eq!(archive::png_dimensions(&png).unwrap(), (1080, 1920));
        let decoded = read(&bytes, ZipMachine::PhrozenSonic).unwrap();
        assert_eq!(decoded.resolution, (1080, 1920));
        assert_eq!(decoded.layers[0].image.pixels, job.layers[0].image.pixels);
    }

    #[test]
    fn rejects_zero_layers_overflow_truncation_and_bad_png() {
        let mut job = sample_job((12, 8));
        job.layers.clear();
        assert!(write(&job, ZipMachine::WanhaoD7).is_err());

        let mut job = sample_job((12, 8));
        job.resolution = (u32::MAX, 2);
        job.layers[0].image.width = u32::MAX;
        job.layers[0].image.height = 2;
        job.layers[0].image.pixels = Vec::<u8>::new().into();
        assert!(write(&job, ZipMachine::PhrozenShuffle).is_err());

        let bytes = write(&sample_job((12, 8)), ZipMachine::WanhaoD8).unwrap();
        assert!(read(&bytes[..bytes.len() - 12], ZipMachine::WanhaoD8).is_err());
        let malformed = replace_entry(&bytes, "1.png", b"\x89PNG\r\n\x1a\ntruncated");
        assert!(read(&malformed, ZipMachine::WanhaoD8).is_err());

        let wrong_size = archive::encode_png(2, 2, png::ColorType::Grayscale, &[0; 4]).unwrap();
        let malformed = replace_entry(&bytes, "1.png", &wrong_size);
        assert!(read(&malformed, ZipMachine::WanhaoD8).is_err());
    }
}
