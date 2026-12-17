use crate::{LayerParams, PrintJob};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PrintEstimate {
    pub print_time_s: f64,
    pub layer_count: usize,
    pub resin_volume_ml: f64,
    pub support_volume_ml: f64,
    pub resin_weight_g: f64,
    pub resin_cost: f64,
}

impl PrintEstimate {
    pub fn from_job(job: &PrintJob) -> Self {
        let print_time_s = job.layers.iter().fold(0.0_f64, |total, layer| {
            let params = layer.params;
            total
                + f64::from(params.exposure_s)
                + f64::from(params.light_off_delay_s)
                + f64::from(params.rest_before_lift_s)
                + f64::from(params.rest_after_lift_s)
                + movement_seconds(params)
        });
        let pixel_area_mm2 = f64::from(job.display_mm.0) * f64::from(job.display_mm.1)
            / (f64::from(job.resolution.0) * f64::from(job.resolution.1));
        let mut previous_z_mm = 0.0;
        let resin_volume_ml = job.layers.iter().fold(0.0_f64, |total, layer| {
            let height_mm = layer.height_mm(previous_z_mm);
            previous_z_mm = layer.z_mm;
            total + pixel_area_mm2 * layer.image.nonzero() as f64 * f64::from(height_mm) / 1000.0
        });
        let resin_weight_g = resin_volume_ml * f64::from(job.resin_density_g_ml);
        let resin_cost = resin_weight_g * f64::from(job.resin_cost_per_kg) / 1000.0;
        Self {
            print_time_s,
            layer_count: job.layers.len(),
            resin_volume_ml,
            support_volume_ml: job.support_volume_ml,
            resin_weight_g,
            resin_cost,
        }
    }
}

fn movement_seconds(params: LayerParams) -> f64 {
    fn seconds(distance_mm: f32, speed_mm_min: f32) -> f64 {
        if distance_mm == 0.0 || speed_mm_min <= 0.0 {
            0.0
        } else {
            f64::from(distance_mm) * 60.0 / f64::from(speed_mm_min)
        }
    }

    seconds(params.lift_height_mm, params.lift_speed_mm_min)
        + seconds(params.lift_height_2_mm, params.lift_speed_2_mm_min)
        + seconds(params.lift_height_mm, params.retract_speed_mm_min)
        + seconds(params.retract_height_2_mm, params.retract_speed_2_mm_min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layer, LayerImage};

    fn job(layers: Vec<Layer>) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        PrintJob {
            machine_name: "Estimate test".into(),
            resolution: (10, 20),
            display_mm: (10.0, 20.0),
            machine_z_mm: 100.0,
            layer_height_mm: 0.5,
            bottom_layers: 2,
            bottom: LayerParams {
                exposure_s: 30.0,
                ..normal
            },
            normal,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.25,
            resin_cost_per_kg: 40.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers,
        }
    }

    fn layer(pixels: Vec<u8>, params: LayerParams) -> Layer {
        Layer {
            image: LayerImage {
                width: 10,
                height: 20,
                pixels: pixels.into(),
            },
            z_mm: 0.5,
            params,
        }
    }

    #[test]
    fn print_time_includes_bottom_normal_exposure_motion_and_delays() {
        let mut job = job(Vec::new());
        let bottom = job.bottom;
        let normal = job.normal;
        job.layers = vec![
            layer(vec![0; 200], bottom),
            layer(vec![0; 200], bottom),
            layer(vec![0; 200], normal),
            layer(vec![0; 200], normal),
        ];

        let estimate = PrintEstimate::from_job(&job);
        assert!((estimate.print_time_s - 100.6).abs() < 0.000_001);
    }

    #[test]
    fn resin_volume_uses_exposed_pixel_area_and_layer_height() {
        let mut job = job(Vec::new());
        let normal = job.normal;
        let mut first = vec![0; 200];
        first[..4].fill(255);
        let mut second = vec![0; 200];
        second[..2].fill(255);
        let first = layer(first, normal);
        let mut second = layer(second, normal);
        second.z_mm = 1.0;
        job.layers = vec![first, second];

        let estimate = PrintEstimate::from_job(&job);
        assert_eq!(estimate.layer_count, 2);
        assert!((estimate.resin_volume_ml - 0.003).abs() < 0.000_000_001);
    }

    #[test]
    fn support_volume_is_reported_separately_from_total_resin_volume() {
        let mut job = job(Vec::new());
        let normal = job.normal;
        job.layers = vec![layer(vec![255; 200], normal)];
        job.support_volume_ml = 0.025;

        let estimate = PrintEstimate::from_job(&job);
        assert!((estimate.resin_volume_ml - 0.1).abs() < 0.000_000_001);
        assert_eq!(estimate.support_volume_ml, 0.025);
        assert!(estimate.support_volume_ml < estimate.resin_volume_ml);
    }

    #[test]
    fn weight_and_cost_use_resin_density_and_price_per_kilogram() {
        let mut job = job(Vec::new());
        let normal = job.normal;
        let mut pixels = vec![0; 200];
        pixels[..4].fill(255);
        job.layers = vec![layer(pixels, normal)];

        let estimate = PrintEstimate::from_job(&job);
        assert!((estimate.resin_volume_ml - 0.002).abs() < 0.000_000_001);
        assert!((estimate.resin_weight_g - 0.0025).abs() < 0.000_000_001);
        assert!((estimate.resin_cost - 0.0001).abs() < 0.000_000_001);
    }

    #[test]
    fn variable_heights_and_advanced_motion_affect_estimates() {
        let mut job = job(Vec::new());
        let params = LayerParams {
            exposure_s: 2.0,
            light_off_delay_s: 0.5,
            rest_before_lift_s: 0.25,
            rest_after_lift_s: 0.75,
            lift_height_mm: 2.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 120.0,
            lift_height_2_mm: 1.0,
            lift_speed_2_mm_min: 30.0,
            retract_height_2_mm: 0.5,
            retract_speed_2_mm_min: 15.0,
            ..LayerParams::default()
        };
        let mut first = layer(vec![255; 200], params);
        first.z_mm = 0.1;
        let mut second = layer(vec![255; 200], params);
        second.z_mm = 0.3;
        job.layers = vec![first, second];
        let estimate = PrintEstimate::from_job(&job);
        let layer_seconds = 2.0 + 0.5 + 0.25 + 0.75 + 2.0 + 2.0 + 1.0 + 2.0;
        assert!((estimate.print_time_s - 2.0 * layer_seconds).abs() < 0.000_001);
        assert!((estimate.resin_volume_ml - 0.06).abs() < 0.000_001);
    }

    #[test]
    fn zero_speed_contributes_no_movement_time() {
        let mut job = job(Vec::new());
        let normal = LayerParams {
            lift_speed_mm_min: 0.0,
            retract_speed_mm_min: 0.0,
            ..job.normal
        };
        job.layers = vec![layer(vec![0; 200], normal)];

        let estimate = PrintEstimate::from_job(&job);
        assert!((estimate.print_time_s - 3.0).abs() < 0.000_001);
    }
}
