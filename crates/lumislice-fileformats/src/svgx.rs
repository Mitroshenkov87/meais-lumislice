//! Flashforge SVGX container with SVG path layers and BGR preview images.
//!
//! The 28-byte header points to two vertically flipped, uncompressed BGR
//! previews and a UTF-8 SVG document. Layer paths use millimetre coordinates
//! centered on the display. This writer represents each lit horizontal run as a
//! closed rectangle, preserving binary pixels without requiring anti-aliasing.

use crate::ctb::{project_preview, resin_estimates};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;

pub const IDENTIFIER: &[u8; 11] = b"DLP-II 1.1\n";
pub const RESOLUTION: (u32, u32) = (2560, 1600);
pub const DISPLAY_MM: (f32, f32) = (192.0, 120.0);
pub const BUILD_HEIGHT_MM: f32 = 200.0;
pub const SMALL_PREVIEW_SIZE: (u32, u32) = (128, 128);
pub const LARGE_PREVIEW_SIZE: (u32, u32) = (200, 240);

const HEADER_LEN: usize = 28;
const PREVIEW_HEADER_LEN: usize = 54;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("{name} exceeds u32::MAX")))
}

fn checked_pixel_count(dimensions: (u32, u32)) -> Result<usize> {
    let count = dimensions
        .0
        .checked_mul(dimensions.1)
        .filter(|count| *count > 0)
        .ok_or_else(|| invalid("SVGX image dimensions overflow or are zero"))?;
    usize::try_from(count).map_err(|_| invalid("SVGX image dimensions exceed usize"))
}

fn bgr_from_rgb565(pixels: &[u16], dimensions: (u32, u32)) -> Result<Vec<u8>> {
    let count = checked_pixel_count(dimensions)?;
    if pixels.len() != count {
        return Err(invalid(
            "SVGX preview pixel count does not match dimensions",
        ));
    }
    let width = dimensions.0 as usize;
    let height = dimensions.1 as usize;
    let mut bgr = Vec::with_capacity(
        count
            .checked_mul(3)
            .ok_or_else(|| invalid("SVGX preview byte count overflows usize"))?,
    );
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = pixels[y * width + x];
            let red = ((pixel >> 11) & 0x1F) as u8;
            let green = ((pixel >> 5) & 0x3F) as u8;
            let blue = (pixel & 0x1F) as u8;
            bgr.extend_from_slice(&[
                (blue << 3) | (blue >> 2),
                (green << 2) | (green >> 4),
                (red << 3) | (red >> 2),
            ]);
        }
    }
    Ok(bgr)
}

fn preview_block(pixels: &[u16], dimensions: (u32, u32)) -> Result<Vec<u8>> {
    let bgr = bgr_from_rgb565(pixels, dimensions)?;
    let data_size = as_u32(bgr.len(), "SVGX preview data")?;
    let table_size = as_u32(
        PREVIEW_HEADER_LEN
            .checked_add(bgr.len())
            .ok_or_else(|| invalid("SVGX preview size overflow"))?,
        "SVGX preview table",
    )?;
    let mut output = Vec::with_capacity(PREVIEW_HEADER_LEN + bgr.len());
    output.write_all(b"BM")?;
    for value in [
        table_size,
        0,
        54,
        40,
        dimensions.0,
        dimensions.1,
        0x18_0001,
        0,
        data_size,
        3780,
        3780,
        0,
        0,
    ] {
        output.write_all(&value.to_le_bytes())?;
    }
    output.write_all(&bgr)?;
    Ok(output)
}

fn validate_job(job: &PrintJob) -> Result<()> {
    if job.layers.is_empty() {
        return Err(invalid("SVGX output requires at least one layer"));
    }
    if job.anti_alias_level != 1 {
        return Err(invalid("SVGX supports anti-alias level 1 only"));
    }
    checked_pixel_count(job.resolution)?;
    if !job.display_mm.0.is_finite()
        || job.display_mm.0 <= 0.0
        || !job.display_mm.1.is_finite()
        || job.display_mm.1 <= 0.0
        || !job.machine_z_mm.is_finite()
        || job.machine_z_mm <= 0.0
        || !job.layer_height_mm.is_finite()
        || job.layer_height_mm <= 0.0
        || !job.normal.exposure_s.is_finite()
        || job.normal.exposure_s < 0.0
        || !job.bottom.exposure_s.is_finite()
        || job.bottom.exposure_s < 0.0
    {
        return Err(invalid(
            "SVGX job has invalid dimensions or exposure values",
        ));
    }
    u16::try_from(job.bottom_layers)
        .map_err(|_| invalid("SVGX bottom layer count exceeds u16::MAX"))?;
    u16::try_from(job.transition_layers)
        .map_err(|_| invalid("SVGX transition layer count exceeds u16::MAX"))?;
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(invalid(format!(
                "SVGX layer {index} dimensions do not match the job resolution"
            )));
        }
    }
    Ok(())
}

