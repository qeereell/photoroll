//! Local face detection and embedding prototype. No network access or identity assignment.
use image::{imageops::FilterType, Rgb, RgbImage};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};
use photobase_core::Result;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Instant};

pub mod people;
pub mod queue;
pub mod store;

pub const PIPELINE_KEY: &str = "yunet-2023mar-sface-2021dec-rgb-v1-640-085-nms03-min20";

/// Share the local ONNX Runtime between CPU jobs. Sessions own their weights.
pub fn runtime_environment(runtime: &Path) -> Result<ort::environment::Environment> {
    // ort permits only one Environment construction per process, even after drop.
    static ENVIRONMENT: std::sync::Mutex<
        Option<(std::path::PathBuf, ort::environment::Environment)>,
    > = std::sync::Mutex::new(None);
    let runtime = runtime.canonicalize()?;
    let mut shared = ENVIRONMENT
        .lock()
        .map_err(|_| "Runtime initialization lock poisoned")?;
    if let Some((loaded, environment)) = shared.as_ref() {
        if loaded != &runtime {
            return Err("Runtime path changed; restart the application".into());
        }
        return Ok(environment.clone());
    }
    let environment = ort::init_from(&runtime)?
        .with_name("photobase")
        .with_telemetry(false)
        .build()?;
    *shared = Some((runtime, environment.clone()));
    Ok(environment)
}
pub const MODEL_HASHES: [(&str, &str); 2] = [
    (
        "face_detection_yunet_2023mar.onnx",
        "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    ),
    (
        "face_recognition_sface_2021dec.onnx",
        "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
    ),
];

pub const DETECTOR_EDGE: u32 = 640;
pub const TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Face {
    pub bounds: [f32; 4],
    pub landmarks: [[f32; 2]; 5],
    pub detector_score: f32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AnalyzedFace {
    pub face: Face,
    /// Unit-length vector; cosine similarity is not a probability of identity.
    pub embedding: Option<Vec<f32>>,
    pub review_reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Analysis {
    pub width: u32,
    pub height: u32,
    pub faces: Vec<AnalyzedFace>,
    pub detection_ms: f64,
    pub recognition_ms: f64,
}

/// Return a top-left letterbox and exact X/Y factors, including integer rounding.
pub fn detector_image(image: &RgbImage) -> Result<(RgbImage, [f32; 2])> {
    if image.width() == 0 || image.height() == 0 {
        return Err("Empty face input".into());
    }
    let scale = DETECTOR_EDGE as f64 / f64::from(image.width().max(image.height()));
    let width = (f64::from(image.width()) * scale).round().max(1.0) as u32;
    let height = (f64::from(image.height()) * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(image, width, height, FilterType::Triangle);
    let mut canvas = RgbImage::new(DETECTOR_EDGE, DETECTOR_EDGE);
    image::imageops::replace(&mut canvas, &resized, 0, 0);
    Ok((
        canvas,
        [
            image.width() as f32 / width as f32,
            image.height() as f32 / height as f32,
        ],
    ))
}

fn channels(image: &RgbImage, bgr: bool) -> Vec<f32> {
    let plane = (image.width() * image.height()) as usize;
    let mut result = vec![0.0; plane * 3];
    for (index, pixel) in image.pixels().enumerate() {
        for channel in 0..3 {
            result[channel * plane + index] =
                f32::from(pixel[if bgr { 2 - channel } else { channel }]);
        }
    }
    result
}

pub fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let width = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.0);
    let height = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.0);
    let intersection = width * height;
    let union = a[2] * a[3] + b[2] * b[3] - intersection;
    if union > 0.0 {
        intersection / union
    } else {
        0.0
    }
}

fn suppress(mut faces: Vec<Face>) -> Vec<Face> {
    faces.sort_by(|a, b| b.detector_score.total_cmp(&a.detector_score));
    faces.truncate(500);
    let mut kept: Vec<Face> = Vec::new();
    for face in faces {
        if kept
            .iter()
            .all(|other| iou(&face.bounds, &other.bounds) <= 0.3)
        {
            kept.push(face);
        }
        if kept.len() == 100 {
            break;
        }
    }
    kept
}

/// Least-squares, orientation-preserving similarity from five source landmarks to SFace's template.
pub fn alignment(points: &[[f32; 2]; 5]) -> Result<[f64; 4]> {
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return Err("Non-finite landmarks".into());
    }
    let mean = |points: &[[f32; 2]; 5]| {
        [
            points.iter().map(|p| f64::from(p[0])).sum::<f64>() / 5.0,
            points.iter().map(|p| f64::from(p[1])).sum::<f64>() / 5.0,
        ]
    };
    let src = mean(points);
    let dst = mean(&TEMPLATE);
    let (mut denominator, mut dot, mut cross) = (0.0, 0.0, 0.0);
    for (p, q) in points.iter().zip(TEMPLATE.iter()) {
        let (x, y) = (f64::from(p[0]) - src[0], f64::from(p[1]) - src[1]);
        let (u, v) = (f64::from(q[0]) - dst[0], f64::from(q[1]) - dst[1]);
        denominator += x * x + y * y;
        dot += x * u + y * v;
        cross += x * v - y * u;
    }
    if denominator < 1e-6 {
        return Err("Degenerate face landmarks".into());
    }
    let a = dot / denominator;
    let b = cross / denominator;
    if a * a + b * b < 1e-12 {
        return Err("Degenerate face transform".into());
    }
    Ok([
        a,
        b,
        dst[0] - a * src[0] + b * src[1],
        dst[1] - b * src[0] - a * src[1],
    ])
}

