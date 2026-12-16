//! CWS archives for Carima and Nova3D printers.
//!
//! NovaMaker output uses grayscale PNGs and `slice.conf`. Whale2 packs each
//! group of three grayscale pixels into one RGB pixel. Carima LM1 uses an XML
//! manifest, an XML slicing profile, and opaque RGBA layer images.

use crate::archive;
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, PrinterDatabase, Result};
use std::io::Cursor;
use zip::ZipWriter;

const PREFIX: &str = "Lumislice";
const LAYER_DIGITS: usize = 5;
const MAX_CONFIG_BYTES: usize = 16 * 1024 * 1024;
const MAX_GCODE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CwsMachine {
    CarimaLm1,
    Nova3DBene6,
    Nova3DWhale2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CwsEncoding {
    NovaMaker,
    PackedRgb,
    Xml,
}

pub const MACHINES: &[CwsMachine] = &[
    CwsMachine::CarimaLm1,
    CwsMachine::Nova3DBene6,
    CwsMachine::Nova3DWhale2,
];

impl CwsMachine {
    pub fn from_printer_id(id: &str) -> Option<Self> {
        MACHINES
            .iter()
            .copied()
            .find(|machine| machine.printer_id() == id)
    }

    pub const fn printer_id(self) -> &'static str {
        match self {
            Self::CarimaLm1 => "carima-lm1",
            Self::Nova3DBene6 => "nova3d-bene6",
            Self::Nova3DWhale2 => "nova3d-whale2",
        }
    }

    pub const fn machine_name(self) -> &'static str {
        match self {
            Self::CarimaLm1 => "Carima LM1",
            Self::Nova3DBene6 => "Nova3D Bene6",
            Self::Nova3DWhale2 => "Nova3D Whale2",
        }
    }

    pub const fn encoding(self) -> CwsEncoding {
        match self {
            Self::CarimaLm1 => CwsEncoding::Xml,
            Self::Nova3DBene6 => CwsEncoding::NovaMaker,
            Self::Nova3DWhale2 => CwsEncoding::PackedRgb,
        }
    }

    pub const fn extension(self) -> &'static str {
        match self.encoding() {
            CwsEncoding::NovaMaker => "cws",
            CwsEncoding::PackedRgb => "rgb.cws",
            CwsEncoding::Xml => "xml.cws",
        }
    }
}

pub fn write(job: &PrintJob, machine: CwsMachine) -> Result<Vec<u8>> {
    let expected_pixels = archive::validate_job(job, "CWS")?;
    u16::try_from(job.resolution.0)
        .and_then(|_| u16::try_from(job.resolution.1))
        .map_err(|_| Error::Invalid("CWS resolution exceeds u16::MAX".into()))?;
    let bottom_layers = u16::try_from(job.bottom_layers)
        .map_err(|_| Error::Invalid("CWS bottom-layer count exceeds u16::MAX".into()))?;
    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(Error::Invalid(
            "CWS anti-alias level must be in 1..=16".into(),
        ));
    }
    checked_pwm(job.normal.light_pwm)?;
    checked_pwm(job.bottom.light_pwm)?;
    archive::milliseconds(job.normal.exposure_s, "normal exposure")?;
    archive::milliseconds(job.bottom.exposure_s, "bottom exposure")?;
    archive::milliseconds(job.normal.light_off_delay_s, "light-off delay")?;

    if machine.encoding() == CwsEncoding::PackedRgb && job.resolution.0 % 3 != 0 {
        return Err(Error::Invalid(
            "packed RGB CWS horizontal resolution must be divisible by three".into(),
        ));
    }

    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    if machine.encoding() == CwsEncoding::Xml {
        archive::add_entry(
            &mut output,
            "manifest.xml",
            &manifest_xml(job.layers.len())?.into_bytes(),
        )?;
        archive::add_entry(
            &mut output,
            &format!("{PREFIX}.slicing"),
            &slicing_xml(job, bottom_layers)?.into_bytes(),
        )?;
    } else {
        archive::add_entry(
            &mut output,
            "slice.conf",
            &slice_conf(job, bottom_layers)?.into_bytes(),
        )?;
    }
    archive::add_entry(
        &mut output,
        &format!("{PREFIX}.gcode"),
        &gcode(job, bottom_layers)?.into_bytes(),
    )?;

    for (index, layer) in job.layers.iter().enumerate() {
        let pixels = layer.image.pixels.to_vec();
        let png = match machine.encoding() {
            CwsEncoding::NovaMaker => archive::encode_png(
                job.resolution.0,
                job.resolution.1,
                png::ColorType::Grayscale,
                &pixels,
            )?,
            CwsEncoding::PackedRgb => {
                let packed = pack_rgb(&pixels);
                archive::encode_png(
                    job.resolution.0 / 3,
                    job.resolution.1,
                    png::ColorType::Rgb,
                    &packed,
                )?
            }
            CwsEncoding::Xml => {
                let mut rgba = Vec::with_capacity(
                    expected_pixels
                        .checked_mul(4)
                        .ok_or_else(|| Error::Invalid("CWS RGBA size overflow".into()))?,
                );
                for pixel in pixels {
                    rgba.extend_from_slice(&[pixel, pixel, pixel, 255]);
                }
                archive::encode_png(
                    job.resolution.0,
                    job.resolution.1,
                    png::ColorType::Rgba,
                    &rgba,
                )?
            }
        };
        archive::add_entry(&mut output, &layer_name(index), &png)?;
    }
    archive::finish_archive(output, "CWS")
}