fn xml_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn coordinate(value: f64) -> String {
    format!("{value:.6}")
}

fn layer_path(image: &LayerImage, resolution: (u32, u32), display_mm: (f32, f32)) -> String {
    let mut path = String::new();
    let width = resolution.0 as usize;
    let pixel_width = display_mm.0 as f64 / resolution.0 as f64;
    let pixel_height = display_mm.1 as f64 / resolution.1 as f64;
    let half_width = display_mm.0 as f64 / 2.0;
    let half_height = display_mm.1 as f64 / 2.0;
    let pixels = image.pixels.to_vec();
    for y in 0..resolution.1 as usize {
        let mut x = 0;
        while x < width {
            if pixels[y * width + x] <= 127 {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && pixels[y * width + x] > 127 {
                x += 1;
            }
            let x0 = start as f64 * pixel_width - half_width;
            let x1 = x as f64 * pixel_width - half_width;
            let y0 = y as f64 * pixel_height - half_height;
            let y1 = (y + 1) as f64 * pixel_height - half_height;
            let _ = write!(
                path,
                "M {} {} L {} {} {} {} {} {} Z ",
                coordinate(x0),
                coordinate(y0),
                coordinate(x1),
                coordinate(y0),
                coordinate(x1),
                coordinate(y1),
                coordinate(x0),
                coordinate(y1)
            );
        }
    }
    path
}

fn svg_document(job: &PrintJob) -> Result<String> {
    let mut svg = String::new();
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    svg.push_str("<svg version=\"1.1\" xmlns=\"http://www.w3.org/2000/svg\">\n");
    let volume = resin_estimates(job).0;
    let _ = write!(
        svg,
        "<printparams machinename=\"{}\" materialname=\"Unknown\" layerheight=\"{}\" volume=\"{}\" layercount=\"{}\" lightintensity=\"{}\" resolutionx=\"{}\" resolutiony=\"{}\" displaywidth=\"{}\" displayheight=\"{}\" machinez=\"{}\">\n",
        xml_escape(&job.machine_name),
        job.layer_height_mm,
        volume,
        job.layers.len(),
        job.normal.light_pwm as f32 / 255.0,
        job.resolution.0,
        job.resolution.1,
        job.display_mm.0,
        job.display_mm.1,
        job.machine_z_mm
    );
    let _ = write!(
        svg,
        "<projectiontime attachlayer=\"{}\" buildinlayer=\"{}\" attachtime=\"{}\" basetime=\"{}\" />\n",
        job.bottom_layers, job.transition_layers, job.bottom.exposure_s, job.normal.exposure_s
    );
    svg.push_str("<projectionadjust x=\"100\" y=\"100\" />\n");
    let _ = write!(
        svg,
        "<printrange minx=\"{}\" miny=\"{}\" minz=\"0\" maxx=\"{}\" maxy=\"{}\" maxz=\"{}\" />\n",
        -job.display_mm.0 / 2.0,
        -job.display_mm.1 / 2.0,
        job.display_mm.0 / 2.0,
        job.display_mm.1 / 2.0,
        job.layers.last().map_or(0.0, |layer| layer.z_mm)
    );
    svg.push_str("</printparams>\n<g id=\"background\" area=\"0\" perimeter=\"0\">\n</g>\n");
    for (index, layer) in job.layers.iter().enumerate() {
        let _ = write!(svg, "<g id=\"layer-{index}\" area=\"0\" perimeter=\"0\">\n");
        let path = layer_path(&layer.image, job.resolution, job.display_mm);
        if !path.is_empty() {
            let _ = write!(
                svg,
                "<path d=\"{}\" style=\"fill:white\" fill-rule=\"evenodd\" />\n",
                path
            );
        }
        svg.push_str("</g>\n");
    }
    svg.push_str("</svg>\n");
    Ok(svg)
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    validate_job(job)?;
    let small = preview_block(
        &project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE),
        SMALL_PREVIEW_SIZE,
    )?;
    let large = preview_block(
        &project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE),
        LARGE_PREVIEW_SIZE,
    )?;
    let svg = svg_document(job)?;
    let preview1_offset = HEADER_LEN;
    let preview2_offset = preview1_offset
        .checked_add(small.len())
        .ok_or_else(|| invalid("SVGX second preview offset overflow"))?;
    let svg_offset = preview2_offset
        .checked_add(large.len())
        .ok_or_else(|| invalid("SVGX document offset overflow"))?;
    as_u32(svg_offset, "SVGX document offset")?;
    as_u32(svg.len(), "SVGX document")?;
    let mut output = Vec::with_capacity(svg_offset + svg.len());
    output.write_all(IDENTIFIER)?;
    output.write_all(&[0; 5])?;
    for value in [
        as_u32(preview1_offset, "SVGX first preview offset")?,
        as_u32(preview2_offset, "SVGX second preview offset")?,
        as_u32(svg_offset, "SVGX document offset")?,
    ] {
        output.write_all(&value.to_le_bytes())?;
    }
    output.write_all(&small)?;
    output.write_all(&large)?;
    output.write_all(svg.as_bytes())?;
    Ok(output)
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| invalid("truncated SVGX integer"))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn read_preview(data: &[u8], offset: usize) -> Result<()> {
    if data.get(offset..offset + 2) != Some(b"BM") {
        return Err(invalid("SVGX preview has an invalid identifier"));
    }
    let table_size = u32_at(data, offset + 2)? as usize;
    let width = u32_at(data, offset + 18)?;
    let height = u32_at(data, offset + 22)?;
    let data_size = u32_at(data, offset + 34)? as usize;
    let expected = checked_pixel_count((width, height))?
        .checked_mul(3)
        .ok_or_else(|| invalid("SVGX preview data size overflow"))?;
    if data_size != expected || table_size != PREVIEW_HEADER_LEN + expected {
        return Err(invalid("SVGX preview sizes do not match its dimensions"));
    }
    let end = offset
        .checked_add(table_size)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| invalid("truncated SVGX preview"))?;
    let _ = data
        .get(offset + PREVIEW_HEADER_LEN..end)
        .ok_or_else(|| invalid("invalid SVGX preview data range"))?;
    Ok(())
}

