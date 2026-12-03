// 标注：给图上的目标画框 + 文字标签。
use super::drawing::{draw_shapes, draw_text, Shape};
use super::{load, parse_color, resolve_output, save, Saved};
use crate::font;
use anyhow::Result;
use image::Rgba;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct Annotation {
    /// 框左上角 x
    pub x: i32,
    /// 框左上角 y
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// 框上方的文字标签
    #[serde(default)]
    pub label: Option<String>,
    /// 框的颜色，#RRGGBB，默认红
    #[serde(default)]
    pub color: Option<String>,
    /// 标签颜色，默认黄
    #[serde(default)]
    pub label_color: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AnnotateParams {
    pub input: String,
    #[serde(default)]
    pub output: String,
    pub annotations: Vec<Annotation>,
    /// 指定字体路径；留空按字体解析链找
    #[serde(default)]
    pub font_path: Option<String>,
    /// 字号（像素），默认 16
    #[serde(default)]
    pub font_size: Option<f32>,
    /// 框线粗细，默认 2
    #[serde(default)]
    pub stroke_width: Option<u32>,
}

/// 标注结果：存图信息 + 实际用到的字体来源。
#[derive(Debug, Clone, serde::Serialize)]
pub struct AnnotateOutcome {
    #[serde(flatten)]
    pub saved: Saved,
    /// 画文字时实际用到的字体（路径），没画文字时为空
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

pub fn annotate(p: &AnnotateParams) -> Result<AnnotateOutcome> {
    let input = PathBuf::from(&p.input);
    let mut img = load(&input)?;
    let mut font_source: Option<String> = None;

    let mut shapes = Vec::new();
    for a in &p.annotations {
        shapes.push(Shape::Rect {
            x: a.x as f32,
            y: a.y as f32,
            w: a.width as f32,
            h: a.height as f32,
            filled: false,
        });
    }
    let stroke = match p.annotations.iter().find_map(|a| a.color.clone()) {
        Some(c) => {
            let [r, g, b, _] = parse_color(&c)?;
            Rgba([r, g, b, 255])
        }
        None => Rgba([255, 0, 0, 255]),
    };
    let stroke_width = p.stroke_width.unwrap_or(2);
    if !shapes.is_empty() {
        draw_shapes(&mut img, &shapes, stroke, stroke, stroke_width)?;
    }

    // 有标签才需要字体
    let labels: Vec<&Annotation> = p.annotations.iter().filter(|a| a.label.is_some()).collect();
    if !labels.is_empty() {
        let sample: String = labels
            .iter()
            .filter_map(|a| a.label.clone())
            .collect::<Vec<_>>()
            .join("");
        let resolved = font::require(p.font_path.as_deref(), &sample)?;
        font_source = Some(resolved.source.clone());
        let size = p.font_size.unwrap_or(16.0);
        for a in &labels {
            let label = a.label.clone().unwrap_or_default();
            if label.is_empty() {
                continue;
            }
            let color = match a.label_color.as_deref() {
                Some(c) => {
                    let [r, g, b, _] = parse_color(c)?;
                    Rgba([r, g, b, 255])
                }
                None => Rgba([255, 235, 0, 255]),
            };
            // 标签放在框的上方；顶到画布顶端就放到框内。
            let tx = a.x as f32;
            let ty = if a.y as f32 - size * 1.2 >= 0.0 {
                a.y as f32 - size * 1.2
            } else {
                a.y as f32 + 2.0
            };
            draw_text(&mut img, &resolved.font, &label, tx, ty, size, color)?;
        }
    }

    let out = resolve_output(&input, &p.output, "annotate");
    let saved = save(&img, &out, None)?;
    Ok(AnnotateOutcome { saved, font: font_source })
}