pub fn read(data: &[u8], machine: CwsMachine) -> Result<PrintJob> {
    let mut input = archive::open_archive(data, "CWS")?;
    let config = if machine.encoding() == CwsEncoding::Xml {
        let manifest = archive::read_entry(&mut input, "manifest.xml", MAX_CONFIG_BYTES, "CWS")?;
        let manifest = String::from_utf8(manifest)
            .map_err(|_| Error::Invalid("CWS manifest.xml is not UTF-8".into()))?;
        let slicing_name = manifest_slice_profile(&manifest)?;
        let slicing = archive::read_entry(&mut input, &slicing_name, MAX_CONFIG_BYTES, "CWS")?;
        let slicing = String::from_utf8(slicing)
            .map_err(|_| Error::Invalid("CWS slicing profile is not UTF-8".into()))?;
        for tag in ["XResolution", "YResolution", "LiftDistance"] {
            xml_value(&slicing, tag)
                .ok_or_else(|| Error::Invalid(format!("CWS XML setting {tag} is missing")))?;
        }
        Some((manifest, slicing))
    } else {
        let bytes = archive::read_entry(&mut input, "slice.conf", MAX_CONFIG_BYTES, "CWS")?;
        let text = String::from_utf8(bytes)
            .map_err(|_| Error::Invalid("CWS slice.conf is not UTF-8".into()))?;
        for key in [
            "xres",
            "yres",
            "thickness",
            "layers_num",
            "head_layers_num",
            "layers_expo_ms",
            "head_layers_expo_ms",
            "wait_before_expo_ms",
            "lift_distance",
            "lift_up_speed",
            "lift_down_speed",
        ] {
            config_value(&text, key)
                .ok_or_else(|| Error::Invalid(format!("CWS setting {key} is missing")))?;
        }
        Some((text, String::new()))
    };

    let mut gcode_name = None;
    for name in input.file_names() {
        let name =
            name.map_err(|error| Error::Invalid(format!("invalid CWS entry name: {error}")))?;
        if name.ends_with(".gcode") {
            gcode_name = Some(name.into_owned());
            break;
        }
    }
    let gcode_name =
        gcode_name.ok_or_else(|| Error::Invalid("CWS G-code entry is missing".into()))?;
    let gcode = archive::read_entry(&mut input, &gcode_name, MAX_GCODE_BYTES, "CWS")?;
    let gcode =
        String::from_utf8(gcode).map_err(|_| Error::Invalid("CWS G-code is not UTF-8".into()))?;
    let mut job = machine_job(machine)?;
    read_output_settings(&gcode, &mut job)?;
    if let Some((config, slicing)) = &config {
        if machine.encoding() == CwsEncoding::Xml {
            let xml_resolution = (
                xml_u32(slicing, "XResolution")?,
                xml_u32(slicing, "YResolution")?,
            );
            if xml_resolution != job.resolution {
                return Err(Error::Invalid(
                    "CWS XML and G-code resolutions do not match".into(),
                ));
            }
        } else {
            let config_resolution = (config_u32(config, "xres")?, config_u32(config, "yres")?);
            if config_resolution != job.resolution {
                return Err(Error::Invalid(
                    "CWS slice.conf and G-code resolutions do not match".into(),
                ));
            }
            job.layer_height_mm = config_f32(config, "thickness")?;
            job.bottom_layers = config_u32(config, "head_layers_num")?;
            job.normal.exposure_s = config_u32(config, "layers_expo_ms")? as f32 / 1000.0;
            job.bottom.exposure_s = config_u32(config, "head_layers_expo_ms")? as f32 / 1000.0;
            job.normal.light_off_delay_s =
                config_u32(config, "wait_before_expo_ms")? as f32 / 1000.0;
            job.normal.lift_height_mm = config_f32(config, "lift_distance")?;
            job.normal.lift_speed_mm_min = config_f32(config, "lift_up_speed")?;
            job.normal.retract_speed_mm_min = config_f32(config, "lift_down_speed")?;
            job.bottom.lift_height_mm = job.normal.lift_height_mm;
            job.bottom.lift_speed_mm_min = job.normal.lift_speed_mm_min;
            job.bottom.retract_speed_mm_min = job.normal.retract_speed_mm_min;
        }
    }

    let count = output_u32(&gcode, "Number of Slices")? as usize;
    archive::checked_layer_count(count, input.len(), "CWS")?;
    let names = if machine.encoding() == CwsEncoding::Xml {
        manifest_layers(&config.as_ref().expect("XML config").0, count)?
    } else {
        discover_layers(&input, count)?
    };
    let layer_settings = parse_layers(&gcode, count, job.bottom_layers, job.bottom, job.normal)?;
    let expected_pixels = job
        .resolution
        .0
        .checked_mul(job.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("CWS resolution overflows pixel count".into()))?;
    job.layers = Vec::with_capacity(count);
    for (index, name) in names.iter().enumerate() {
        let max_size = expected_pixels
            .checked_mul(16)
            .and_then(|size| size.checked_add(1024 * 1024))
            .map(|size| size.min(1024 * 1024 * 1024))
            .ok_or_else(|| Error::Invalid("CWS PNG size limit overflow".into()))?;
        let bytes = archive::read_entry(&mut input, name, max_size, "CWS")?;
        let decoded = archive::decode_png(&bytes, expected_pixels)?;
        let pixels = match machine.encoding() {
            CwsEncoding::PackedRgb => unpack_rgb(decoded, job.resolution, expected_pixels)?,
            CwsEncoding::NovaMaker | CwsEncoding::Xml => {
                archive::gray_pixels(decoded, expected_pixels)?
            }
        };
        let (z_mm, params) = layer_settings[index];
        job.layers.push(Layer {
            image: LayerImage {
                width: job.resolution.0,
                height: job.resolution.1,
                pixels: pixels.into(),
            },
            z_mm,
            params,
        });
    }
    Ok(job)
}

