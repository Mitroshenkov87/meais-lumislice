use crate::printer_mask::PrinterMask;
use lumislice_core::{LayerParams, Printer, ResinProfile};
use serde::{Deserialize, Serialize};

pub const MIN_LAYER_HEIGHT_MM: f32 = 0.01;
pub const MAX_LAYER_HEIGHT_MM: f32 = 0.3;
pub const MAX_EXPOSURE_S: f32 = 600.0;
pub const MAX_LAYER_COUNT: u32 = 1_000;
pub const MAX_LIFT_HEIGHT_MM: f32 = 100.0;
pub const MAX_SPEED_MM_MIN: f32 = 10_000.0;
pub const MAX_LIGHT_OFF_DELAY_S: f32 = 600.0;
pub const MAX_ANTI_ALIAS_LEVEL: u32 = 16;
pub const MAX_BLUR_LEVEL: u32 = 16;
pub const MAX_XY_COMPENSATION_MM: f32 = 10.0;
pub const MAX_MORPHOLOGY_RADIUS_PX: u32 = 16;
pub const MAX_LAYER_EDITS: usize = 100_000;
pub const DEFAULT_RESIN_BOTTLE_VOLUME_ML: f32 = 1000.0;
pub const DEFAULT_RESIN_CURRENCY: &str = "USD";

const fn default_light_pwm() -> u16 {
    255
}

