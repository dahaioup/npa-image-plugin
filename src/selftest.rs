// 自检：造几张测试图，把七个工具全跑一遍，确认端到端能通。
//
// 用法：npa-image selftest
use crate::ops;
use crate::tools;
use anyhow::{bail, Result};
use image::RgbaImage;
use serde_json::json;

/// 造一张 400×300 的底图：白底 + 一个红色条纹方块（100,80 起，120×60）。
fn make_base() -> RgbaImage {
    let mut img = RgbaImage::new(400, 300);
    for p in img.pixels_mut() {
        p.0 = [255, 255, 255, 255];
    }
    for y in 80..140u32 {
        for x in 100..220u32 {
            // 斜条纹：让模板有纹理（纯色模板的方差为 0，ZNCC 无意义）
            let stripe = ((x + y) / 8) % 2 == 0;
            let color = if stripe {
                image::Rgba([220, 30, 30, 255])
            } else {
                image::Rgba([150, 10, 10, 255])
            };
            img.put_pixel(x, y, color);
        }
    }
    img
}

pub fn run() -> Result<()> {
    let dir = std::env::temp_dir().join("npa-image-selftest");
    std::fs::create_dir_all(&dir)?;
    let base_path = dir.join("base.png");
    let tpl_path = dir.join("template.png");

    let base = make_base();
    ops::save(&base, &base_path, None)?;
    // 模板 = 图里那块（裁出来）
    let tpl = image::imageops::crop_imm(&base, 100, 80, 120, 60).to_image();
    ops::save(&tpl, &tpl_path, None)?;
    println!("测试底图: {}", base_path.display());
    println!("测试模板: {}", tpl_path.display());

    // 1) 格式转换
    let out_jpg = dir.join("out.jpg");
    let r = tools::call(
        "convert",
        json!({"input": base_path.to_str().unwrap(), "output": out_jpg.to_str().unwrap()}),
    )?;
    println!("image.convert → {}", r);

    // 2) 色彩处理：灰度 + 阈值
    let out_gray = dir.join("gray.png");
    let r = tools::call(
        "color",
        json!({
            "input": base_path.to_str().unwrap(),
            "output": out_gray.to_str().unwrap(),
            "ops": [{"op": "grayscale"}, {"op": "threshold", "value": 150}]
        }),
    )?;
    println!("image.color → {}", r);

    // 3) 裁剪
    let out_crop = dir.join("crop.png");
    let r = tools::call(
        "crop",
        json!({
            "input": base_path.to_str().unwrap(),
            "output": out_crop.to_str().unwrap(),
            "region": {"x": 90, "y": 70, "width": 140, "height": 80}
        }),
    )?;
    println!("image.crop → {}", r);

    // 4) 标注
    let out_anno = dir.join("annotated.png");
    let r = tools::call(
        "annotate",
        json!({
            "input": base_path.to_str().unwrap(),
            "output": out_anno.to_str().unwrap(),
            "annotations": [{"x": 100, "y": 80, "width": 120, "height": 60, "label": "目标 TARGET"}]
        }),
    )?;
    println!("image.annotate → {}", r);

    // 5) 矢量绘制
    let out_draw = dir.join("drawn.png");
    let r = tools::call(
        "draw",
        json!({
            "input": base_path.to_str().unwrap(),
            "output": out_draw.to_str().unwrap(),
            "shapes": [
                {"type": "line", "from": [10, 10], "to": [390, 290]},
                {"type": "fill_polygon", "points": [[200, 200], [300, 200], [250, 280]], "even_odd": false},
                {"type": "arrow", "from": [20, 250], "to": [180, 250]}
            ],
            "stroke": "#00FF00",
            "fill": "#0088FF",
            "stroke_width": 3
        }),
    )?;
    println!("image.draw → {}", r);

    // 6) 模板匹配：应当命中 (100,80)
    let r = tools::call(
        "match",
        json!({
            "image": base_path.to_str().unwrap(),
            "template": tpl_path.to_str().unwrap(),
            "threshold": 0.7
        }),
    )?;
    println!("image.match → {}", r);
    let hits = r.as_array().cloned().unwrap_or_default();
    if hits.is_empty() {
        bail!("自检失败：模板匹配没命中");
    }
    let first = &hits[0];
    let x = first["x"].as_i64().unwrap_or(-1);
    let y = first["y"].as_i64().unwrap_or(-1);
    let score = first["score"].as_f64().unwrap_or(0.0);
    if (x - 100).abs() > 3 || (y - 80).abs() > 3 {
        bail!("自检失败：模板匹配坐标偏差过大 ({x}, {y})");
    }
    println!("  命中坐标 ({x}, {y})，得分 {score:.4}");

    // 7) 取色块：红色区域
    let r = tools::call(
        "find_color",
        json!({
            "image": base_path.to_str().unwrap(),
            "min_h": 0, "max_h": 12,
            "min_s": 0.5, "max_s": 1.0,
            "min_v": 0.2, "max_v": 1.0,
            "min_area": 100
        }),
    )?;
    println!("image.find_color → {}", r);
    let blobs = r.as_array().cloned().unwrap_or_default();
    if blobs.is_empty() {
        bail!("自检失败：取色块没找到红色区域");
    }
    println!("  找到 {} 个色块", blobs.len());

    println!("自检通过。产物在 {}", dir.display());
    Ok(())
}