pub fn read_auto(data: &[u8]) -> Result<PrintJob> {
    let mut input = archive::open_archive(data, "CWS")?;
    let is_xml = input
        .file_names()
        .any(|name| name.is_ok_and(|name| name == "manifest.xml"));
    let machine = if is_xml {
        CwsMachine::CarimaLm1
    } else {
        let bytes = archive::read_entry(&mut input, "slice.conf", MAX_CONFIG_BYTES, "CWS")?;
        let config = String::from_utf8(bytes)
            .map_err(|_| Error::Invalid("CWS slice.conf is not UTF-8".into()))?;
        let resolution = (config_u32(&config, "xres")?, config_u32(&config, "yres")?);
        let database = PrinterDatabase::built_in()?;
        MACHINES
            .iter()
            .copied()
            .find(|machine| {
                *machine != CwsMachine::CarimaLm1
                    && database.get(machine.printer_id()).is_some_and(|printer| {
                        (printer.resolution_x, printer.resolution_y) == resolution
                    })
            })
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "CWS resolution {}x{} does not identify a supported machine",
                    resolution.0, resolution.1
                ))
            })?
    };
    read(data, machine)
}

fn layer_name(index: usize) -> String {
    format!("{PREFIX}{index:0LAYER_DIGITS$}.png")
}

fn checked_pwm(value: u16) -> Result<u8> {
    u8::try_from(value).map_err(|_| Error::Invalid("CWS light PWM exceeds 255".into()))
}