#[derive(Debug)]
struct Parameters {
    machine_name: String,
    layer_height_mm: f32,
    layer_count: u32,
    bottom_layers: u32,
    transition_layers: u32,
    bottom_exposure_s: f32,
    exposure_s: f32,
    light_pwm: u16,
    resolution: (u32, u32),
    display_mm: (f32, f32),
    machine_z_mm: f32,
}

#[derive(Debug)]
struct Group {
    id: String,
    paths: Vec<String>,
}

fn decode_entities(value: &str) -> Result<String> {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let end = rest
            .find(';')
            .ok_or_else(|| invalid("unterminated SVGX XML entity"))?;
        let entity = &rest[1..end];
        output.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => return Err(invalid("unsupported SVGX XML entity")),
        });
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    Ok(output)
}

fn attributes(mut text: &str) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    while !text.trim_start().is_empty() {
        text = text.trim_start();
        let name_end = text
            .find(|character: char| character.is_whitespace() || character == '=')
            .ok_or_else(|| invalid("malformed SVGX XML attribute"))?;
        let name = &text[..name_end];
        text = text[name_end..].trim_start();
        text = text
            .strip_prefix('=')
            .ok_or_else(|| invalid("SVGX XML attribute has no equals sign"))?
            .trim_start();
        let quote = text
            .chars()
            .next()
            .filter(|character| matches!(character, '\'' | '"'))
            .ok_or_else(|| invalid("SVGX XML attribute value is not quoted"))?;
        text = &text[quote.len_utf8()..];
        let end = text
            .find(quote)
            .ok_or_else(|| invalid("unterminated SVGX XML attribute"))?;
        if result
            .insert(name.to_owned(), decode_entities(&text[..end])?)
            .is_some()
        {
            return Err(invalid("duplicate SVGX XML attribute"));
        }
        text = &text[end + quote.len_utf8()..];
    }
    Ok(result)
}

