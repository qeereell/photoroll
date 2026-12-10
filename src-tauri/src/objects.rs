use image::{imageops, RgbImage};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};
use photobase_core::Result;
use photobase_media::profile::{self, Timer};
use serde::Deserialize;
use std::path::Path;

const MODEL: &[u8] = include_bytes!("../../assets/object-model/tinyclip-vision.onnx");
const LABELS: &str = include_str!("../../assets/object-model/tinyclip-labels.json");
const EDGE: usize = 224;
const MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
const STD: [f32; 3] = [0.26862954, 0.26130258, 0.27577711];

#[derive(Deserialize)]
struct Label {
    bit: i64,
    threshold: f32,
    direction: Vec<f32>,
}

pub struct Analyzer {
    session: Session,
    labels: [Label; 4],
}

impl Analyzer {
    pub fn load(runtime: &Path) -> Result<Self> {
        let environment = photobase_faces::runtime_environment(runtime)?;
        let inference_threads = if std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() >= 8) {
            4
        } else {
            2
        };
        let session = Session::builder(&environment)?
            .with_intra_threads(inference_threads)
            .map_err(|error| error.to_string())?
            .with_inter_threads(1)
            .map_err(|error| error.to_string())?
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .map_err(|error| error.to_string())?
            .with_config_entry("session.inter_op.allow_spinning", "0")
            .map_err(|error| error.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|error| error.to_string())?
            .commit_from_memory(MODEL)?;
        Ok(Self {
            session,
            labels: serde_json::from_str(LABELS)?,
        })
    }

    pub fn classify(&mut self, thumbnail: &Path, timing: &mut Timer) -> Result<i64> {
        timing.begin("decode_thumbnail");
        let mut io = 0;
        let reader = profile::file_io(std::fs::File::open(thumbnail)?, &mut io);
        let frame =
            image::load(std::io::BufReader::new(reader), image::ImageFormat::Jpeg)?.into_rgb8();
        timing.io("thumbnail_read", io);
        let full = self.scores(&frame, timing)?;
        // A second view gives trees and sky in the background more pixels.
        // The entire frame is always included, including for the animal labels.
        let height = (frame.height() * 3 / 5).max(1);
        let upper = imageops::crop_imm(&frame, 0, 0, frame.width(), height).to_image();
        let background = self.scores(&upper, timing)?;
        Ok(self.labels.iter().enumerate().fold(0, |mask, (i, label)| {
            let score = if label.bit >= 4 {
                full[i].max(background[i])
            } else {
                full[i]
            };
            if score >= label.threshold {
                mask | label.bit
            } else {
                mask
            }
        }))
    }

    fn scores(&mut self, frame: &RgbImage, timing: &mut Timer) -> Result<[f32; 4]> {
        timing.begin("prepare");
        let resized = imageops::resize(frame, EDGE as u32, EDGE as u32, imageops::CatmullRom);
        let plane = EDGE * EDGE;
        let mut pixels = vec![0.0f32; 3 * plane];
        for (i, pixel) in resized.pixels().enumerate() {
            for c in 0..3 {
                pixels[c * plane + i] = (f32::from(pixel[c]) / 255.0 - MEAN[c]) / STD[c];
            }
        }
        let input = Tensor::from_array(([1usize, 3, EDGE, EDGE], pixels))?;
        timing.begin("inference");
        let output = self.session.run(ort::inputs![input])?;
        timing.begin("postprocess");
        let (_, embedding) = output["image_embeds"].try_extract_tensor::<f32>()?;
        if self.labels.iter().any(|label| label.direction.len() != embedding.len()) {
            return Err("Размер результата модели объектов не совпадает с параметрами меток".into());
        }
        Ok(std::array::from_fn(|i| {
            embedding.iter().zip(&self.labels[i].direction).map(|(x, y)| x * y).sum()
        }))
    }
}