fn pack_rgb(pixels: &[u8]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(pixels.len());
    for pixel in pixels.chunks_exact(3) {
        packed.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    packed
}

fn unpack_rgb(
    decoded: archive::DecodedPng,
    resolution: (u32, u32),
    expected_pixels: usize,
) -> Result<Vec<u8>> {
    if decoded.color != png::ColorType::Rgb
        || decoded.width != resolution.0 / 3
        || decoded.height != resolution.1
        || decoded.pixels.len() != expected_pixels
    {
        return Err(Error::Invalid(
            "packed RGB CWS layer dimensions do not match the machine resolution".into(),
        ));
    }
    let mut pixels = Vec::with_capacity(expected_pixels);
    for pixel in decoded.pixels.chunks_exact(3) {
        pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    Ok(pixels)
}

fn machine_job(machine: CwsMachine) -> Result<PrintJob> {
    let database = PrinterDatabase::built_in()?;
    let printer = database
        .get(machine.printer_id())
        .ok_or_else(|| Error::Invalid("CWS machine profile is unavailable".into()))?;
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
    Ok(PrintJob {
        machine_name: machine.machine_name().into(),
        resolution: (printer.resolution_x, printer.resolution_y),
        display_mm: (printer.display_mm_x, printer.display_mm_y),
        machine_z_mm: printer.build_height_mm,
        layer_height_mm: printer.defaults.default_layer_height_mm.unwrap_or(0.05),
        bottom_layers: printer.defaults.default_bottom_layers.unwrap_or(4),
        bottom: LayerParams {
            exposure_s: printer.defaults.default_bottom_exposure_s.unwrap_or(30.0),
            ..normal
        },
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

fn slice_conf(job: &PrintJob, bottom_layers: u16) -> Result<String> {
    let normal_ms = archive::milliseconds(job.normal.exposure_s, "normal exposure")?;
    let bottom_ms = archive::milliseconds(job.bottom.exposure_s, "bottom exposure")?;
    let wait_ms = archive::milliseconds(job.normal.light_off_delay_s, "light-off delay")?;
    Ok(format!(
        "# Lumislice {}\n# conf version 1.0\n\nxppm                    = {}\nyppm                    = {}\nxres                    = {}\nyres                    = {}\nthickness               = {}\nlayers_num              = {}\nhead_layers_num         = {bottom_layers}\nlayers_expo_ms          = {normal_ms}\nhead_layers_expo_ms     = {bottom_ms}\nwait_before_expo_ms     = {wait_ms}\nlift_distance           = {}\nlift_up_speed           = {}\nlift_down_speed         = {}\nlift_when_finished      = 80\n",
        env!("CARGO_PKG_VERSION"),
        job.resolution.0 as f32 / job.display_mm.0,
        job.resolution.1 as f32 / job.display_mm.1,
        job.resolution.0,
        job.resolution.1,
        job.layer_height_mm,
        job.layers.len(),
        job.normal.lift_height_mm,
        job.normal.lift_speed_mm_min,
        job.normal.retract_speed_mm_min
    ))
}

fn manifest_xml(count: usize) -> Result<String> {
    let mut slices = String::new();
    for index in 0..count {
        slices.push_str(&format!(
            "    <Slice><name>{}</name></Slice>\n",
            layer_name(index)
        ));
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<manifest FileVersion=\"1\">\n  <Slices>\n{slices}  </Slices>\n  <SliceProfile><name>{PREFIX}.slicing</name></SliceProfile>\n  <GCode><name>{PREFIX}.gcode</name></GCode>\n</manifest>\n"
    ))
}

fn slicing_xml(job: &PrintJob, bottom_layers: u16) -> Result<String> {
    let normal_ms = archive::milliseconds(job.normal.exposure_s, "normal exposure")?;
    let bottom_ms = archive::milliseconds(job.bottom.exposure_s, "bottom exposure")?;
    let price_per_litre = job.resin_cost_per_kg * job.resin_density_g_ml;
    let fields = format!(
        "  <DotsPermmX>{}</DotsPermmX>\n  <DotsPermmY>{}</DotsPermmY>\n  <XResolution>{}</XResolution>\n  <YResolution>{}</YResolution>\n  <BlankTime>0</BlankTime>\n  <TopTime>0</TopTime>\n  <PlatformTemp>75</PlatformTemp>\n  <ExportSVG>0</ExportSVG>\n  <Export>False</Export>\n  <ExportPNG>False</ExportPNG>\n  <CalcSliceSize>False</CalcSliceSize>\n  <XOffset>0</XOffset>\n  <YOffset>0</YOffset>\n  <Direction>Bottom_Up</Direction>\n  <LiftDistance>{}</LiftDistance>\n  <SlideTiltValue>0</SlideTiltValue>\n  <SettleTime>1600</SettleTime>\n  <AntiAliasing>{}</AntiAliasing>\n  <UseMainLiftGCode>False</UseMainLiftGCode>\n  <AntiAliasingValue>{}</AntiAliasingValue>\n  <LiftFeedRate>{}</LiftFeedRate>\n  <BottomLiftFeedRate>{}</BottomLiftFeedRate>\n  <LiftRetractRate>{}</LiftRetractRate>\n  <ExportOption>ZIP</ExportOption>\n  <RenderOutlines>False</RenderOutlines>\n  <OutlineWidth_Inset>2</OutlineWidth_Inset>\n  <OutlineWidth_Outset>0</OutlineWidth_Outset>\n  <FlipX>True</FlipX>\n  <FlipY>False</FlipY>\n  <ExportPreview>None</ExportPreview>\n  <UseMask>False</UseMask>\n  <MaskFilename>False</MaskFilename>\n",
        job.resolution.0 as f32 / job.display_mm.0,
        job.resolution.1 as f32 / job.display_mm.1,
        job.resolution.0,
        job.resolution.1,
        job.normal.lift_height_mm,
        if job.anti_alias_level > 1 { "True" } else { "False" },
        job.anti_alias_level,
        job.normal.lift_speed_mm_min,
        job.bottom.lift_speed_mm_min,
        job.normal.retract_speed_mm_min,
    );
    let templates = "  <GCodeHeader>;********** Header Start ********&#13;&#10;G21 ; Set units to be mm&#13;&#10;G91 ; Relative Positioning&#13;&#10;M17 ; Enable motors&#13;&#10;; G28 Z ; Auto-home on print - commented by default</GCodeHeader>\n  <GCodeFooter>;********** Footer ********&#13;&#10;@cmdCloseShutter ; UV off&#13;&#10;G4 P0 ; wait for last lift to complete&#13;&#10;G1 Z40.0 F150.0 ; lift model clear of resin&#13;&#10;G4 P0 ; sync&#13;&#10;M18 ; Disable Motors&#13;&#10;;&lt;Completed&gt;</GCodeFooter>\n  <GCodeLift>;********** Lift Sequence %d$CURSLICE ********&#13;&#10;G1 Z($ZLiftDist * $ZDir) F{$CURSLICE &lt; $NumFirstLayers?$ZBottomLiftRate:$ZLiftRate}&#13;&#10;G4 P0 ; Wait for lift rise to complete&#13;&#10;G1 Z(($LayerThickness-$ZLiftDist) * $ZDir) F$ZRetractRate</GCodeLift>\n  <GCodeLayer>;********** Layer %d$CURSLICE ********&#13;&#10;;&lt;Slice&gt; %d$CURSLICE&#13;&#10;@cmdOpenShutter ; UV on&#13;&#10;;{$CURSLICE&lt;$NumFirstLayers?&lt;Delay&gt; %d$FirstLayerTime:&lt;Delay&gt; %d$LayerTime}&#13;&#10;@cmdCloseShutter ; UV off&#13;&#10;;&lt;Slice&gt; Blank&#13;&#10;;&lt;Delay&gt; %d$BlankTime</GCodeLayer>\n";
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<SliceBuildConfig FileVersion=\"2\">\n{fields}{templates}  <InkConfig>\n    <Name>default_resin</Name>\n    <SliceHeight>{}</SliceHeight>\n    <LayerTime>{normal_ms}</LayerTime>\n    <FirstLayerTime>{bottom_ms}</FirstLayerTime>\n    <NumberofBottomLayers>{bottom_layers}</NumberofBottomLayers>\n    <ResinPriceL>{price_per_litre}</ResinPriceL>\n  </InkConfig>\n  <SelectedInk>default_resin</SelectedInk>\n  <MinTestExposure>5000</MinTestExposure>\n  <TestExposureStep>100</TestExposureStep>\n</SliceBuildConfig>\n",
        job.layer_height_mm
    ))
}

fn gcode(job: &PrintJob, bottom_layers: u16) -> Result<String> {
    let normal_ms = archive::milliseconds(job.normal.exposure_s, "normal exposure")?;
    let bottom_ms = archive::milliseconds(job.bottom.exposure_s, "bottom exposure")?;
    let mut text = String::from(";(****Build and Slicing Parameters****)\n");
    let fields = vec![
        (
            "Pix per mm X",
            format!("{}", job.resolution.0 as f32 / job.display_mm.0),
        ),
        (
            "Pix per mm Y",
            format!("{}", job.resolution.1 as f32 / job.display_mm.1),
        ),
        ("X Resolution", job.resolution.0.to_string()),
        ("Y Resolution", job.resolution.1.to_string()),
        ("Layer Thickness", job.layer_height_mm.to_string()),
        ("Layer Time", normal_ms.to_string()),
        ("Render Outlines", "False".into()),
        ("Outline Width Inset", "2".into()),
        ("Outline Width Outset", "0".into()),
        ("Bottom Layers Time", bottom_ms.to_string()),
        ("Number of Bottom Layers", bottom_layers.to_string()),
        ("Blanking Layer Time", "0".into()),
        ("Build Direction", "Bottom_Up".into()),
        ("Lift Distance", job.normal.lift_height_mm.to_string()),
        ("Slide/Tilt Value", "0".into()),
        ("Use Mainlift GCode Tab", "False".into()),
        ("Settle Time", "1600".into()),
        (
            "Anti Aliasing",
            if job.anti_alias_level > 1 {
                "True"
            } else {
                "False"
            }
            .into(),
        ),
        ("Anti Aliasing Value", job.anti_alias_level.to_string()),
        ("Z Lift Feed Rate", job.normal.lift_speed_mm_min.to_string()),
        (
            "Z Bottom Lift Feed Rate",
            job.bottom.lift_speed_mm_min.to_string(),
        ),
        (
            "Z Lift Retract Rate",
            job.normal.retract_speed_mm_min.to_string(),
        ),
        ("Flip X", "True".into()),
        ("Flip Y", "False".into()),
    ];
    for (key, value) in fields {
        text.push_str(&format!(";({key} = {value})\n"));
    }
    text.push_str(&format!(";Number of Slices = {}\n", job.layers.len()));
    for (key, value) in [
        ("Platform X Size", job.display_mm.0.to_string()),
        ("Platform Y Size", job.display_mm.1.to_string()),
        ("Platform Z Size", job.machine_z_mm.to_string()),
        ("Max X Feedrate", "200".into()),
        ("Max Y Feedrate", "200".into()),
        ("Max Z Feedrate", "200".into()),
        ("Machine Type", "UV_LCD".into()),
        ("Bottom Layer Light PWM", job.bottom.light_pwm.to_string()),
        ("Layer Light PWM", job.normal.light_pwm.to_string()),
    ] {
        text.push_str(&format!(";({key} = {value})\n"));
    }
    text.push_str("\nG28 ;Auto Home\nG21 ;Set units to be mm\nG91 ;Relative Positioning\nM17 ;Enable motors\n<Slice> Blank\nM106 S0\n\n");
    let mut previous_z = 0.0_f32;
    for (index, layer) in job.layers.iter().enumerate() {
        let p = layer.params;
        let exposure_ms = archive::milliseconds(p.exposure_s, "layer exposure")?;
        let delay_ms = archive::milliseconds(p.light_off_delay_s, "layer light-off delay")?;
        let thickness = layer.height_mm(previous_z);
        let down = p.lift_height_mm + p.lift_height_2_mm - thickness;
        text.push_str(&format!(
            ";<Slice> {index}\nM106 S{}\n;<Delay> {exposure_ms}\nM106 S0\n;<Slice> Blank\n",
            p.light_pwm
        ));
        if p.rest_before_lift_s != 0.0 {
            text.push_str(&format!(
                "G4 P{};Wait after cure\n",
                archive::milliseconds(p.rest_before_lift_s, "wait after cure")?
            ));
        }
        text.push_str(&format!(
            "G1 Z{} F{}\n",
            p.lift_height_mm, p.lift_speed_mm_min
        ));
        if p.lift_height_2_mm != 0.0 {
            text.push_str(&format!(
                "G1 Z{} F{}\n",
                p.lift_height_2_mm, p.lift_speed_2_mm_min
            ));
        }
        text.push_str("G4 P0;Wait for lift\n");
        if p.retract_height_2_mm != 0.0 {
            text.push_str(&format!(
                "G1 Z{} F{}\n",
                -p.retract_height_2_mm, p.retract_speed_2_mm_min
            ));
        }
        text.push_str(&format!(
            "G1 Z{} F{}\n",
            -(down - p.retract_height_2_mm),
            p.retract_speed_mm_min
        ));
        if p.rest_after_lift_s != 0.0 {
            text.push_str(&format!(
                "G4 P{};Wait after lift\n",
                archive::milliseconds(p.rest_after_lift_s, "wait after lift")?
            ));
        }
        text.push_str(&format!(";<Delay> {delay_ms}\n\n"));
        previous_z = layer.z_mm;
    }
    text.push_str("M106 S0 ;UV off\nG1 Z80\nM18 ;Disable Motors\n;<Completed>\n");
    Ok(text)
}

fn output_value<'a>(gcode: &'a str, key: &str) -> Option<&'a str> {
    gcode.lines().find_map(|line| {
        let line = line.trim().strip_prefix(';')?;
        let line = line.strip_prefix('(').unwrap_or(line);
        let (name, value) = line.split_once('=')?;
        if name.trim() == key {
            Some(value.trim().trim_end_matches(')').trim())
        } else {
            None
        }
    })
}

