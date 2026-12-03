// 图像插件的公共类型与工具函数。
//
// 所有算子统一在 RGBA8 上工作：读图时转成 RGBA8，写回时按扩展名决定格式。
// 模板匹配内部再转灰度（image::imageops::grayscale）。
pub mod annotate;
pub mod color;
pub mod convert;
pub mod crop;
pub mod draw;
pub mod drawing;
pub mod find_color;
pub mod match_tool;
pub mod matching;

use anyhow::{bail, Context, Result};
use image::RgbaImage;
use std::path::{Path, PathBuf};

/// 读图：统一转成 RGBA8。
pub fn load(path: &Path) -> Result<RgbaImage> {
    let reader = image::ImageReader::open(path)
        .with_context(|| format!("打不开文件: {}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("识别不了图片格式: {}", path.display()))?;
    let img = reader
        .decode()
        .with_context(|| format!("解码图片失败: {}", path.display()))?;
    Ok(img.to_rgba8())
}

/// 存图结果（回给调用方的结构）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct Saved {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub format: String,
}

/// 支持的输出格式（webp 只解码不编码，见 save）。
pub const FORMATS: &str = "jpeg/png/gif/tiff/bmp/webp";

/// 存图：格式按扩展名推断，jpeg 可带质量。
pub fn save(img: &RgbaImage, path: &Path, quality: Option<u8>) -> Result<Saved> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (format, name) = match ext.as_str() {
        "jpg" | "jpeg" => (image::ImageFormat::Jpeg, "jpeg"),
        "png" => (image::ImageFormat::Png, "png"),
        "gif" => (image::ImageFormat::Gif, "gif"),
        "tiff" | "tif" => (image::ImageFormat::Tiff, "tiff"),
        "bmp" => (image::ImageFormat::Bmp, "bmp"),
        "webp" => (image::ImageFormat::WebP, "webp"),
        "" => (image::ImageFormat::Png, "png"),
        other => bail!("不支持的输出格式: .{other}（支持 {FORMATS}）"),
    };
    if format == image::ImageFormat::WebP {
        // image 0.25 的 webp feature 只实现了解码器，编码会 panic → 明确报错。
        bail!("当前构建不支持 WebP 编码（image 0.25 只有解码器），请改用 png/jpeg");
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("建不了输出目录: {}", parent.display()))?;
        }
    }
    match format {
        image::ImageFormat::Jpeg => {
            let q = quality.unwrap_or(90).clamp(1, 100);
            let mut out = std::fs::File::create(path)
                .with_context(|| format!("写不了输出文件: {}", path.display()))?;
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q);
            encoder.encode_image(img)?;
        }
        other => {
            img.save_with_format(path, other)
                .with_context(|| format!("写不了输出文件: {}", path.display()))?;
        }
    }
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(Saved {
        path: path.display().to_string(),
        width: img.width(),
        height: img.height(),
        bytes,
        format: name.to_string(),
    })
}

/// 输出路径：调用方给了就用给的；没给就落在临时目录里，别去动输入文件旁边。
pub fn resolve_output(input: &Path, output: &str, suffix: &str) -> PathBuf {
    let given = output.trim();
    if !given.is_empty() {
        return PathBuf::from(given);
    }
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_string());
    let dir = std::env::temp_dir().join("npa-image");
    dir.join(format!("{stem}-{suffix}.png"))
}

/// 解析 "#RRGGBB" / "#RRGGBBAA" / "RRGGBB" 形式的颜色。
pub fn parse_color(text: &str) -> Result<[u8; 4]> {
    let raw = text.trim().trim_start_matches('#');
    if !raw.chars().all(|c| c.is_ascii_hexdigit()) || raw.len() != 6 && raw.len() != 8 {
        bail!("颜色格式不对: {text}（用 #RRGGBB 或 #RRGGBBAA）");
    }
    let v = u32::from_str_radix(raw, 16).with_context(|| format!("颜色解析失败: {text}"))?;
    // 6 位是 #RRGGBB，8 位是 #RRGGBBAA——两者的移位不一样，不能共用一套。
    let [r, g, b, a] = if raw.len() == 8 {
        [
            ((v >> 24) & 0xff) as u8,
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
        ]
    } else {
        [
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
            255,
        ]
    };
    Ok([r, g, b, a])
}

/// RGB → HSV（h: 0–360，s/v: 0–1）。
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let mut h = 0.0;
    if delta > 1e-6 {
        if max == rf {
            h = 60.0 * (((gf - bf) / delta) % 6.0);
        } else if max == gf {
            h = 60.0 * (((bf - rf) / delta) + 2.0);
        } else {
            h = 60.0 * (((rf - gf) / delta) + 4.0);
        }
    }
    if h < 0.0 {
        h += 360.0;
    }
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (h, s, max)
}

/// HSV → RGB（h: 0–360，s/v: 0–1）。
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        (((r + m) * 255.0).round() as i32).clamp(0, 255) as u8,
        (((g + m) * 255.0).round() as i32).clamp(0, 255) as u8,
        (((b + m) * 255.0).round() as i32).clamp(0, 255) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析六位颜色() {
        assert_eq!(parse_color("#00FF00").unwrap(), [0, 255, 0, 255]);
        assert_eq!(parse_color("#0088FF").unwrap(), [0, 136, 255, 255]);
        assert_eq!(parse_color("#DC1E1E").unwrap(), [220, 30, 30, 255]);
        assert_eq!(parse_color("000000").unwrap(), [0, 0, 0, 255]);
    }

    #[test]
    fn 解析八位颜色() {
        assert_eq!(parse_color("#00FF0080").unwrap(), [0, 255, 0, 128]);
        assert_eq!(parse_color("#11223344").unwrap(), [0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn 颜色格式不对要报错() {
        assert!(parse_color("#FFF").is_err());
        assert!(parse_color("zzzzzz").is_err());
        assert!(parse_color("#1234567").is_err());
    }
}