fn required<'a>(attributes: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str> {
    attributes
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| invalid(format!("SVGX attribute {name} is missing")))
}

fn number<T: std::str::FromStr>(attributes: &BTreeMap<String, String>, name: &str) -> Result<T> {
    required(attributes, name)?
        .parse()
        .map_err(|_| invalid(format!("invalid SVGX numeric attribute {name}")))
}

fn tag_end(document: &str, start: usize) -> Result<usize> {
    let bytes = document.as_bytes();
    let mut quote = None;
    for (index, byte) in bytes.iter().copied().enumerate().skip(start + 1) {
        match (quote, byte) {
            (Some(expected), actual) if expected == actual => quote = None,
            (None, b'\'' | b'"') => quote = Some(byte),
            (None, b'>') => return Ok(index),
            _ => {}
        }
    }
    Err(invalid("unterminated SVGX XML tag"))
}

fn parse_document(document: &str) -> Result<(Parameters, Vec<Group>)> {
    let mut print_attributes = None;
    let mut projection_attributes = None;
    let mut groups = Vec::new();
    let mut current_group: Option<Group> = None;
    let mut position = 0;
    while let Some(relative) = document[position..].find('<') {
        let start = position + relative;
        if document[start..].starts_with("<!--") {
            let end = document[start + 4..]
                .find("-->")
                .map(|end| start + 4 + end + 3)
                .ok_or_else(|| invalid("unterminated SVGX XML comment"))?;
            position = end;
            continue;
        }
        let end = tag_end(document, start)?;
        let mut body = document[start + 1..end].trim();
        position = end + 1;
        if body.starts_with('?') || body.starts_with('!') {
            continue;
        }
        if let Some(closing) = body.strip_prefix('/') {
            if closing.trim() == "g" {
                groups.push(
                    current_group
                        .take()
                        .ok_or_else(|| invalid("unexpected SVGX closing group"))?,
                );
            }
            continue;
        }
        let self_closing = body.ends_with('/');
        if self_closing {
            body = body[..body.len() - 1].trim_end();
        }
        let name_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = body[..name_end]
            .rsplit(':')
            .next()
            .unwrap_or(&body[..name_end]);
        let attrs = attributes(&body[name_end..])?;
        match name {
            "printparams" => {
                if print_attributes.replace(attrs).is_some() {
                    return Err(invalid("duplicate SVGX print parameters"));
                }
            }
            "projectiontime" => {
                if projection_attributes.replace(attrs).is_some() {
                    return Err(invalid("duplicate SVGX projection parameters"));
                }
            }
            "g" => {
                if current_group.is_some() {
                    return Err(invalid("nested SVGX groups are not supported"));
                }
                let group = Group {
                    id: required(&attrs, "id")?.to_owned(),
                    paths: Vec::new(),
                };
                if self_closing {
                    groups.push(group);
                } else {
                    current_group = Some(group);
                }
            }
            "path" => {
                let path = required(&attrs, "d")?.to_owned();
                current_group
                    .as_mut()
                    .ok_or_else(|| invalid("SVGX path is outside a group"))?
                    .paths
                    .push(path);
            }
            _ => {}
        }
    }
    if current_group.is_some() {
        return Err(invalid("unterminated SVGX group"));
    }
    let print = print_attributes.ok_or_else(|| invalid("SVGX print parameters are missing"))?;
    let projection =
        projection_attributes.ok_or_else(|| invalid("SVGX projection parameters are missing"))?;
    let intensity: f32 = number(&print, "lightintensity")?;
    if !intensity.is_finite() || !(0.0..=1.0).contains(&intensity) {
        return Err(invalid("invalid SVGX light intensity"));
    }
    Ok((
        Parameters {
            machine_name: required(&print, "machinename")?.to_owned(),
            layer_height_mm: number(&print, "layerheight")?,
            layer_count: number(&print, "layercount")?,
            bottom_layers: number(&projection, "attachlayer")?,
            transition_layers: number(&projection, "buildinlayer")?,
            bottom_exposure_s: number(&projection, "attachtime")?,
            exposure_s: number(&projection, "basetime")?,
            light_pwm: (intensity * 255.0).round() as u16,
            resolution: (
                number(&print, "resolutionx")?,
                number(&print, "resolutiony")?,
            ),
            display_mm: (
                number(&print, "displaywidth")?,
                number(&print, "displayheight")?,
            ),
            machine_z_mm: number(&print, "machinez")?,
        },
        groups,
    ))
}

