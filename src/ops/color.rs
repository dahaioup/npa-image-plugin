// 色彩处理：一串算子按顺序作用在图上。
//
// 支持的算子：灰度 / 反色 / 亮度 / 对比度 / 饱和度 / 二值化阈值 / 高斯模糊 /
// 锐化（USM）/ HSV 选区 / 开运算 / 闭运算。
use super::{hsv_to_rgb, load, resolve_output, rgb_to_hsv, save, Saved};
use anyhow::{bail, Result};
use image::RgbaImage;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ColorOp {
    /// 灰度
    Grayscale,
    /// 反色（保留 alpha）
    Invert,
    /// 亮度，-1.0 ~ 1.0
    Brightness { amount: f32 },
    /// 对比度，-1.0 ~ 1.0
    Contrast { amount: f32 },
    /// 饱和度，-1.0 ~ 1.0
    Saturation { amount: f32 },
    /// 二值化阈值（按亮度）
    Threshold { value: u8 },
    /// 高斯模糊
    Blur { sigma: f32 },
    /// 锐化（USM）：sigma 为半径，amount 为强度
    Sharpen { sigma: f32, amount: f32 },
    /// HSV 选区：范围内保留，范围外按 mode 处理
    HsvRange {
        min_h: f32,
        max_h: f32,
        #[serde(default)]
        min_s: Option<f32>,
        #[serde(default)]
        max_s: Option<f32>,
        #[serde(default)]
        min_v: Option<f32>,
        #[serde(default)]
        max_v: Option<f32>,
        /// mask（范围外透明，默认）/ keep（范围外变黑）
        #[serde(default)]
        mode: Option<String>,
    },
    /// 开运算（先腐蚀后膨胀），去噪点
    MorphOpen { radius: u8 },
    /// 闭运算（先膨胀后腐蚀），补空洞
    MorphClose { radius: u8 },
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColorParams {
    pub input: String,
    #[serde(default)]
    pub output: String,
    /// 算子列表，按顺序执行
    pub ops: Vec<ColorOp>,
    /// jpeg 质量
    #[serde(default)]
    pub quality: Option<u8>,
}

pub fn color(p: &ColorParams) -> Result<Saved> {
    let input = PathBuf::from(&p.input);
    let mut img = load(&input)?;
    for op in &p.ops {
        img = apply(img, op)?;
    }
    let out = resolve_output(&input, &p.output, "color");
    save(&img, &out, p.quality)
}

/// 单个算子。
pub fn apply(img: RgbaImage, op: &ColorOp) -> Result<RgbaImage> {
    match op {
        ColorOp::Grayscale => Ok(grayscale_rgba(&img)),
        ColorOp::Invert => {
            let mut out = img;
            for p in out.pixels_mut() {
                p.0[0] = 255 - p.0[0];
                p.0[1] = 255 - p.0[1];
                p.0[2] = 255 - p.0[2];
            }
            Ok(out)
        }
        ColorOp::Brightness { amount } => {
            let delta = amount.clamp(-1.0, 1.0) * 255.0;
            let mut out = img;
            for p in out.pixels_mut() {
                for c in p.0[..3].iter_mut() {
                    *c = (*c as f32 + delta).round().clamp(0.0, 255.0) as u8;
                }
            }
            Ok(out)
        }
        ColorOp::Contrast { amount } => {
            let factor = (1.0 + amount.clamp(-1.0, 1.0)).max(0.0);
            let mut out = img;
            for p in out.pixels_mut() {
                for c in p.0[..3].iter_mut() {
                    *c = ((*c as f32 - 128.0) * factor + 128.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            Ok(out)
        }
        ColorOp::Saturation { amount } => {
            let factor = 1.0 + amount.clamp(-1.0, 1.0);
            let mut out = img;
            for p in out.pixels_mut() {
                let (h, s, v) = rgb_to_hsv(p.0[0], p.0[1], p.0[2]);
                let (r, g, b) = hsv_to_rgb(h, (s * factor).clamp(0.0, 1.0), v);
                p.0[0] = r;
                p.0[1] = g;
                p.0[2] = b;
            }
            Ok(out)
        }
        ColorOp::Threshold { value } => {
            let mut out = img;
            for p in out.pixels_mut() {
                let l = luma(p.0[0], p.0[1], p.0[2]);
                let v = if l > *value { 255 } else { 0 };
                p.0[0] = v;
                p.0[1] = v;
                p.0[2] = v;
            }
            Ok(out)
        }
        ColorOp::Blur { sigma } => {
            if *sigma <= 0.0 {
                return Ok(img);
            }
            Ok(image::imageops::blur(&img, *sigma))
        }
        ColorOp::Sharpen { sigma, amount } => {
            if *sigma <= 0.0 || *amount == 0.0 {
                return Ok(img);
            }
            // image 0.25 没有 sharpen，这里自己做 USM：原图 + amount×(原图 - 模糊图)
            let blurred = image::imageops::blur(&img, *sigma);
            let mut out = img;
            for (dst, src) in out.pixels_mut().zip(blurred.pixels()) {
                for ch in 0..3 {
                    let base = src.0[ch] as f32;
                    let detail = dst.0[ch] as f32 - base;
                    dst.0[ch] = (dst.0[ch] as f32 + amount * detail)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            Ok(out)
        }
        ColorOp::HsvRange {
            min_h,
            max_h,
            min_s,
            max_s,
            min_v,
            max_v,
            mode,
        } => {
            let mask_mode = !matches!(mode.as_deref(), Some("keep"));
            let (min_s, max_s) = (min_s.unwrap_or(0.0), max_s.unwrap_or(1.0));
            let (min_v, max_v) = (min_v.unwrap_or(0.0), max_v.unwrap_or(1.0));
            let mut out = img;
            for p in out.pixels_mut() {
                let (h, s, v) = rgb_to_hsv(p.0[0], p.0[1], p.0[2]);
                let hit = hue_in(h, *min_h, *max_h) && s >= min_s && s <= max_s && v >= min_v && v <= max_v;
                if !hit {
                    if mask_mode {
                        p.0[3] = 0;
                    } else {
                        p.0[0] = 0;
                        p.0[1] = 0;
                        p.0[2] = 0;
                    }
                }
            }
            Ok(out)
        }
        ColorOp::MorphOpen { radius } | ColorOp::MorphClose { radius } => {
            if *radius == 0 {
                return Ok(img);
            }
            let gray = image::imageops::grayscale(&img);
            let morphed = if matches!(op, ColorOp::MorphOpen { .. }) {
                imageproc::morphology::open(&gray, imageproc::distance_transform::Norm::L1, *radius)
            } else {
                imageproc::morphology::close(&gray, imageproc::distance_transform::Norm::L1, *radius)
            };
            Ok(gray_to_rgba(&morphed, &img))
        }
    }
}

/// 色相是否落在区间内（支持跨 0 的区间，比如 350–10 表示红色环绕）。
fn hue_in(h: f32, min_h: f32, max_h: f32) -> bool {
    let (min_h, max_h) = (min_h.rem_euclid(360.0), max_h.rem_euclid(360.0));
    if min_h <= max_h {
        h >= min_h && h <= max_h
    } else {
        h >= min_h || h <= max_h
    }
}

fn luma(r: u8, g: u8, b: u8) -> u8 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// 灰度图转 RGBA，保留原图的 alpha。
fn gray_to_rgba(gray: &image::GrayImage, src: &RgbaImage) -> RgbaImage {
    let mut out = image::RgbaImage::new(gray.width(), gray.height());
    for (dst, (g, s)) in out.pixels_mut().zip(gray.iter().zip(src.pixels())) {
        let g = *g;
        dst.0 = [g, g, g, s.0[3]];
    }
    out
}

/// RGBA 转灰度（保留 alpha）。
pub fn grayscale_rgba(img: &RgbaImage) -> RgbaImage {
    let mut out = image::RgbaImage::new(img.width(), img.height());
    for (dst, s) in out.pixels_mut().zip(img.pixels()) {
        let g = luma(s.0[0], s.0[1], s.0[2]);
        dst.0 = [g, g, g, s.0[3]];
    }
    out
}

/// 供取色块算子复用的 HSV 判定。
pub fn hsv_hit(r: u8, g: u8, b: u8, min_h: f32, max_h: f32, min_s: f32, max_s: f32, min_v: f32, max_v: f32) -> bool {
    let (h, s, v) = rgb_to_hsv(r, g, b);
    hue_in(h, min_h, max_h) && s >= min_s && s <= max_s && v >= min_v && v <= max_v
}

/// 校验 HSV 区间是否合法。
pub fn validate_hsv(min_h: f32, max_h: f32, min_s: f32, max_s: f32, min_v: f32, max_v: f32) -> Result<()> {
    if !(0.0..=360.0).contains(&min_h) || !(0.0..=360.0).contains(&max_h) {
        bail!("色相范围必须在 0–360 之间");
    }
    if min_s > max_s || min_v > max_v {
        bail!("HSV 区间的下界不能大于上界");
    }
    Ok(())
}