pub fn align_crop(image: &RgbImage, points: &[[f32; 2]; 5]) -> Result<RgbImage> {
    let [a, b, tx, ty] = alignment(points)?;
    let denominator = a * a + b * b;
    Ok(RgbImage::from_fn(112, 112, |x, y| {
        let (u, v) = (f64::from(x) - tx, f64::from(y) - ty);
        let (sx, sy) = (
            (a * u + b * v) / denominator,
            (-b * u + a * v) / denominator,
        );
        let (x0, y0) = (sx.floor() as i64, sy.floor() as i64);
        let (dx, dy) = (sx - sx.floor(), sy - sy.floor());
        let mut pixel = [0.0; 3];
        for (xx, yy, weight) in [
            (x0, y0, (1.0 - dx) * (1.0 - dy)),
            (x0 + 1, y0, dx * (1.0 - dy)),
            (x0, y0 + 1, (1.0 - dx) * dy),
            (x0 + 1, y0 + 1, dx * dy),
        ] {
            if xx >= 0 && yy >= 0 && xx < i64::from(image.width()) && yy < i64::from(image.height())
            {
                let source = image.get_pixel(xx as u32, yy as u32);
                for channel in 0..3 {
                    pixel[channel] += f64::from(source[channel]) * weight;
                }
            }
        }
        Rgb(pixel.map(|v| v.round().clamp(0.0, 255.0) as u8))
    }))
}

pub fn normalize(values: &[f32]) -> Result<Vec<f32>> {
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return Err("Invalid face embedding".into());
    }
    let length = values
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    if length < 1e-12 {
        return Err("Empty face embedding".into());
    }
    Ok(values
        .iter()
        .map(|v| (f64::from(*v) / length) as f32)
        .collect())
}

pub fn cosine(a: &[f32], b: &[f32]) -> Result<f32> {
    if a.len() != b.len() {
        return Err("Incompatible face embeddings".into());
    }
    let a = normalize(a)?;
    let b = normalize(b)?;
    Ok(a.iter()
        .zip(b)
        .map(|(a, b)| a * b)
        .sum::<f32>()
        .clamp(-1.0, 1.0))
}

