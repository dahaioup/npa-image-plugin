// 矢量绘制：直线、曲线、填充区域、矩形、椭圆、圆、箭头。
use super::drawing::{draw_shapes, Shape};
use super::{load, parse_color, resolve_output, save, Saved};
use anyhow::Result;
use image::Rgba;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ShapeSpec {
    /// 直线
    Line { from: [f32; 2], to: [f32; 2] },
    /// 三次贝塞尔曲线
    Curve {
        from: [f32; 2],
        to: [f32; 2],
        control_a: [f32; 2],
        control_b: [f32; 2],
    },
    /// 填充多边形（points 是顶点，闭合）
    FillPolygon {
        points: Vec<[f32; 2]>,
        /// true=奇偶规则（凹口挖空），false=非零规则（实心）
        #[serde(default)]
        even_odd: bool,
    },
    /// 矩形
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        filled: bool,
    },
    /// 椭圆
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        #[serde(default)]
        filled: bool,
    },
    /// 圆
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        #[serde(default)]
        filled: bool,
    },
    /// 箭头（直线 + 箭头头部）
    Arrow { from: [f32; 2], to: [f32; 2] },
}

#[derive(Debug, Clone, Deserialize)]
pub struct DrawParams {
    pub input: String,
    #[serde(default)]
    pub output: String,
    pub shapes: Vec<ShapeSpec>,
    /// 描边色 #RRGGBB，默认红
    #[serde(default)]
    pub stroke: Option<String>,
    /// 填充色 #RRGGBB，默认描边色
    #[serde(default)]
    pub fill: Option<String>,
    /// 描边粗细，默认 2
    #[serde(default)]
    pub stroke_width: Option<u32>,
    /// jpeg 质量
    #[serde(default)]
    pub quality: Option<u8>,
}

pub fn draw(p: &DrawParams) -> Result<Saved> {
    let input = PathBuf::from(&p.input);
    let mut img = load(&input)?;

    let stroke = match p.stroke.as_deref() {
        Some(c) => {
            let [r, g, b, _] = parse_color(c)?;
            Rgba([r, g, b, 255])
        }
        None => Rgba([255, 0, 0, 255]),
    };
    let fill = match p.fill.as_deref() {
        Some(c) => {
            let [r, g, b, _] = parse_color(c)?;
            Rgba([r, g, b, 255])
        }
        None => stroke,
    };

    let shapes: Vec<Shape> = p
        .shapes
        .iter()
        .map(|s| match s {
            ShapeSpec::Line { from, to } => Shape::Line {
                from: (from[0], from[1]),
                to: (to[0], to[1]),
            },
            ShapeSpec::Curve {
                from,
                to,
                control_a,
                control_b,
            } => Shape::Curve {
                from: (from[0], from[1]),
                to: (to[0], to[1]),
                control_a: (control_a[0], control_a[1]),
                control_b: (control_b[0], control_b[1]),
            },
            ShapeSpec::FillPolygon { points, even_odd } => Shape::FillPolygon {
                points: points.iter().map(|p| (p[0], p[1])).collect(),
                even_odd: *even_odd,
            },
            ShapeSpec::Rect {
                x,
                y,
                width,
                height,
                filled,
            } => Shape::Rect {
                x: *x,
                y: *y,
                w: *width,
                h: *height,
                filled: *filled,
            },
            ShapeSpec::Ellipse {
                cx,
                cy,
                rx,
                ry,
                filled,
            } => Shape::Ellipse {
                cx: *cx,
                cy: *cy,
                rx: *rx,
                ry: *ry,
                filled: *filled,
            },
            ShapeSpec::Circle { cx, cy, r, filled } => Shape::Circle {
                cx: *cx,
                cy: *cy,
                r: *r,
                filled: *filled,
            },
            ShapeSpec::Arrow { from, to } => Shape::Arrow {
                from: (from[0], from[1]),
                to: (to[0], to[1]),
            },
        })
        .collect();

    draw_shapes(&mut img, &shapes, stroke, fill, p.stroke_width.unwrap_or(2))?;

    let out = resolve_output(&input, &p.output, "draw");
    save(&img, &out, p.quality)
}
