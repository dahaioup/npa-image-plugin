// 裁剪。
use super::{load, resolve_output, save, Saved};
use anyhow::{bail, Result};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct Region {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CropParams {
    pub input: String,
    #[serde(default)]
    pub output: String,
    pub region: Region,
}

pub fn crop(p: &CropParams) -> Result<Saved> {
    let input = PathBuf::from(&p.input);
    let img = load(&input)?;
    let r = &p.region;
    if r.width == 0 || r.height == 0 {
        bail!("裁剪区域宽高不能为 0");
    }
    if r.x < 0 || r.y < 0 {
        bail!("裁剪区域坐标不能为负: ({}, {})", r.x, r.y);
    }
    let x = r.x as u32;
    let y = r.y as u32;
    if x + r.width > img.width() || y + r.height > img.height() {
        bail!(
            "裁剪区域超出图片范围: 区域 ({}, {}, {}, {})，图片 {}×{}",
            r.x,
            r.y,
            r.width,
            r.height,
            img.width(),
            img.height()
        );
    }
    let out_img = image::imageops::crop_imm(&img, x, y, r.width, r.height).to_image();
    let out = resolve_output(&input, &p.output, "crop");
    save(&out_img, &out, None)
}