const fn default_grayscale_gamma() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MorphologyOperation {
    #[default]
    None,
    Erode,
    Dilate,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VariableLayerHeight {
    pub from_layer: u32,
    pub layer_height_mm: f32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayerEdit {
    pub layer: u32,
    pub exposure_s: Option<f32>,
    pub light_pwm: Option<u16>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GrayscaleRange {
    pub min: u8,
    pub mid: u8,
    pub max: u8,
    #[serde(default = "default_grayscale_gamma")]
    pub gamma: f32,
    pub display_correction: f32,
}

impl Default for GrayscaleRange {
    fn default() -> Self {
        Self {
            min: 0,
            mid: 128,
            max: 255,
            gamma: 1.0,
            display_correction: 1.0,
        }
    }
}

impl GrayscaleRange {
    pub fn is_identity(self) -> bool {
        self == Self::default()
    }

    pub fn map(self, pixel: u8) -> u8 {
        if self.is_identity() {
            return pixel;
        }
        let pixel = if self.gamma == 1.0 {
            pixel
        } else {
            (255.0 * (f32::from(pixel) / 255.0).powf(self.gamma)).round() as u8
        };
        let (start, end, fraction) = if pixel <= 128 {
            (self.min, self.mid, f32::from(pixel) / 128.0)
        } else {
            (self.mid, self.max, f32::from(pixel - 128) / 127.0)
        };
        let fraction = fraction.powf(self.display_correction);
        (f32::from(start) + (f32::from(end) - f32::from(start)) * fraction).round() as u8
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveLayerSettings {
    pub enabled: bool,
    pub min_height_mm: f32,
    pub max_height_mm: f32,
    pub area_change_threshold_mm2: f32,
}

impl Default for AdaptiveLayerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            min_height_mm: 0.025,
            max_height_mm: 0.1,
            area_change_threshold_mm2: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelParameterOverride {
    pub model_id: u64,
    pub layer_height_mm: Option<f32>,
    pub exposure_s: Option<f32>,
    pub light_pwm: Option<u16>,
}

impl ModelParameterOverride {
    pub fn is_empty(self) -> bool {
        self.layer_height_mm.is_none() && self.exposure_s.is_none() && self.light_pwm.is_none()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrintSettings {
    pub layer_height_mm: f32,
    pub exposure_s: f32,
    pub bottom_layers: u32,
    pub bottom_exposure_s: f32,
    pub transition_layers: u32,
    pub lift_height_mm: f32,
    pub lift_speed_mm_min: f32,
    pub retract_speed_mm_min: f32,
    pub bottom_lift_height_mm: f32,
    pub bottom_lift_speed_mm_min: f32,
    pub bottom_retract_speed_mm_min: f32,
    pub light_off_delay_s: f32,
    pub anti_alias_level: u32,
    pub blur_level: u32,
    #[serde(default)]
    pub slicer_backend: lumislice_slice::SlicerBackend,
    #[serde(default)]
    pub xy_compensation_mm: f32,
    #[serde(default)]
    pub morphology: MorphologyOperation,
    #[serde(default)]
    pub morphology_radius_px: u32,
    #[serde(default)]
    pub variable_layers: Vec<VariableLayerHeight>,
    #[serde(default)]
    pub layer_edits: Vec<LayerEdit>,
    #[serde(default = "default_light_pwm")]
    pub light_pwm: u16,
    #[serde(default = "default_light_pwm")]
    pub bottom_light_pwm: u16,
    #[serde(default)]
    pub rest_before_lift_s: f32,
    #[serde(default)]
    pub rest_after_lift_s: f32,
    #[serde(default)]
    pub lift_height_2_mm: f32,
    #[serde(default)]
    pub lift_speed_2_mm_min: f32,
    #[serde(default)]
    pub retract_height_2_mm: f32,
    #[serde(default)]
    pub retract_speed_2_mm_min: f32,
    #[serde(default)]
    pub adaptive_layers: AdaptiveLayerSettings,
    #[serde(default)]
    pub model_overrides: Vec<ModelParameterOverride>,
    #[serde(default)]
    pub grayscale: GrayscaleRange,
    #[serde(default)]
    pub printer_mask: PrinterMask,
    pub resin_density_g_ml: f32,
    pub resin_bottle_price: f32,
    pub resin_bottle_volume_ml: f32,
    pub resin_currency: String,
}

impl PrintSettings {
    pub fn from_profiles(printer: &Printer, resin: Option<&ResinProfile>) -> Self {
        let defaults = &printer.defaults;
        let exposure_s = resin
            .map(|profile| profile.exposure_s)
            .or(defaults.default_exposure_s)
            .unwrap_or(2.5);
        let bottom_exposure_s = resin
            .map(|profile| profile.bottom_exposure_s)
            .or(defaults.default_bottom_exposure_s)
            .unwrap_or(30.0);
        let lift_height_mm = resin
            .map(|profile| profile.lift_height_mm)
            .or(defaults.default_lift_height_mm)
            .unwrap_or(6.0);
        let lift_speed_mm_min = resin
            .map(|profile| profile.lift_speed_mm_min)
            .or(defaults.default_lift_speed_mm_min)
            .unwrap_or(60.0);
        let retract_speed_mm_min = resin
            .map(|profile| profile.retract_speed_mm_min)
            .or(defaults.default_retract_speed_mm_min)
            .unwrap_or(150.0);
        let resin_density_g_ml = resin
            .map(|profile| profile.resin_density_g_ml)
            .or(defaults.default_resin_density_g_ml)
            .unwrap_or(1.1);
        let resin_cost_per_kg = resin
            .map(|profile| profile.resin_cost_per_kg)
            .or(defaults.default_resin_cost_per_kg)
            .unwrap_or(30.0);
        Self {
            layer_height_mm: defaults.default_layer_height_mm.unwrap_or(0.05),
            exposure_s,
            bottom_layers: defaults.default_bottom_layers.unwrap_or(5),
            bottom_exposure_s,
            transition_layers: 0,
            lift_height_mm,
            lift_speed_mm_min,
            retract_speed_mm_min,
            bottom_lift_height_mm: resin
                .map(|profile| profile.bottom_lift_height_mm)
                .unwrap_or(lift_height_mm),
            bottom_lift_speed_mm_min: resin
                .map(|profile| profile.bottom_lift_speed_mm_min)
                .unwrap_or(lift_speed_mm_min),
            bottom_retract_speed_mm_min: resin
                .map(|profile| profile.bottom_retract_speed_mm_min)
                .unwrap_or(retract_speed_mm_min),
            light_off_delay_s: defaults.default_light_off_delay_s.unwrap_or(0.5),
            anti_alias_level: 1,
            blur_level: 0,
            slicer_backend: lumislice_slice::SlicerBackend::Auto,
            xy_compensation_mm: 0.0,
            morphology: MorphologyOperation::None,
            morphology_radius_px: 0,
            variable_layers: Vec::new(),
            layer_edits: Vec::new(),
            light_pwm: default_light_pwm(),
            bottom_light_pwm: default_light_pwm(),
            rest_before_lift_s: 0.0,
            rest_after_lift_s: 0.0,
            lift_height_2_mm: 0.0,
            lift_speed_2_mm_min: 0.0,
            retract_height_2_mm: 0.0,
            retract_speed_2_mm_min: 0.0,
            adaptive_layers: AdaptiveLayerSettings::default(),
            model_overrides: Vec::new(),
            grayscale: GrayscaleRange::default(),
            printer_mask: PrinterMask::default(),
            resin_density_g_ml,
            resin_bottle_price: resin_cost_per_kg * resin_density_g_ml,
            resin_bottle_volume_ml: DEFAULT_RESIN_BOTTLE_VOLUME_ML,
            resin_currency: DEFAULT_RESIN_CURRENCY.to_owned(),
        }
    }

    pub fn resin_cost_per_kg(&self) -> f32 {
        self.resin_bottle_price * 1000.0 / (self.resin_bottle_volume_ml * self.resin_density_g_ml)
    }

    pub fn resin_cost(&self, volume_ml: f64) -> f64 {
        volume_ml * f64::from(self.resin_bottle_price) / f64::from(self.resin_bottle_volume_ml)
    }

    pub fn normal_params(&self) -> LayerParams {
        LayerParams {
            exposure_s: self.exposure_s,
            lift_height_mm: self.lift_height_mm,
            lift_speed_mm_min: self.lift_speed_mm_min,
            retract_speed_mm_min: self.retract_speed_mm_min,
            light_off_delay_s: self.light_off_delay_s,
            rest_before_lift_s: self.rest_before_lift_s,
            rest_after_lift_s: self.rest_after_lift_s,
            lift_height_2_mm: self.lift_height_2_mm,
            lift_speed_2_mm_min: self.lift_speed_2_mm_min,
            retract_height_2_mm: self.retract_height_2_mm,
            retract_speed_2_mm_min: self.retract_speed_2_mm_min,
            light_pwm: self.light_pwm,
        }
    }

    pub fn bottom_params(&self) -> LayerParams {
        LayerParams {
            exposure_s: self.bottom_exposure_s,
            lift_height_mm: self.bottom_lift_height_mm,
            lift_speed_mm_min: self.bottom_lift_speed_mm_min,
            retract_speed_mm_min: self.bottom_retract_speed_mm_min,
            light_off_delay_s: self.light_off_delay_s,
            light_pwm: self.bottom_light_pwm,
            ..self.normal_params()
        }
    }

    pub fn layer_height_for(&self, one_based_index: u32) -> f32 {
        self.variable_layers
            .iter()
            .filter(|entry| entry.from_layer <= one_based_index)
            .max_by_key(|entry| entry.from_layer)
            .map_or(self.layer_height_mm, |entry| entry.layer_height_mm)
    }

    pub fn params_for_layer(&self, one_based_index: u32) -> LayerParams {
        let bottom = self.bottom_params();
        let normal = self.normal_params();
        let mut params = if one_based_index <= self.bottom_layers {
            bottom
        } else {
            let transition_index = one_based_index - self.bottom_layers;
            if transition_index > self.transition_layers {
                normal
            } else {
                let fraction = transition_index as f32 / (self.transition_layers + 1) as f32;
                LayerParams {
                    exposure_s: bottom.exposure_s
                        + (normal.exposure_s - bottom.exposure_s) * fraction,
                    ..normal
                }
            }
        };
        if let Some(edit) = self
            .layer_edits
            .iter()
            .find(|edit| edit.layer == one_based_index)
        {
            if let Some(exposure_s) = edit.exposure_s {
                params.exposure_s = exposure_s;
            }
            if let Some(light_pwm) = edit.light_pwm {
                params.light_pwm = light_pwm;
            }
        }
        params
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_with_layer_height_limit(MAX_LAYER_HEIGHT_MM)
    }

    pub fn validate_with_layer_height_limit(&self, maximum_mm: f32) -> Result<(), String> {
        if !maximum_mm.is_finite() || maximum_mm < MAX_LAYER_HEIGHT_MM {
            return Err("layer height validation limit is invalid".into());
        }
        validate_float(
            "layer height",
            self.layer_height_mm,
            MIN_LAYER_HEIGHT_MM,
            maximum_mm,
        )?;
        validate_float("exposure", self.exposure_s, f32::EPSILON, MAX_EXPOSURE_S)?;
        validate_float(
            "bottom exposure",
            self.bottom_exposure_s,
            f32::EPSILON,
            MAX_EXPOSURE_S,
        )?;
        if self.bottom_layers > MAX_LAYER_COUNT {
            return Err(format!("bottom layers must be at most {MAX_LAYER_COUNT}"));
        }
        if self.transition_layers > MAX_LAYER_COUNT {
            return Err(format!(
                "transition layers must be at most {MAX_LAYER_COUNT}"
            ));
        }
        for (name, value) in [
            ("lift height", self.lift_height_mm),
            ("bottom lift height", self.bottom_lift_height_mm),
        ] {
            validate_float(name, value, 0.0, MAX_LIFT_HEIGHT_MM)?;
        }
        for (name, value) in [
            ("lift speed", self.lift_speed_mm_min),
            ("retract speed", self.retract_speed_mm_min),
            ("bottom lift speed", self.bottom_lift_speed_mm_min),
            ("bottom retract speed", self.bottom_retract_speed_mm_min),
        ] {
            validate_float(name, value, 0.0, MAX_SPEED_MM_MIN)?;
        }
        validate_float(
            "light-off delay",
            self.light_off_delay_s,
            0.0,
            MAX_LIGHT_OFF_DELAY_S,
        )?;
        if !(1..=MAX_ANTI_ALIAS_LEVEL).contains(&self.anti_alias_level) {
            return Err(format!(
                "anti-alias level must be between 1 and {MAX_ANTI_ALIAS_LEVEL}"
            ));
        }
        if self.blur_level > MAX_BLUR_LEVEL {
            return Err(format!("blur level must be at most {MAX_BLUR_LEVEL}"));
        }
        if !self.xy_compensation_mm.is_finite()
            || self.xy_compensation_mm.abs() > MAX_XY_COMPENSATION_MM
        {
            return Err(format!(
                "XY compensation must be finite and between -{MAX_XY_COMPENSATION_MM} and {MAX_XY_COMPENSATION_MM} mm"
            ));
        }
        if self.morphology_radius_px > MAX_MORPHOLOGY_RADIUS_PX {
            return Err(format!(
                "morphology radius must be at most {MAX_MORPHOLOGY_RADIUS_PX} pixels"
            ));
        }
        let mut previous_from_layer = 0;
        for entry in &self.variable_layers {
            if entry.from_layer == 0 || entry.from_layer <= previous_from_layer {
                return Err(
                    "variable layer starts must be unique, sorted, and greater than zero".into(),
                );
            }
            previous_from_layer = entry.from_layer;
            validate_float(
                "variable layer height",
                entry.layer_height_mm,
                MIN_LAYER_HEIGHT_MM,
                maximum_mm,
            )?;
        }
        if self.layer_edits.len() > MAX_LAYER_EDITS {
            return Err(format!(
                "layer edits must contain at most {MAX_LAYER_EDITS} entries"
            ));
        }
        let mut edited_layers = std::collections::HashSet::new();
        for edit in &self.layer_edits {
            if edit.layer == 0 || !edited_layers.insert(edit.layer) {
                return Err("layer edit numbers must be unique and greater than zero".into());
            }
            if let Some(exposure_s) = edit.exposure_s {
                validate_float(
                    "layer edit exposure",
                    exposure_s,
                    f32::EPSILON,
                    MAX_EXPOSURE_S,
                )?;
            }
            if edit.light_pwm.is_some_and(|pwm| !(1..=255).contains(&pwm)) {
                return Err("layer edit light PWM must be between 1 and 255".into());
            }
        }
        for (name, value) in [
            ("rest before lift", self.rest_before_lift_s),
            ("rest after lift", self.rest_after_lift_s),
        ] {
            validate_float(name, value, 0.0, MAX_LIGHT_OFF_DELAY_S)?;
        }
        for (name, value) in [
            ("second lift height", self.lift_height_2_mm),
            ("second retract height", self.retract_height_2_mm),
        ] {
            validate_float(name, value, 0.0, MAX_LIFT_HEIGHT_MM)?;
        }
        for (name, value) in [
            ("second lift speed", self.lift_speed_2_mm_min),
            ("second retract speed", self.retract_speed_2_mm_min),
        ] {
            validate_float(name, value, 0.0, MAX_SPEED_MM_MIN)?;
        }
        if !(1..=255).contains(&self.light_pwm) || !(1..=255).contains(&self.bottom_light_pwm) {
            return Err("light PWM must be between 1 and 255".into());
        }
        if self.grayscale.min >= self.grayscale.mid || self.grayscale.mid >= self.grayscale.max {
            return Err("grayscale values must satisfy min < mid < max".into());
        }
        validate_float("grayscale gamma", self.grayscale.gamma, 0.1, 5.0)?;
        validate_float(
            "display correction",
            self.grayscale.display_correction,
            0.1,
            5.0,
        )?;
        if self.adaptive_layers.enabled {
            validate_float(
                "adaptive minimum layer height",
                self.adaptive_layers.min_height_mm,
                MIN_LAYER_HEIGHT_MM,
                maximum_mm,
            )?;
            validate_float(
                "adaptive maximum layer height",
                self.adaptive_layers.max_height_mm,
                self.adaptive_layers.min_height_mm,
                maximum_mm,
            )?;
            validate_float(
                "adaptive area-change threshold",
                self.adaptive_layers.area_change_threshold_mm2,
                f32::EPSILON,
                1_000_000.0,
            )?;
        }
        let mut overridden_models = std::collections::HashSet::new();
        for override_ in &self.model_overrides {
            if override_.model_id == 0
                || !overridden_models.insert(override_.model_id)
                || override_.is_empty()
            {
                return Err(
                    "model overrides must have unique nonzero model IDs and at least one value"
                        .into(),
                );
            }
            if let Some(height) = override_.layer_height_mm {
                validate_float(
                    "model layer height",
                    height,
                    MIN_LAYER_HEIGHT_MM,
                    maximum_mm,
                )?;
            }
            if let Some(exposure) = override_.exposure_s {
                validate_float("model exposure", exposure, f32::EPSILON, MAX_EXPOSURE_S)?;
            }
            if override_
                .light_pwm
                .is_some_and(|pwm| !(1..=255).contains(&pwm))
            {
                return Err("model light PWM must be between 1 and 255".into());
            }
        }
        self.printer_mask
            .validate(self.printer_mask.width, self.printer_mask.height)?;
        validate_float("resin density", self.resin_density_g_ml, f32::EPSILON, 10.0)?;
        validate_float(
            "resin bottle price",
            self.resin_bottle_price,
            0.0,
            1_000_000.0,
        )?;
        validate_float(
            "resin bottle volume",
            self.resin_bottle_volume_ml,
            f32::EPSILON,
            1_000_000.0,
        )?;
        if self.resin_currency.trim().is_empty() {
            return Err("resin currency must not be empty".into());
        }
        Ok(())
    }
}

fn validate_float(name: &str, value: f32, minimum: f32, maximum: f32) -> Result<(), String> {
    if !value.is_finite() || value < minimum || value > maximum {
        return Err(format!(
            "{name} must be finite and between {minimum} and {maximum}"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectPrintProfile {
    pub printer_id: String,
    pub resin_id: Option<String>,
    settings: PrintSettings,
}

impl ProjectPrintProfile {
    pub fn new(printer: &Printer, resin: Option<&ResinProfile>) -> Self {
        Self {
            printer_id: printer.id.clone(),
            resin_id: resin.map(|profile| profile.id.clone()),
            settings: PrintSettings::from_profiles(printer, resin),
        }
    }

    pub fn from_parts(
        printer: &Printer,
        resin_id: Option<String>,
        settings: PrintSettings,
    ) -> Self {
        Self {
            printer_id: printer.id.clone(),
            resin_id,
            settings,
        }
    }

    pub fn settings(&self) -> &PrintSettings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut PrintSettings {
        &mut self.settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{PrinterDatabase, ResinDatabase};

    fn profiles() -> (Printer, ResinProfile) {
        let printers = PrinterDatabase::built_in().unwrap();
        let printer = printers.get("elegoo-mars-3-pro").unwrap().clone();
        let resins = ResinDatabase::built_in().unwrap();
        let resin = resins.matching_printer(&printer).unwrap().clone();
        (printer, resin)
    }

    #[test]
    fn loads_editable_values_from_printer_and_resin_profiles() {
        let (printer, resin) = profiles();
        let project = ProjectPrintProfile::new(&printer, Some(&resin));
        let settings = project.settings();
        assert_eq!(project.printer_id, printer.id);
        assert_eq!(project.resin_id, Some(resin.id.clone()));
        assert_eq!(settings.layer_height_mm, 0.05);
        assert_eq!(settings.bottom_layers, 5);
        assert_eq!(settings.light_off_delay_s, 0.0);
        assert_eq!(settings.exposure_s, resin.exposure_s);
        assert_eq!(settings.bottom_exposure_s, resin.bottom_exposure_s);
        assert_eq!(settings.lift_height_mm, resin.lift_height_mm);
        assert_eq!(settings.lift_speed_mm_min, resin.lift_speed_mm_min);
        assert_eq!(settings.retract_speed_mm_min, resin.retract_speed_mm_min);
        assert_eq!(settings.bottom_lift_height_mm, resin.bottom_lift_height_mm);
        assert_eq!(
            settings.bottom_retract_speed_mm_min,
            resin.bottom_retract_speed_mm_min
        );
        assert_eq!(settings.resin_density_g_ml, resin.resin_density_g_ml);
        assert_eq!(
            settings.resin_bottle_price,
            resin.resin_cost_per_kg * resin.resin_density_g_ml
        );
        assert_eq!(
            settings.resin_bottle_volume_ml,
            DEFAULT_RESIN_BOTTLE_VOLUME_ML
        );
        assert_eq!(settings.resin_currency, DEFAULT_RESIN_CURRENCY);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn bottle_price_and_volume_determine_resin_cost() {
        let (printer, resin) = profiles();
        let mut settings = PrintSettings::from_profiles(&printer, Some(&resin));
        settings.resin_density_g_ml = 1.2;
        settings.resin_bottle_price = 90.0;
        settings.resin_bottle_volume_ml = 750.0;
        settings.resin_currency = "EUR".into();

        assert!((settings.resin_cost_per_kg() - 100.0).abs() < 0.0001);
        assert!((settings.resin_cost(250.0) - 30.0).abs() < 0.000_000_001);
        assert!(settings.validate().is_ok());
        settings.resin_bottle_volume_ml = 0.0;
        assert!(settings.validate().is_err());
    }

    #[test]
    fn edits_remain_in_the_in_memory_project_profile() {
        let (printer, resin) = profiles();
        let mut project = ProjectPrintProfile::new(&printer, Some(&resin));
        project.settings_mut().layer_height_mm = 0.1;
        project.settings_mut().exposure_s = 4.25;
        project.settings_mut().bottom_layers = 7;
        project.settings_mut().transition_layers = 3;
        project.settings_mut().anti_alias_level = 4;
        project.settings_mut().blur_level = 2;
        assert_eq!(project.settings().layer_height_mm, 0.1);
        assert_eq!(project.settings().exposure_s, 4.25);
        assert_eq!(project.settings().bottom_layers, 7);
        assert_eq!(project.settings().transition_layers, 3);
        assert_eq!(project.settings().anti_alias_level, 4);
        assert_eq!(project.settings().blur_level, 2);
        assert!(project.settings().validate().is_ok());
    }

    #[test]
    fn transition_layers_interpolate_bottom_and_normal_exposure() {
        let (printer, resin) = profiles();
        let mut settings = PrintSettings::from_profiles(&printer, Some(&resin));
        settings.bottom_layers = 2;
        settings.bottom_exposure_s = 30.0;
        settings.exposure_s = 2.0;
        settings.transition_layers = 2;
        assert_eq!(settings.params_for_layer(2).exposure_s, 30.0);
        assert!((settings.params_for_layer(3).exposure_s - 20.666_666).abs() < 0.0001);
        assert!((settings.params_for_layer(4).exposure_s - 11.333_333).abs() < 0.0001);
        assert_eq!(settings.params_for_layer(5).exposure_s, 2.0);
    }

    #[test]
    fn advanced_layer_settings_apply_and_old_project_defaults_remain_compatible() {
        let (printer, resin) = profiles();
        let mut settings = PrintSettings::from_profiles(&printer, Some(&resin));
        settings.variable_layers = vec![
            VariableLayerHeight {
                from_layer: 3,
                layer_height_mm: 0.1,
            },
            VariableLayerHeight {
                from_layer: 8,
                layer_height_mm: 0.025,
            },
        ];
        settings.layer_edits = vec![LayerEdit {
            layer: 3,
            exposure_s: Some(7.0),
            light_pwm: Some(100),
        }];
        settings.light_pwm = 210;
        settings.rest_before_lift_s = 0.3;
        settings.rest_after_lift_s = 0.4;
        settings.lift_height_2_mm = 2.0;
        settings.lift_speed_2_mm_min = 50.0;
        assert_eq!(settings.layer_height_for(1), settings.layer_height_mm);
        assert_eq!(settings.layer_height_for(3), 0.1);
        assert_eq!(settings.layer_height_for(8), 0.025);
        let edited = settings.params_for_layer(3);
        assert_eq!(edited.exposure_s, 7.0);
        assert_eq!(edited.light_pwm, 100);
        assert_eq!(edited.rest_before_lift_s, 0.3);
        assert_eq!(edited.lift_height_2_mm, 2.0);
        assert!(settings.validate().is_ok());

        let mut json = serde_json::to_value(&settings).unwrap();
        let mut old_grayscale = json.clone();
        old_grayscale["grayscale"]
            .as_object_mut()
            .unwrap()
            .remove("gamma");
        let object = json.as_object_mut().unwrap();
        for field in [
            "variable_layers",
            "layer_edits",
            "xy_compensation_mm",
            "morphology",
            "morphology_radius_px",
            "light_pwm",
            "bottom_light_pwm",
            "rest_before_lift_s",
            "rest_after_lift_s",
            "lift_height_2_mm",
            "lift_speed_2_mm_min",
            "retract_height_2_mm",
            "retract_speed_2_mm_min",
            "adaptive_layers",
            "model_overrides",
            "grayscale",
            "printer_mask",
        ] {
            object.remove(field);
        }
        let old: PrintSettings = serde_json::from_value(json).unwrap();
        assert!(old.variable_layers.is_empty());
        assert!(old.layer_edits.is_empty());
        assert_eq!(old.xy_compensation_mm, 0.0);
        assert_eq!(old.morphology, MorphologyOperation::None);
        assert_eq!(old.morphology_radius_px, 0);
        assert_eq!(old.light_pwm, 255);
        assert_eq!(old.bottom_light_pwm, 255);
        assert!(!old.adaptive_layers.enabled);
        assert!(old.model_overrides.is_empty());
        assert!(old.grayscale.is_identity());
        let migrated: PrintSettings = serde_json::from_value(old_grayscale).unwrap();
        assert_eq!(migrated.grayscale.gamma, 1.0);
        assert!(migrated.validate().is_ok());
        assert_eq!(old.printer_mask, PrinterMask::default());
        assert!(old.validate().is_ok());
    }

    #[test]
    fn grayscale_range_maps_endpoints_midpoint_and_display_correction() {
        let range = GrayscaleRange {
            min: 10,
            mid: 100,
            max: 200,
            gamma: 1.0,
            display_correction: 2.0,
        };
        assert_eq!(range.map(0), 10);
        assert_eq!(range.map(64), 33);
        assert_eq!(range.map(128), 100);
        assert_eq!(range.map(255), 200);
    }

    #[test]
    fn grayscale_gamma_transform_precedes_range_and_display_correction() {
        let mut range = GrayscaleRange {
            gamma: 2.0,
            ..GrayscaleRange::default()
        };
        assert_eq!(range.map(0), 0);
        assert_eq!(range.map(128), 64);
        assert_eq!(range.map(255), 255);
        range.gamma = 0.5;
        assert_eq!(range.map(128), 181);
        range.gamma = 2.0;
        range.mid = 64;
        range.max = 200;
        assert_eq!(range.map(128), 32);
    }

    #[test]
    fn validation_rejects_out_of_range_and_non_finite_values() {
        let (printer, resin) = profiles();
        let mut settings = PrintSettings::from_profiles(&printer, Some(&resin));
        settings.layer_height_mm = 0.0;
        assert!(settings.validate().is_err());
        settings.layer_height_mm = f32::NAN;
        assert!(settings.validate().is_err());
        settings.layer_height_mm = 0.05;
        settings.light_off_delay_s = -0.1;
        assert!(settings.validate().is_err());
        settings.light_off_delay_s = 0.0;
        settings.anti_alias_level = 17;
        assert!(settings.validate().is_err());
        settings.anti_alias_level = 1;
        settings.xy_compensation_mm = f32::NAN;
        assert!(settings.validate().is_err());
        settings.xy_compensation_mm = 0.0;
        settings.morphology_radius_px = MAX_MORPHOLOGY_RADIUS_PX + 1;
        assert!(settings.validate().is_err());
        settings.morphology_radius_px = 0;
        settings.grayscale.gamma = 0.0;
        assert!(settings.validate().is_err());
        settings.grayscale.gamma = f32::NAN;
        assert!(settings.validate().is_err());
    }
}