fn output_f32(gcode: &str, key: &str) -> Result<f32> {
    archive::parse_f32(
        output_value(gcode, key)
            .ok_or_else(|| Error::Invalid(format!("missing CWS output setting {key}")))?,
        key,
    )
}

fn output_u32(gcode: &str, key: &str) -> Result<u32> {
    archive::parse_u32(
        output_value(gcode, key)
            .ok_or_else(|| Error::Invalid(format!("missing CWS output setting {key}")))?,
        key,
    )
}

fn read_output_settings(gcode: &str, job: &mut PrintJob) -> Result<()> {
    job.resolution = (
        output_u32(gcode, "X Resolution")?,
        output_u32(gcode, "Y Resolution")?,
    );
    job.resolution
        .0
        .checked_mul(job.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0 && *count <= 250_000_000)
        .ok_or_else(|| Error::Invalid("invalid CWS resolution".into()))?;
    job.layer_height_mm = output_f32(gcode, "Layer Thickness")?;
    job.normal.exposure_s = output_u32(gcode, "Layer Time")? as f32 / 1000.0;
    job.bottom.exposure_s = output_u32(gcode, "Bottom Layers Time")? as f32 / 1000.0;
    job.bottom_layers = output_u32(gcode, "Number of Bottom Layers")?;
    job.normal.lift_height_mm = output_f32(gcode, "Lift Distance")?;
    job.normal.lift_speed_mm_min = output_f32(gcode, "Z Lift Feed Rate")?;
    job.bottom.lift_speed_mm_min = output_f32(gcode, "Z Bottom Lift Feed Rate")?;
    job.normal.retract_speed_mm_min = output_f32(gcode, "Z Lift Retract Rate")?;
    job.bottom.lift_height_mm = job.normal.lift_height_mm;
    job.bottom.retract_speed_mm_min = job.normal.retract_speed_mm_min;
    job.anti_alias_level = output_u32(gcode, "Anti Aliasing Value")?;
    job.display_mm = (
        output_f32(gcode, "Platform X Size")?,
        output_f32(gcode, "Platform Y Size")?,
    );
    job.machine_z_mm = output_f32(gcode, "Platform Z Size")?;
    job.normal.light_pwm = u16::try_from(output_u32(gcode, "Layer Light PWM")?)
        .ok()
        .filter(|pwm| *pwm <= 255)
        .ok_or_else(|| Error::Invalid("CWS light PWM exceeds 255".into()))?;
    job.bottom.light_pwm = u16::try_from(output_u32(gcode, "Bottom Layer Light PWM")?)
        .ok()
        .filter(|pwm| *pwm <= 255)
        .ok_or_else(|| Error::Invalid("CWS light PWM exceeds 255".into()))?;
    Ok(())
}