pub struct Engine {
    detector: Session,
    recognizer: Session,
}
impl Engine {
    /// Explicit runtime path; the engine neither downloads nor searches the network.
    pub fn load(runtime: &Path, models: &Path, threads: usize) -> Result<Self> {
        if !(1..=8).contains(&threads) {
            return Err("Use 1..8 inference threads".into());
        }
        use sha2::{Digest, Sha256};
        use std::io::Read;
        for (name, expected) in MODEL_HASHES {
            let mut file = std::fs::File::open(models.join(name))?;
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let length = file.read(&mut buffer)?;
                if length == 0 {
                    break;
                }
                digest.update(&buffer[..length]);
            }
            if format!("{:x}", digest.finalize()) != expected {
                return Err(format!("Model checksum mismatch: {name}").into());
            }
        }
        let environment = runtime_environment(runtime)?;
        let session = |path: &Path| -> Result<Session> {
            Ok(Session::builder(&environment)?
                .with_intra_threads(threads)
                .map_err(|error| error.to_string())?
                .with_inter_threads(1)
                .map_err(|error| error.to_string())?
                .with_config_entry("session.intra_op.allow_spinning", "0")
                .map_err(|error| error.to_string())?
                .with_config_entry("session.inter_op.allow_spinning", "0")
                .map_err(|error| error.to_string())?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|error| error.to_string())?
                .commit_from_file(path)?)
        };
        Ok(Self {
            detector: session(&models.join("face_detection_yunet_2023mar.onnx"))?,
            recognizer: session(&models.join("face_recognition_sface_2021dec.onnx"))?,
        })
    }

    pub fn detect(&mut self, prepared: &RgbImage) -> Result<Vec<Face>> {
        self.detect_timed(prepared, &mut photobase_media::profile::Timer::silent())
    }

    fn detect_timed(
        &mut self,
        prepared: &RgbImage,
        timing: &mut photobase_media::profile::Timer,
    ) -> Result<Vec<Face>> {
        if prepared.dimensions() != (640, 640) {
            return Err("Detector requires a 640x640 prepared image".into());
        }
        let input = Tensor::from_array(([1usize, 3, 640, 640], channels(prepared, true)))?;
        timing.begin("inference");
        let output = self.detector.run(ort::inputs![input])?;
        timing.begin("postprocess");
        let mut faces = Vec::new();
        for stride in [8usize, 16, 32] {
            let cells = 640 / stride;
            let count = cells * cells;
            let get = |prefix: &str, components: usize| -> Result<&[f32]> {
                let (_, values) = output
                    .get(format!("{prefix}_{stride}"))
                    .ok_or("Missing YuNet output")?
                    .try_extract_tensor::<f32>()?;
                if values.len() != count * components {
                    return Err("Unexpected YuNet output shape".into());
                }
                Ok(values)
            };
            let cls = get("cls", 1)?;
            let obj = get("obj", 1)?;
            let bbox = get("bbox", 4)?;
            let kps = get("kps", 10)?;
            for index in 0..count {
                if !cls[index].is_finite() || !obj[index].is_finite() {
                    continue;
                }
                let score = (cls[index].clamp(0.0, 1.0) * obj[index].clamp(0.0, 1.0)).sqrt();
                if score < 0.85 {
                    continue;
                }
                let (x, y, s) = (
                    (index % cells) as f32,
                    (index / cells) as f32,
                    stride as f32,
                );
                let width = bbox[index * 4 + 2].exp() * s;
                let height = bbox[index * 4 + 3].exp() * s;
                let bounds = [
                    (x + bbox[index * 4]) * s - width / 2.0,
                    (y + bbox[index * 4 + 1]) * s - height / 2.0,
                    width,
                    height,
                ];
                let landmarks = std::array::from_fn(|n| {
                    [
                        (x + kps[index * 10 + n * 2]) * s,
                        (y + kps[index * 10 + n * 2 + 1]) * s,
                    ]
                });
                if bounds
                    .iter()
                    .chain(landmarks.iter().flatten())
                    .any(|v| !v.is_finite())
                    || width <= 0.0
                    || height <= 0.0
                {
                    continue;
                }
                faces.push(Face {
                    bounds,
                    landmarks,
                    detector_score: score,
                });
            }
        }
        Ok(suppress(faces))
    }

    pub fn embed(&mut self, crop: &RgbImage) -> Result<Vec<f32>> {
        self.embed_timed(crop, &mut photobase_media::profile::Timer::silent())
    }

    fn embed_timed(
        &mut self,
        crop: &RgbImage,
        timing: &mut photobase_media::profile::Timer,
    ) -> Result<Vec<f32>> {
        if crop.dimensions() != (112, 112) {
            return Err("SFace requires an aligned 112x112 crop".into());
        }
        let input = Tensor::from_array(([1usize, 3, 112, 112], channels(crop, false)))?;
        timing.begin("inference");
        let output = self.recognizer.run(ort::inputs![input])?;
        timing.begin("postprocess");
        let (_, values) = output[0].try_extract_tensor::<f32>()?;
        if values.len() != 128 {
            return Err("Unexpected SFace output shape".into());
        }
        normalize(values)
    }

    pub fn analyze(&mut self, image: &RgbImage) -> Result<Analysis> {
        self.analyze_timed(image, &mut photobase_media::profile::Timer::silent())
    }

    fn analyze_timed(
        &mut self,
        image: &RgbImage,
        timing: &mut photobase_media::profile::Timer,
    ) -> Result<Analysis> {
        let started = Instant::now();
        timing.begin("prepare");
        let (prepared, scale) = detector_image(image)?;
        let detected = self.detect_timed(&prepared, timing)?;
        let detection_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let mut faces = Vec::new();
        for mut face in detected {
            timing.begin("prepare");
            let small = face.bounds[2].min(face.bounds[3]) < 20.0;
            for (index, value) in face.bounds.iter_mut().enumerate() {
                *value *= scale[index % 2];
            }
            for point in &mut face.landmarks {
                point[0] *= scale[0];
                point[1] *= scale[1];
            }
            let (embedding, review_reason) = if small {
                (None, Some("too_small_for_recognition".to_owned()))
            } else if let Ok(crop) = align_crop(image, &face.landmarks) {
                (Some(self.embed_timed(&crop, timing)?), None)
            } else {
                (None, Some("invalid_landmarks".to_owned()))
            };
            faces.push(AnalyzedFace {
                face,
                embedding,
                review_reason,
            });
        }
        Ok(Analysis {
            width: image.width(),
            height: image.height(),
            faces,
            detection_ms,
            recognition_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_recovers_known_rotation_scale_and_translation() {
        let a = 2.0f64;
        let b = 0.75f64;
        let tx = 170.0;
        let ty = -20.0;
        let points = TEMPLATE.map(|p| {
            [
                (a * f64::from(p[0]) - b * f64::from(p[1]) + tx) as f32,
                (b * f64::from(p[0]) + a * f64::from(p[1]) + ty) as f32,
            ]
        });
        let [aa, bb, xx, yy] = alignment(&points).unwrap();
        for (point, expected) in points.iter().zip(TEMPLATE) {
            let x = aa * f64::from(point[0]) - bb * f64::from(point[1]) + xx;
            let y = bb * f64::from(point[0]) + aa * f64::from(point[1]) + yy;
            assert!((x - f64::from(expected[0])).abs() < 0.0001);
            assert!((y - f64::from(expected[1])).abs() < 0.0001);
        }
        assert!(alignment(&[[1.0, 1.0]; 5]).is_err());
    }

    #[test]
    fn crop_identity_preserves_pixels_and_uses_black_border() {
        let image = RgbImage::from_fn(112, 112, |x, y| Rgb([x as u8, y as u8, 120]));
        assert_eq!(align_crop(&image, &TEMPLATE).unwrap(), image);
        let shifted = TEMPLATE.map(|p| [p[0] - 112.0, p[1]]);
        assert!(align_crop(&image, &shifted)
            .unwrap()
            .pixels()
            .all(|p| p.0 == [0, 0, 0]));
    }

    #[test]
    fn normalization_similarity_and_invalid_embeddings() {
        assert!((cosine(&[3.0, 4.0], &[6.0, 8.0]).unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]).unwrap(), 0.0);
        assert!(normalize(&[0.0, 0.0]).is_err());
        assert!(normalize(&[f32::NAN]).is_err());
        assert!(cosine(&[1.0], &[1.0, 0.0]).is_err());
    }

    #[test]
    fn letterbox_preserves_aspect_and_channel_order() {
        let image = RgbImage::from_pixel(800, 400, Rgb([10, 20, 30]));
        let (prepared, scale) = detector_image(&image).unwrap();
        assert_eq!(scale, [1.25, 1.25]);
        assert_eq!(prepared.get_pixel(0, 319).0, [10, 20, 30]);
        assert_eq!(prepared.get_pixel(0, 320).0, [0, 0, 0]);
        assert_eq!(&channels(&image, false)[..3], &[10.0, 10.0, 10.0]);
        assert_eq!(&channels(&image, true)[..3], &[30.0, 30.0, 30.0]);
    }
}