#[derive(Clone, Copy, Debug)]
enum Token {
    Command(char),
    Number(f64),
}

struct PathTokens<'a> {
    text: &'a str,
    position: usize,
}

impl<'a> PathTokens<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, position: 0 }
    }

    fn next(&mut self) -> Result<Option<Token>> {
        let bytes = self.text.as_bytes();
        while self.position < bytes.len()
            && (bytes[self.position].is_ascii_whitespace() || bytes[self.position] == b',')
        {
            self.position += 1;
        }
        if self.position == bytes.len() {
            return Ok(None);
        }
        if bytes[self.position].is_ascii_alphabetic() {
            let command = bytes[self.position] as char;
            self.position += 1;
            return Ok(Some(Token::Command(command)));
        }
        let start = self.position;
        if matches!(bytes[self.position], b'+' | b'-') {
            self.position += 1;
        }
        let mut digits = 0;
        while self.position < bytes.len() && bytes[self.position].is_ascii_digit() {
            self.position += 1;
            digits += 1;
        }
        if self.position < bytes.len() && bytes[self.position] == b'.' {
            self.position += 1;
            while self.position < bytes.len() && bytes[self.position].is_ascii_digit() {
                self.position += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err(invalid("invalid number in SVGX path"));
        }
        if self.position < bytes.len() && matches!(bytes[self.position], b'e' | b'E') {
            self.position += 1;
            if self.position < bytes.len() && matches!(bytes[self.position], b'+' | b'-') {
                self.position += 1;
            }
            let exponent_start = self.position;
            while self.position < bytes.len() && bytes[self.position].is_ascii_digit() {
                self.position += 1;
            }
            if exponent_start == self.position {
                return Err(invalid("invalid exponent in SVGX path"));
            }
        }
        let value = self.text[start..self.position]
            .parse::<f64>()
            .map_err(|_| invalid("invalid SVGX path coordinate"))?;
        if !value.is_finite() {
            return Err(invalid("non-finite SVGX path coordinate"));
        }
        Ok(Some(Token::Number(value)))
    }

    fn number(&mut self) -> Result<f64> {
        match self.next()? {
            Some(Token::Number(value)) => Ok(value),
            _ => Err(invalid("SVGX path is missing a coordinate")),
        }
    }
}

fn parse_path(path: &str) -> Result<Vec<Vec<(f64, f64)>>> {
    let mut tokens = PathTokens::new(path);
    let mut command = None;
    let mut polygons = Vec::new();
    let mut current: Vec<(f64, f64)> = Vec::new();
    while let Some(token) = tokens.next()? {
        if let Token::Command(value) = token {
            if matches!(value, 'Z' | 'z') {
                if !current.is_empty() {
                    polygons.push(std::mem::take(&mut current));
                }
                command = None;
                continue;
            }
            if !matches!(value, 'M' | 'm' | 'L' | 'l') {
                return Err(invalid(format!("unsupported SVGX path command {value}")));
            }
            command = Some(value);
            continue;
        }
        let Token::Number(x) = token else {
            unreachable!()
        };
        let y = tokens.number()?;
        let operation = command.ok_or_else(|| invalid("SVGX path coordinates have no command"))?;
        let previous = current.last().copied().unwrap_or((0.0, 0.0));
        let point = if operation.is_ascii_lowercase() {
            (previous.0 + x, previous.1 + y)
        } else {
            (x, y)
        };
        if matches!(operation, 'M' | 'm') {
            if !current.is_empty() {
                polygons.push(std::mem::take(&mut current));
            }
            command = Some(if operation == 'M' { 'L' } else { 'l' });
        }
        current.push(point);
    }
    if !current.is_empty() {
        polygons.push(current);
    }
    Ok(polygons)
}

fn snap_pixel(value: f64) -> f64 {
    let nearest = value.round();
    if (value - nearest).abs() < 0.001 {
        nearest
    } else {
        value
    }
}