fn config_value<'a>(config: &'a str, key: &str) -> Option<&'a str> {
    config.lines().find_map(|line| {
        let line = line.trim().strip_prefix("# ").unwrap_or(line.trim());
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then_some(value.trim())
    })
}

fn config_f32(config: &str, key: &str) -> Result<f32> {
    archive::parse_f32(
        config_value(config, key)
            .ok_or_else(|| Error::Invalid(format!("missing CWS setting {key}")))?,
        key,
    )
}

fn config_u32(config: &str, key: &str) -> Result<u32> {
    archive::parse_u32(
        config_value(config, key)
            .ok_or_else(|| Error::Invalid(format!("missing CWS setting {key}")))?,
        key,
    )
}

fn xml_value<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let start_tag = format!("<{tag}>");
    let end_tag = format!("</{tag}>");
    let start = xml.find(&start_tag)? + start_tag.len();
    let end = xml[start..].find(&end_tag)? + start;
    Some(xml[start..end].trim())
}

fn xml_u32(xml: &str, tag: &str) -> Result<u32> {
    archive::parse_u32(
        xml_value(xml, tag)
            .ok_or_else(|| Error::Invalid(format!("missing CWS XML setting {tag}")))?,
        tag,
    )
}

fn manifest_slice_profile(manifest: &str) -> Result<String> {
    let start = manifest
        .find("<SliceProfile>")
        .ok_or_else(|| Error::Invalid("CWS manifest SliceProfile is missing".into()))?;
    let end = manifest[start..]
        .find("</SliceProfile>")
        .map(|offset| start + offset)
        .ok_or_else(|| Error::Invalid("CWS manifest SliceProfile is truncated".into()))?;
    let name = xml_value(&manifest[start..end], "name")
        .ok_or_else(|| Error::Invalid("CWS slicing profile name is missing".into()))?;
    validate_entry_name(name)
}

fn manifest_layers(manifest: &str, count: usize) -> Result<Vec<String>> {
    let start = manifest
        .find("<Slices>")
        .ok_or_else(|| Error::Invalid("CWS manifest Slices is missing".into()))?;
    let end = manifest[start..]
        .find("</Slices>")
        .map(|offset| start + offset)
        .ok_or_else(|| Error::Invalid("CWS manifest Slices is truncated".into()))?;
    let mut section = &manifest[start..end];
    let mut names = Vec::with_capacity(count);
    while let Some(slice_start) = section.find("<Slice>") {
        section = &section[slice_start..];
        let slice_end = section
            .find("</Slice>")
            .ok_or_else(|| Error::Invalid("CWS manifest Slice is truncated".into()))?;
        let slice = &section[..slice_end];
        names.push(validate_entry_name(xml_value(slice, "name").ok_or_else(
            || Error::Invalid("CWS manifest layer name is missing".into()),
        )?)?);
        section = &section[slice_end + "</Slice>".len()..];
    }
    if names.len() != count {
        return Err(Error::Invalid(
            "CWS manifest layer count does not match G-code".into(),
        ));
    }
    Ok(names)
}

fn validate_entry_name(name: &str) -> Result<String> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.split('/').any(|part| part == "..")
    {
        return Err(Error::Invalid(
            "CWS manifest contains an unsafe entry name".into(),
        ));
    }
    Ok(name.into())
}

fn discover_layers(input: &zip::ZipArchive<Cursor<&[u8]>>, count: usize) -> Result<Vec<String>> {
    let mut layers = Vec::new();
    for name in input.file_names() {
        let name =
            name.map_err(|error| Error::Invalid(format!("invalid CWS entry name: {error}")))?;
        let name = name.as_ref();
        let Some(stem) = name.strip_suffix(".png") else {
            continue;
        };
        let digit_start = stem
            .rfind(|character: char| !character.is_ascii_digit())
            .map_or(0, |index| index + 1);
        if digit_start == stem.len() {
            continue;
        }
        let index = stem[digit_start..]
            .parse::<usize>()
            .map_err(|_| Error::Invalid("CWS layer index overflow".into()))?;
        layers.push((index, name.to_owned()));
    }
    layers.sort_by_key(|layer| layer.0);
    if layers.len() != count {
        return Err(Error::Invalid(
            "CWS layer count does not match G-code".into(),
        ));
    }
    for (expected, (actual, _)) in layers.iter().enumerate() {
        if *actual != expected {
            return Err(Error::Invalid(
                "CWS layer numbering is not contiguous".into(),
            ));
        }
    }
    Ok(layers.into_iter().map(|layer| layer.1).collect())
}

#[derive(Clone, Copy)]
struct RelativeMove {
    z: f32,
    feed: f32,
}

