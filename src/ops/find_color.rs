// 取色块：在图里找某个 HSV 区间连成片的区域（按钮、图标、状态灯）。
use super::color::{hsv_hit, validate_hsv};
use super::{load, resolve_output, save};
use anyhow::Result;
use image::{GrayImage, Luma};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct FindColorParams {
    pub image: String,
    /// 色相下界（0–360）
    pub min_h: f32,
    /// 色相上界（0–360）
    pub max_h: f32,
    #[serde(default)]
    pub min_s: Option<f32>,
    #[serde(default)]
    pub max_s: Option<f32>,
    #[serde(default)]
    pub min_v: Option<f32>,
    #[serde(default)]
    pub max_v: Option<f32>,
    /// 最小面积（像素），滤掉噪点
    #[serde(default)]
    pub min_area: Option<u32>,
    #[serde(default)]
    pub max_results: Option<usize>,
    /// 可选：把命中的色块画框输出到这张图
    #[serde(default)]
    pub output: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Blob {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub area: u32,
    /// 色块内像素的平均颜色
    pub mean_rgb: [u8; 3],
}

pub fn find_color(p: &FindColorParams) -> Result<Vec<Blob>> {
    let input = PathBuf::from(&p.image);
    let img = load(&input)?;
    let min_s = p.min_s.unwrap_or(0.0);
    let max_s = p.max_s.unwrap_or(1.0);
    let min_v = p.min_v.unwrap_or(0.0);
    let max_v = p.max_v.unwrap_or(1.0);
    validate_hsv(p.min_h, p.max_h, min_s, max_s, min_v, max_v)?;

    // 先做掩膜，再做连通域标记。
    let mut mask = GrayImage::new(img.width(), img.height());
    for (m, s) in mask.pixels_mut().zip(img.pixels()) {
        if hsv_hit(s.0[0], s.0[1], s.0[2], p.min_h, p.max_h, min_s, max_s, min_v, max_v) {
            *m = Luma([255]);
        }
    }
    let labels = imageproc::region_labelling::connected_components(
        &mask,
        imageproc::region_labelling::Connectivity::Eight,
        Luma([0]),
    );

    let mut stats: HashMap<u32, (u32, i32, i32, i32, i32, u64, u64, u64)> = HashMap::new();
    for (x, y, l) in labels.enumerate_pixels() {
        let label = l.0[0];
        if label == 0 {
            continue;
        }
        let e = stats.entry(label).or_insert((0, i32::MAX, i32::MAX, i32::MIN, i32::MIN, 0, 0, 0));
        e.0 += 1;
        e.1 = e.1.min(x as i32);
        e.2 = e.2.min(y as i32);
        e.3 = e.3.max(x as i32);
        e.4 = e.4.max(y as i32);
        let px = img.get_pixel(x, y).0;
        e.5 += px[0] as u64;
        e.6 += px[1] as u64;
        e.7 += px[2] as u64;
    }

    let min_area = p.min_area.unwrap_or(1);
    let mut blobs: Vec<Blob> = stats
        .into_iter()
        .filter(|(_, v)| v.0 >= min_area)
        .map(|(_, v)| Blob {
            x: v.1,
            y: v.2,
            w: (v.3 - v.1 + 1) as u32,
            h: (v.4 - v.2 + 1) as u32,
            area: v.0,
            mean_rgb: [
                (v.5 / v.0 as u64) as u8,
                (v.6 / v.0 as u64) as u8,
                (v.7 / v.0 as u64) as u8,
            ],
        })
        .collect();
    blobs.sort_by(|a, b| b.area.cmp(&a.area).then(a.y.cmp(&b.y)).then(a.x.cmp(&b.x)));
    if let Some(m) = p.max_results {
        blobs.truncate(m);
    }

    // 可选：把框画出来存盘，方便人眼确认。
    if !p.output.trim().is_empty() {
        let mut marked = img.clone();
        for b in &blobs {
            let rect = imageproc::rect::Rect::at(b.x, b.y).of_size(b.w, b.h);
            imageproc::drawing::draw_hollow_rect_mut(&mut marked, rect, image::Rgba([255, 0, 0, 255]));
        }
        let out = resolve_output(&input, &p.output, "find-color");
        save(&marked, &out, None)?;
    }
    Ok(blobs)
}
