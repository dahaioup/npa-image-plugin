// 格式转换 + 尺寸调整。
use super::{load, resolve_output, save, Saved};
use anyhow::{bail, Result};
use image::imageops::FilterType;
use image::RgbaImage;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct Resize {
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// exact（拉伸到指定尺寸）/ contain（等比缩放，整体落在框内）/ cover（等比缩放到盖住框，再居中裁切）
    #[serde(default)]
    pub fit: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConvertParams {
    /// 输入图片路径
    pub input: String,
    /// 输出图片路径；留空则落到临时目录
    #[serde(default)]
    pub output: String,
    /// auto（按输出扩展名）/ jpeg / png / gif / tiff / bmp
    #[serde(default)]
    pub format: Option<String>,
    /// jpeg 质量 1–100
    #[serde(default)]
    pub quality: Option<u8>,
    #[serde(default)]
    pub resize: Option<Resize>,
}

/// 格式名 → 输出扩展名。
fn ext_of(format: &str) -> Result<&'static str> {
    match format.trim().to_ascii_lowercase().as_str() {
        "auto" | "" => Ok(""),
        "jpeg" | "jpg" => Ok("jpg"),
        "png" => Ok("png"),
        "gif" => Ok("gif"),
        "tiff" | "tif" => Ok("tiff"),
        "bmp" => Ok("bmp"),
        "webp" => Ok("webp"),
        other => bail!("不支持的输出格式: {other}（支持 jpeg/png/gif/tiff/bmp/webp）"),
    }
}

pub fn convert(p: &ConvertParams) -> Result<Saved> {
    let input = PathBuf::from(&p.input);
    let mut img = load(&input)?;
    if let Some(rs) = &p.resize {
        img = resize(img, rs)?;
    }
    let mut out = resolve_output(&input, &p.output, "convert");
    if let Some(fmt) = &p.format {
        let ext = ext_of(fmt)?;
        if !ext.is_empty() {
            out.set_extension(ext);
        }
    }
    save(&img, &out, p.quality)
}

fn resize(img: RgbaImage, r: &Resize) -> Result<RgbaImage> {
    let (iw, ih) = (img.width(), img.height());
    let fit = r.fit.clone().unwrap_or_else(|| "contain".to_string());
    match fit.as_str() {
        "exact" => {
            let w = r.width.unwrap_or(iw).max(1);
            let h = r.height.unwrap_or(ih).max(1);
            Ok(image::imageops::resize(&img, w, h, FilterType::Triangle))
        }
        "cover" => {
            let w = r.width.ok_or_else(|| anyhow::anyhow!("fit=cover 需要 width"))?.max(1);
            let h = r.height.ok_or_else(|| anyhow::anyhow!("fit=cover 需要 height"))?.max(1);
            let scale = (w as f64 / iw as f64).max(h as f64 / ih as f64);
            let sw = ((iw as f64 * scale).round() as u32).max(w);
            let sh = ((ih as f64 * scale).round() as u32).max(h);
            let scaled = image::imageops::resize(&img, sw, sh, FilterType::Triangle);
            let ox = (sw - w) / 2;
            let oy = (sh - h) / 2;
            Ok(image::imageops::crop_imm(&scaled, ox, oy, w, h).to_image())
        }
        "contain" => {
            // 等比缩放到能放进目标框；只给一边时按那一边算。
            let scale = match (r.width, r.height) {
                (Some(w), Some(h)) => (w as f64 / iw as f64).min(h as f64 / ih as f64),
                (Some(w), None) => w as f64 / iw as f64,
                (None, Some(h)) => h as f64 / ih as f64,
                (None, None) => bail!("resize 需要 width 或 height"),
            };
            let w = ((iw as f64 * scale).round() as u32).max(1);
            let h = ((ih as f64 * scale).round() as u32).max(1);
            Ok(image::imageops::resize(&img, w, h, FilterType::Triangle))
        }
        other => bail!("未知的 fit 模式: {other}（支持 exact/contain/cover）"),
    }
}