fn parse_layers(
    gcode: &str,
    count: usize,
    bottom_layers: u32,
    bottom: LayerParams,
    normal: LayerParams,
) -> Result<Vec<(f32, LayerParams)>> {
    let mut output = Vec::with_capacity(count);
    let mut previous_z = 0.0_f32;
    for index in 0..count {
        let marker = format!(";<Slice> {index}");
        let start = gcode
            .find(&marker)
            .ok_or_else(|| Error::Invalid(format!("CWS G-code layer {index} is missing")))?;
        let body = &gcode[start + marker.len()..];
        let end = if index + 1 < count {
            let next = format!(";<Slice> {}", index + 1);
            body.find(&next)
                .ok_or_else(|| Error::Invalid("CWS G-code layer sequence is truncated".into()))?
        } else {
            body.find("\nM106 S0 ;UV off")
                .ok_or_else(|| Error::Invalid("CWS G-code footer is missing".into()))?
        };
        let section = &body[..end];
        let mut params = if index < bottom_layers as usize {
            bottom
        } else {
            normal
        };
        let mut moves = Vec::new();
        let mut exposure_pending = false;
        let mut exposure_seen = false;
        for line in section.lines() {
            let line = line.trim();
            if let Some(value) = line.strip_prefix("M106 S") {
                let pwm =
                    archive::parse_u32(value.split(';').next().unwrap_or(value), "CWS layer PWM")?;
                if pwm > 0 {
                    params.light_pwm = u16::try_from(pwm)
                        .ok()
                        .filter(|pwm| *pwm <= 255)
                        .ok_or_else(|| Error::Invalid("CWS layer PWM exceeds 255".into()))?;
                    exposure_pending = true;
                }
            } else if let Some(value) = line.strip_prefix(";<Delay> ") {
                let delay = archive::parse_u32(value, "CWS layer delay")? as f32 / 1000.0;
                if exposure_pending {
                    params.exposure_s = delay;
                    exposure_pending = false;
                    exposure_seen = true;
                } else {
                    params.light_off_delay_s = delay;
                }
            } else if let Some(value) = line.strip_prefix("G1 Z") {
                let mut parts = value.split_whitespace();
                let z = parts
                    .next()
                    .ok_or_else(|| Error::Invalid("CWS move is missing Z".into()))?;
                let feed = parts
                    .next()
                    .and_then(|value| value.strip_prefix('F'))
                    .and_then(|value| value.split(';').next())
                    .ok_or_else(|| Error::Invalid("CWS move is missing feed rate".into()))?;
                moves.push(RelativeMove {
                    z: archive::parse_f32(z, "CWS move Z")?,
                    feed: archive::parse_f32(feed, "CWS move feed")?,
                });
            } else if let Some(value) = line.strip_prefix("G4 P") {
                let delay = archive::parse_u32(
                    value
                        .split(';')
                        .next()
                        .ok_or_else(|| Error::Invalid("invalid CWS wait".into()))?,
                    "CWS wait",
                )? as f32
                    / 1000.0;
                if line.contains("Wait after cure") {
                    params.rest_before_lift_s = delay;
                } else if line.contains("Wait after lift") {
                    params.rest_after_lift_s = delay;
                }
            }
        }
        if !exposure_seen || moves.len() < 2 {
            return Err(Error::Invalid(
                "CWS layer exposure or motion is missing".into(),
            ));
        }
        let up: f32 = moves
            .iter()
            .take_while(|movement| movement.z > 0.0)
            .map(|m| m.z)
            .sum();
        let down: f32 = moves
            .iter()
            .filter(|movement| movement.z < 0.0)
            .map(|m| m.z)
            .sum();
        let thickness = up + down;
        if !thickness.is_finite() || thickness < 0.0 {
            return Err(Error::Invalid("CWS layer has invalid thickness".into()));
        }
        let first = moves[0];
        params.lift_height_mm = first.z;
        params.lift_speed_mm_min = first.feed;
        params.lift_height_2_mm = 0.0;
        params.retract_height_2_mm = 0.0;
        let down_moves: Vec<_> = moves.iter().filter(|movement| movement.z < 0.0).collect();
        if moves.get(1).is_some_and(|movement| movement.z > 0.0) {
            params.lift_height_2_mm = moves[1].z;
            params.lift_speed_2_mm_min = moves[1].feed;
        }
        if down_moves.len() == 2 {
            params.retract_height_2_mm = -down_moves[0].z;
            params.retract_speed_2_mm_min = down_moves[0].feed;
        }
        params.retract_speed_mm_min = down_moves
            .last()
            .ok_or_else(|| Error::Invalid("CWS layer has no retract move".into()))?
            .feed;
        previous_z = ((previous_z + thickness) * 100_000.0).round() / 100_000.0;
        output.push((previous_z, params));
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
            machine_name: "CWS test".into(),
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
    fn machine_selection_covers_novamaker_rgb_and_xml() {
        let expected = [
            (
                "carima-lm1",
                CwsMachine::CarimaLm1,
                CwsEncoding::Xml,
                "xml.cws",
            ),
            (
                "nova3d-bene6",
                CwsMachine::Nova3DBene6,
                CwsEncoding::NovaMaker,
                "cws",
            ),
            (
                "nova3d-whale2",
                CwsMachine::Nova3DWhale2,
                CwsEncoding::PackedRgb,
                "rgb.cws",
            ),
        ];
        assert_eq!(MACHINES.len(), expected.len());
        for (id, machine, encoding, extension) in expected {
            assert_eq!(CwsMachine::from_printer_id(id), Some(machine));
            assert_eq!(machine.printer_id(), id);
            assert_eq!(machine.encoding(), encoding);
            assert_eq!(machine.extension(), extension);
            let job = sample_job((12, 8));
            let bytes = write(&job, machine).unwrap();
            let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
            assert!(archive.by_name("Lumislice.gcode").is_ok());
            assert_eq!(
                archive.by_name("slice.conf").is_ok(),
                encoding != CwsEncoding::Xml
            );
            assert_eq!(
                archive.by_name("manifest.xml").is_ok(),
                encoding == CwsEncoding::Xml
            );
            assert_eq!(
                archive.by_name("Lumislice.slicing").is_ok(),
                encoding == CwsEncoding::Xml
            );
            let png = entry(&mut archive, &layer_name(0));
            let decoded = archive::decode_png(&png, 96).unwrap();
            match encoding {
                CwsEncoding::NovaMaker => {
                    assert_eq!(decoded.color, png::ColorType::Grayscale);
                    assert_eq!((decoded.width, decoded.height), (12, 8));
                }
                CwsEncoding::PackedRgb => {
                    assert_eq!(decoded.color, png::ColorType::Rgb);
                    assert_eq!((decoded.width, decoded.height), (4, 8));
                }
                CwsEncoding::Xml => {
                    assert_eq!(decoded.color, png::ColorType::Rgba);
                    assert_eq!((decoded.width, decoded.height), (12, 8));
                }
            }
            let roundtrip = read(&bytes, machine).unwrap();
            assert_eq!(roundtrip.resolution, job.resolution);
            assert_eq!(roundtrip.layers.len(), 2);
            for (actual, expected) in roundtrip.layers.iter().zip(&job.layers) {
                assert_eq!(actual.image.pixels, expected.image.pixels);
            }
        }
        assert_eq!(CwsMachine::from_printer_id("nova3d-whale2-pro"), None);
    }

    #[test]
    fn novamaker_configuration_and_gcode_contain_print_settings() {
        let job = sample_job((12, 8));
        let bytes = write(&job, CwsMachine::Nova3DBene6).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let config = String::from_utf8(entry(&mut archive, "slice.conf")).unwrap();
        assert!(config.contains("xres                    = 12"));
        assert!(config.contains("layers_expo_ms          = 2500"));
        assert!(config.contains("head_layers_expo_ms     = 20000"));
        assert!(config.contains("wait_before_expo_ms     = 500"));
        let gcode = String::from_utf8(entry(&mut archive, "Lumislice.gcode")).unwrap();
        assert!(gcode.contains(";(X Resolution = 12)"));
        assert!(gcode.contains(";(Layer Time = 2500)"));
        assert!(gcode.contains(";Number of Slices = 2"));
        assert!(gcode.contains(";<Slice> 0\nM106 S220\n;<Delay> 20000"));
        assert!(gcode.contains("G91 ;Relative Positioning"));
    }

    #[test]
    fn xml_variant_contains_native_manifest_and_slicing_profile() {
        let job = sample_job((12, 8));
        let bytes = write(&job, CwsMachine::CarimaLm1).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let manifest = String::from_utf8(entry(&mut archive, "manifest.xml")).unwrap();
        assert!(manifest.contains("<manifest FileVersion=\"1\">"));
        assert!(manifest.contains("<name>Lumislice00000.png</name>"));
        assert!(manifest.contains("<name>Lumislice00001.png</name>"));
        assert!(manifest.contains("<SliceProfile><name>Lumislice.slicing</name></SliceProfile>"));
        let slicing = String::from_utf8(entry(&mut archive, "Lumislice.slicing")).unwrap();
        assert!(slicing.contains("<SliceBuildConfig FileVersion=\"2\">"));
        assert!(slicing.contains("<XResolution>12</XResolution>"));
        assert!(slicing.contains("<LayerTime>2500</LayerTime>"));
        assert!(slicing.contains("<FirstLayerTime>20000</FirstLayerTime>"));
        assert!(slicing.contains("<SelectedInk>default_resin</SelectedInk>"));
    }

    #[test]
    fn cws_roundtrip_preserves_extended_layer_motion() {
        for machine in MACHINES {
            let job = sample_job((12, 8));
            let bytes = write(&job, *machine).unwrap();
            let decoded = read(&bytes, *machine).unwrap();
            assert_eq!(decoded.machine_name, machine.machine_name());
            assert_eq!(decoded.display_mm, job.display_mm);
            assert_eq!(decoded.machine_z_mm, job.machine_z_mm);
            assert_eq!(decoded.bottom_layers, 1);
            assert_eq!(decoded.anti_alias_level, 4);
            assert_eq!(decoded.layers[0].z_mm, 0.05);
            assert_eq!(decoded.layers[1].z_mm, 0.1);
            assert_eq!(decoded.layers[0].params.exposure_s, 20.0);
            assert_eq!(decoded.layers[1].params, job.normal);
        }
    }

    #[test]
    fn packed_rgb_reverses_each_file_channel_triplet() {
        let pixels: Vec<u8> = (0..96).collect();
        let packed = pack_rgb(&pixels);
        assert_eq!(&packed[..9], &[2, 1, 0, 5, 4, 3, 8, 7, 6]);
        let decoded = archive::DecodedPng {
            width: 4,
            height: 8,
            color: png::ColorType::Rgb,
            pixels: packed,
        };
        assert_eq!(unpack_rgb(decoded, (12, 8), 96).unwrap(), pixels);
    }

    #[test]
    fn whale2_native_resolution_packed_layer_roundtrips() {
        let mut job = sample_job((3840, 2400));
        job.layers.truncate(1);
        job.bottom_layers = 0;
        let bytes = write(&job, CwsMachine::Nova3DWhale2).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
        let png = entry(&mut archive, &layer_name(0));
        assert_eq!(archive::png_dimensions(&png).unwrap(), (1280, 2400));
        let decoded = read(&bytes, CwsMachine::Nova3DWhale2).unwrap();
        assert_eq!(decoded.resolution, (3840, 2400));
        assert_eq!(decoded.layers[0].image.pixels, job.layers[0].image.pixels);
    }

    #[test]
    fn rejects_zero_layers_overflow_bad_geometry_truncation_and_bad_png() {
        let mut job = sample_job((12, 8));
        job.layers.clear();
        assert!(write(&job, CwsMachine::Nova3DBene6).is_err());

        let mut job = sample_job((12, 8));
        job.resolution = (u32::MAX, 2);
        job.layers[0].image.width = u32::MAX;
        job.layers[0].image.height = 2;
        job.layers[0].image.pixels = Vec::<u8>::new().into();
        assert!(write(&job, CwsMachine::CarimaLm1).is_err());

        let job = sample_job((11, 8));
        assert!(write(&job, CwsMachine::Nova3DWhale2).is_err());

        let bytes = write(&sample_job((12, 8)), CwsMachine::Nova3DBene6).unwrap();
        assert!(read(&bytes[..bytes.len() - 12], CwsMachine::Nova3DBene6).is_err());
        assert!(read(&bytes, CwsMachine::CarimaLm1).is_err());
        let malformed = replace_entry(&bytes, &layer_name(0), b"\x89PNG\r\n\x1a\ntruncated");
        assert!(read(&malformed, CwsMachine::Nova3DBene6).is_err());

        let wrong_size = archive::encode_png(2, 2, png::ColorType::Grayscale, &[0; 4]).unwrap();
        let malformed = replace_entry(&bytes, &layer_name(0), &wrong_size);
        assert!(read(&malformed, CwsMachine::Nova3DBene6).is_err());
    }
}