fn rasterize(
    polygons: &[Vec<(f64, f64)>],
    resolution: (u32, u32),
    display_mm: (f32, f32),
) -> Vec<u8> {
    let width = resolution.0 as usize;
    let height = resolution.1 as usize;
    let mut pixels = vec![0u8; width * height];
    let half_width = display_mm.0 as f64 / 2.0;
    let half_height = display_mm.1 as f64 / 2.0;
    let y_scale = display_mm.1 as f64 / resolution.1 as f64;
    let x_scale = resolution.0 as f64 / display_mm.0 as f64;
    let mut intersections = Vec::new();
    for y in 0..height {
        let scan_y = (y as f64 + 0.5) * y_scale - half_height;
        intersections.clear();
        for polygon in polygons {
            if polygon.len() < 3 {
                continue;
            }
            for index in 0..polygon.len() {
                let first = polygon[index];
                let second = polygon[(index + 1) % polygon.len()];
                if (first.1 <= scan_y && second.1 > scan_y)
                    || (second.1 <= scan_y && first.1 > scan_y)
                {
                    let fraction = (scan_y - first.1) / (second.1 - first.1);
                    let x = first.0 + fraction * (second.0 - first.0);
                    intersections.push(snap_pixel((x + half_width) * x_scale));
                }
            }
        }
        intersections.sort_by(f64::total_cmp);
        for pair in intersections.chunks_exact(2) {
            let start = (pair[0] - 0.5).ceil().max(0.0) as usize;
            let end = (pair[1] - 0.5).ceil().clamp(0.0, width as f64) as usize;
            if start < end {
                pixels[y * width + start..y * width + end].fill(255);
            }
        }
    }
    pixels
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    if data.get(..IDENTIFIER.len()) != Some(IDENTIFIER) {
        return Err(invalid("not a Flashforge SVGX container"));
    }
    if data.len() < HEADER_LEN {
        return Err(invalid("truncated SVGX header"));
    }
    let preview_offsets = [u32_at(data, 16)? as usize, u32_at(data, 20)? as usize];
    let svg_offset = u32_at(data, 24)? as usize;
    for offset in preview_offsets.into_iter().filter(|offset| *offset != 0) {
        read_preview(data, offset)?;
    }
    let document = std::str::from_utf8(
        data.get(svg_offset..)
            .ok_or_else(|| invalid("SVGX document offset is outside the file"))?,
    )
    .map_err(|_| invalid("SVGX document is not UTF-8"))?;
    let (parameters, groups) = parse_document(document)?;
    checked_pixel_count(parameters.resolution)?;
    if !parameters.display_mm.0.is_finite()
        || parameters.display_mm.0 <= 0.0
        || !parameters.display_mm.1.is_finite()
        || parameters.display_mm.1 <= 0.0
        || !parameters.machine_z_mm.is_finite()
        || parameters.machine_z_mm <= 0.0
        || !parameters.layer_height_mm.is_finite()
        || parameters.layer_height_mm <= 0.0
        || !parameters.exposure_s.is_finite()
        || parameters.exposure_s < 0.0
        || !parameters.bottom_exposure_s.is_finite()
        || parameters.bottom_exposure_s < 0.0
    {
        return Err(invalid("SVGX contains invalid dimensions or exposures"));
    }
    let layer_count = parameters.layer_count as usize;
    if layer_count == 0 || layer_count > document.len() {
        return Err(invalid("invalid SVGX layer count"));
    }
    let mut by_id = BTreeMap::new();
    for group in &groups {
        if by_id.insert(group.id.as_str(), group).is_some() {
            return Err(invalid("duplicate SVGX group identifier"));
        }
    }
    let normal = LayerParams {
        exposure_s: parameters.exposure_s,
        lift_height_mm: 0.0,
        lift_speed_mm_min: 0.0,
        retract_speed_mm_min: 0.0,
        light_off_delay_s: 0.0,
        light_pwm: parameters.light_pwm,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: parameters.bottom_exposure_s,
        ..normal
    };
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let id = format!("layer-{index}");
        let mut polygons = Vec::new();
        if let Some(group) = by_id.get(id.as_str()) {
            for path in &group.paths {
                polygons.extend(parse_path(path)?);
            }
        }
        layers.push(Layer {
            image: LayerImage {
                width: parameters.resolution.0,
                height: parameters.resolution.1,
                pixels: rasterize(&polygons, parameters.resolution, parameters.display_mm).into(),
            },
            z_mm: (index + 1) as f32 * parameters.layer_height_mm,
            params: if index < parameters.bottom_layers as usize {
                bottom
            } else {
                normal
            },
        });
    }
    Ok(PrintJob {
        machine_name: parameters.machine_name,
        resolution: parameters.resolution,
        display_mm: parameters.display_mm,
        machine_z_mm: parameters.machine_z_mm,
        layer_height_mm: parameters.layer_height_mm,
        bottom_layers: parameters.bottom_layers,
        bottom,
        normal,
        transition_layers: parameters.transition_layers,
        anti_alias_level: 1,
        blur_level: 0,
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(dimensions: (u32, u32)) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            light_pwm: 255,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.0,
            ..normal
        };
        let mut layers = Vec::new();
        for index in 0..3 {
            let mut image = LayerImage::new(dimensions.0, dimensions.1);
            let width = dimensions.0 as usize;
            let height = dimensions.1 as usize;
            for y in 0..height {
                for x in 0..width {
                    if (x + y + index) % 11 == 0
                        || (index == 1 && y == height / 2 && x > width / 4 && x < width * 3 / 4)
                    {
                        image.pixels[y * width + x] = if (x + y) % 2 == 0 { 128 } else { 255 };
                    }
                }
            }
            layers.push(Layer {
                image,
                z_mm: (index + 1) as f32 * 0.05,
                params: if index == 0 { bottom } else { normal },
            });
        }
        PrintJob {
            machine_name: "Explorer & <Max>".into(),
            resolution: dimensions,
            display_mm: (dimensions.0 as f32 * 0.075, dimensions.1 as f32 * 0.075),
            machine_z_mm: BUILD_HEIGHT_MM,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 2,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers,
        }
    }

    fn replace_document(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        let offset = u32_at(bytes, 24).unwrap() as usize;
        let document = std::str::from_utf8(&bytes[offset..]).unwrap();
        let changed = document.replacen(from, to, 1);
        assert_ne!(changed, document);
        let mut output = bytes[..offset].to_vec();
        output.extend_from_slice(changed.as_bytes());
        output
    }

    #[test]
    fn preview_is_exact_bgr_and_bottom_up() {
        let pixels = [0xF800, 0x07E0, 0x001F, 0xFFFF, 0x0000, 0xF81F];
        let encoded = bgr_from_rgb565(&pixels, (3, 2)).unwrap();
        assert_eq!(
            encoded,
            [255, 255, 255, 0, 0, 0, 255, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0,]
        );
    }

    #[test]
    fn header_preview_offsets_and_svg_structure_match_known_bytes() {
        let bytes = write(&sample_job((16, 8))).unwrap();
        assert_eq!(&bytes[..16], b"DLP-II 1.1\n\0\0\0\0\0");
        assert_eq!(u32_at(&bytes, 16).unwrap(), 28);
        assert_eq!(u32_at(&bytes, 20).unwrap(), 49_234);
        assert_eq!(u32_at(&bytes, 24).unwrap(), 193_288);
        assert_eq!(&bytes[28..30], b"BM");
        assert_eq!(u32_at(&bytes, 30).unwrap(), 49_206);
        assert_eq!(u32_at(&bytes, 46).unwrap(), 128);
        assert_eq!(u32_at(&bytes, 50).unwrap(), 128);
        assert_eq!(u32_at(&bytes, 62).unwrap(), 49_152);
        let second = u32_at(&bytes, 20).unwrap() as usize;
        assert_eq!(&bytes[second..second + 2], b"BM");
        assert_eq!(u32_at(&bytes, second + 18).unwrap(), 200);
        assert_eq!(u32_at(&bytes, second + 22).unwrap(), 240);
        let document = std::str::from_utf8(&bytes[193_288..]).unwrap();
        assert!(document.contains("machinename=\"Explorer &amp; &lt;Max&gt;\""));
        assert!(document.contains("layercount=\"3\""));
        assert!(document.contains("<g id=\"layer-0\""));
        assert!(document.contains("style=\"fill:white\" fill-rule=\"evenodd\""));
        assert!(document.contains("M "));
    }

    #[test]
    fn round_trip_preserves_binary_layers_and_print_parameters() {
        let job = sample_job((32, 24));
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.machine_name, job.machine_name);
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.display_mm, job.display_mm);
        assert_eq!(decoded.machine_z_mm, job.machine_z_mm);
        assert_eq!(decoded.layer_height_mm, job.layer_height_mm);
        assert_eq!(decoded.bottom_layers, 1);
        assert_eq!(decoded.transition_layers, 2);
        assert_eq!(decoded.normal.exposure_s, 2.5);
        assert_eq!(decoded.bottom.exposure_s, 30.0);
        assert_eq!(decoded.layers.len(), job.layers.len());
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            let expected: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(|pixel| if pixel > 127 { 255 } else { 0 })
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected);
            assert_eq!(actual.z_mm, expected_z(actual, &decoded));
        }
    }

    fn expected_z(layer: &Layer, job: &PrintJob) -> f32 {
        let index = job
            .layers
            .iter()
            .position(|candidate| std::ptr::eq(candidate, layer))
            .unwrap();
        (index + 1) as f32 * job.layer_height_mm
    }

    #[test]
    fn long_horizontal_run_is_one_rectangle_and_round_trips() {
        let image = LayerImage {
            width: 5000,
            height: 1,
            pixels: vec![255; 5000].into(),
        };
        let path = layer_path(&image, (5000, 1), (5000.0, 1.0));
        assert_eq!(path.matches("M ").count(), 1);
        assert!(path.contains("2500.000000"));
        let polygons = parse_path(&path).unwrap();
        assert_eq!(polygons.len(), 1);
        assert_eq!(
            rasterize(&polygons, (5000, 1), (5000.0, 1.0)),
            vec![255; 5000]
        );
    }

    #[test]
    fn path_reader_supports_relative_lines_and_even_odd_holes() {
        let outer = "M -4 -4 l 8 0 0 8 -8 0 Z M -2 -2 l 4 0 0 4 -4 0 Z";
        let polygons = parse_path(outer).unwrap();
        assert_eq!(polygons.len(), 2);
        let pixels = rasterize(&polygons, (4, 4), (8.0, 8.0));
        let image = LayerImage {
            width: 4,
            height: 4,
            pixels: pixels.into(),
        };
        assert_eq!(image.nonzero(), 12);
        assert_eq!(image.pixels[1 * 4 + 1], 0);
        assert_eq!(image.pixels[0], 255);
    }

    #[test]
    fn rejects_zero_layers_bad_dimensions_and_overflow() {
        let mut job = sample_job((8, 8));
        job.layers.clear();
        assert!(write(&job).is_err());
        let mut job = sample_job((8, 8));
        job.anti_alias_level = 2;
        assert!(write(&job).is_err());
        let bytes = write(&sample_job((8, 8))).unwrap();
        let overflow = replace_document(&bytes, "resolutionx=\"8\"", "resolutionx=\"4294967295\"");
        assert!(read(&overflow).is_err());
        let overflow = replace_document(&bytes, "layercount=\"3\"", "layercount=\"4294967295\"");
        assert!(read(&overflow).is_err());
        let zero = replace_document(&bytes, "layercount=\"3\"", "layercount=\"0\"");
        assert!(read(&zero).is_err());
        let bad_path = replace_document(&bytes, "M ", "Q ");
        assert!(read(&bad_path).is_err());
    }

    #[test]
    fn rejects_truncation_bad_offsets_and_invalid_previews() {
        let bytes = write(&sample_job((8, 8))).unwrap();
        let svg_offset = u32_at(&bytes, 24).unwrap() as usize;
        for length in [0, 10, 27, 28, 100, svg_offset, bytes.len() - 3] {
            assert!(read(&bytes[..length]).is_err(), "length {length}");
        }
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(read(&bad_magic).is_err());
        let mut bad_offset = bytes.clone();
        bad_offset[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&bad_offset).is_err());
        let mut bad_preview = bytes;
        bad_preview[62..66].copy_from_slice(&1u32.to_le_bytes());
        assert!(read(&bad_preview).is_err());
    }

    #[test]
    fn explorer_max_full_resolution_round_trip() {
        let mut job = sample_job(RESOLUTION);
        job.layers.truncate(1);
        job.display_mm = DISPLAY_MM;
        let width = RESOLUTION.0 as usize;
        let height = RESOLUTION.1 as usize;
        let pixels = job.layers[0].image.pixels.to_vec();
        let mut pixels = pixels;
        pixels.fill(0);
        pixels[..width].fill(255);
        for y in 50..900 {
            for x in 100..600 {
                pixels[y * width + x] = 255;
            }
        }
        for y in 0..height {
            pixels[y * width + (y * width / height)] = 255;
        }
        job.layers[0].image.pixels = pixels.into();
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.resolution, RESOLUTION);
        assert_eq!(decoded.layers[0].image.pixels, job.layers[0].image.pixels);
    }
}
