// 矢量标注绘制：直线、三次贝塞尔曲线、填充多边形、矩形、椭圆、圆、箭头，以及文字标注。
//
// 本文件是插件里唯一的绘图实现，只依赖 anyhow / image / imageproc / ab_glyph 四个 crate，
// 不引用本 crate 其它模块（外层 src/ops/draw.rs、src/ops/annotate.rs 按固定签名调用它）。
//
// ── 直接用 imageproc 0.25.1 现成件的 ───────────────────────────────────────────
//   draw_line_segment_mut        1px 直线（Bresenham）
//   draw_cubic_bezier_curve_mut  三次贝塞尔曲线（内部把曲线采样成折线再连）
//   draw_filled_rect_mut         实心矩形
//   draw_hollow_rect_mut         空心矩形
//   draw_filled_ellipse_mut      实心椭圆（rx == ry 时内部转成圆）
//   draw_hollow_ellipse_mut      空心椭圆
//   draw_filled_circle_mut       实心圆
//   draw_hollow_circle_mut       空心圆
//   原因：这几个图元 imageproc 的实现成熟，越界会自动裁剪（不会 panic），
//         跟自己重写相比省事而且效果一致。
//
// ── 自研的 ───────────────────────────────────────────────────────────────────
//   1) fill_polygon_aa —— 抗锯齿扫描线填充多边形（支持奇偶 / 非零两种规则）。
//      原因：imageproc 0.25.1 里**没有** draw_filled_polygon，**也没有** flood fill；
//            draw_polygon_mut 只接受整数顶点、边缘是硬的，draw_antialiased_polygon_mut
//            的抗锯齿只作用在**边界**上（填充内部仍是硬边），而且两者都不带填充规则开关。
//      做法：每个像素 4×4 超采样；扫描线求出每个子样本的环绕数（winding）和交叉数，
//            按 even_odd / nonzero 规则判内外 → 得到覆盖率 → 与底图做 source-over 混合。
//   2) 圆头笔刷（stamp_brush / stroke_path）—— 描边宽度 > 1 时把路径离散成折线，
//      沿路盖半径 stroke_width/2 的小圆。
//      原因：imageproc 所有绘图函数都只有 1px 粗细，没有线宽参数。
//      取舍：imageproc 的 draw_filled_circle_mut 是硬边（逐行画横线，没有抗锯齿），
//            盖出来边缘有锯齿；这里改用距离场算圆形笔刷的覆盖率，边缘干净，
//            代价是每个笔刷点多算一次 sqrt。
//   3) 箭头 —— 直线（杆）+ 三角形（头），头部用自研的 fill_polygon_aa 填充。
//      原因：imageproc 没有箭头图元。
//   4) 文字 —— ab_glyph 自己排版 + 自己混 alpha。
//      原因：imageproc 的 draw_text_mut 只接受整数坐标，而且它把 alpha 通道也一起线性
//            插值（半透明文字画到不透明底图上会把底图弄透明）；这里用 f32 坐标 +
//            正确的 source-over 混合，并按 ab_glyph 的规范处理字距（kerning）。

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use anyhow::{bail, Result};
use image::{Rgba, RgbaImage};
use imageproc::drawing;
use imageproc::rect::Rect;

/// 一个形状
#[derive(Clone, Debug)]
pub enum Shape {
    /// 直线
    Line {
        from: (f32, f32),
        to: (f32, f32),
    },
    /// 三次贝塞尔曲线（from→to，控制点 control_a/control_b）
    Curve {
        from: (f32, f32),
        to: (f32, f32),
        control_a: (f32, f32),
        control_b: (f32, f32),
    },
    /// 填充多边形（points 是顶点，闭合）
    FillPolygon {
        points: Vec<(f32, f32)>,
        even_odd: bool,
    },
    /// 矩形（filled=true 时填充，否则描边）
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        filled: bool,
    },
    /// 椭圆（filled 同上）
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        filled: bool,
    },
    /// 圆
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        filled: bool,
    },
    /// 箭头（直线 + 箭头头部多边形）
    Arrow {
        from: (f32, f32),
        to: (f32, f32),
    },
}

/// 画一组形状。stroke 是描边色，fill 是填充色，stroke_width 是描边粗细（像素）。
///
/// * `stroke_width <= 1` 时直接走 imageproc 的 1px 绘图函数；
/// * `stroke_width > 1` 时把线段 / 曲线 / 轮廓离散成折线，用自研的圆头笔刷加粗。
pub fn draw_shapes(
    canvas: &mut RgbaImage,
    shapes: &[Shape],
    stroke: Rgba<u8>,
    fill: Rgba<u8>,
    stroke_width: u32,
) -> Result<()> {
    if canvas.width() == 0 || canvas.height() == 0 {
        bail!("画布尺寸是 0×0，画不了东西");
    }
    let width = stroke_width.max(1);

    for shape in shapes {
        match shape {
            Shape::Line { from, to } => {
                stroke_path(canvas, &[*from, *to], stroke, width);
            }
            Shape::Curve {
                from,
                to,
                control_a,
                control_b,
            } => {
                if width <= 1 {
                    // imageproc 现成件：内部按控制多边形长度采样成折线再画
                    drawing::draw_cubic_bezier_curve_mut(
                        canvas, *from, *to, *control_a, *control_b, stroke,
                    );
                } else {
                    // 加粗：自己把三次贝塞尔离散成折线，再用圆头笔刷沿路盖
                    let pts = cubic_bezier_points(*from, *to, *control_a, *control_b, 128);
                    stroke_path(canvas, &pts, stroke, width);
                }
            }
            Shape::FillPolygon { points, even_odd } => {
                fill_polygon_aa(canvas, points, fill, *even_odd);
            }
            Shape::Rect {
                x,
                y,
                w,
                h,
                filled,
            } => {
                draw_rect(canvas, *x, *y, *w, *h, *filled, stroke, fill, width);
            }
            Shape::Ellipse {
                cx,
                cy,
                rx,
                ry,
                filled,
            } => {
                draw_ellipse(canvas, *cx, *cy, *rx, *ry, *filled, stroke, fill, width);
            }
            Shape::Circle { cx, cy, r, filled } => {
                draw_circle(canvas, *cx, *cy, *r, *filled, stroke, fill, width);
            }
            Shape::Arrow { from, to } => {
                draw_arrow(canvas, *from, *to, stroke, fill, width);
            }
        }
    }

    Ok(())
}

/// 抗锯齿扫描线填充多边形（自研，imageproc 没有）。
///
/// * `even_odd == true`  → 奇偶规则（crossing count 为奇数才算在内部）
/// * `even_odd == false` → 非零环绕规则（winding number != 0 就算在内部）
///
/// 每个像素 4×4 超采样，按覆盖率与底图做 source-over 混合。
/// 顶点少于 3 个直接返回；越界自动裁剪。
pub fn fill_polygon_aa(canvas: &mut RgbaImage, points: &[(f32, f32)], color: Rgba<u8>, even_odd: bool) {
    let pts: Vec<(f32, f32)> = points
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if pts.len() < 3 {
        return;
    }
    let (w, h) = canvas.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    // 边表：水平边不参与扫描线（永远不穿过任何一条扫描线）
    let mut edges: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        if a.1 != b.1 {
            edges.push((a.0, a.1, b.0, b.1));
        }
    }
    if edges.is_empty() {
        return;
    }

    // 包围盒 → 裁到画布内
    let min_x = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let max_x = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let min_y = pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let max_y = pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);

    let x0 = min_x.floor().max(0.0).min(w as f32 - 1.0) as u32;
    let x1 = max_x.ceil().max(0.0).min(w as f32 - 1.0) as u32;
    let y0 = min_y.floor().max(0.0).min(h as f32 - 1.0) as u32;
    let y1 = max_y.ceil().max(0.0).min(h as f32 - 1.0) as u32;
    if x0 > x1 || y0 > y1 {
        return;
    }

    let row_len = (x1 - x0 + 1) as usize;
    let mut cover = vec![0u8; row_len * (y1 - y0 + 1) as usize];

    const SUB: u32 = 4; // 每像素 4×4 超采样

    for y in y0..=y1 {
        for sy in 0..SUB {
            let py = y as f32 + (sy as f32 + 0.5) / SUB as f32;

            // 这一条扫描线上的所有交点：(x 坐标, 环绕增量 +1/-1)
            let mut crossings: Vec<(f32, i32)> = Vec::new();
            for &(ax, ay, bx, by) in &edges {
                if ay <= py && by > py {
                    let t = (py - ay) / (by - ay);
                    crossings.push((ax + (bx - ax) * t, 1));
                } else if by <= py && ay > py {
                    let t = (py - by) / (ay - by);
                    crossings.push((bx + (ax - bx) * t, -1));
                }
            }
            if crossings.is_empty() {
                continue;
            }
            crossings.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

            // 交点全在右边时的初始状态
            let mut winding: i32 = crossings.iter().map(|c| c.1).sum();
            let mut count: i32 = crossings.len() as i32;
            let mut idx = 0usize;

            for x in x0..=x1 {
                let mut row_cov: u32 = 0;
                for sx in 0..SUB {
                    let px = x as f32 + (sx as f32 + 0.5) / SUB as f32;
                    // 扫过所有 x <= px 的交点后，剩下的交点都在右边
                    while idx < crossings.len() && crossings[idx].0 <= px {
                        winding -= crossings[idx].1;
                        count -= 1;
                        idx += 1;
                    }
                    let inside = if even_odd { count % 2 != 0 } else { winding != 0 };
                    if inside {
                        row_cov += 1;
                    }
                }
                let ci = (y - y0) as usize * row_len + (x - x0) as usize;
                cover[ci] = cover[ci].saturating_add(row_cov as u8);
            }
        }
    }

    // 覆盖率 → source-over 混合
    let total = (SUB * SUB) as f32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let ci = (y - y0) as usize * row_len + (x - x0) as usize;
            let c = cover[ci];
            if c == 0 {
                continue;
            }
            let cov = c as f32 / total;
            let dst = *canvas.get_pixel(x, y);
            canvas.put_pixel(x, y, blend_over(dst, color, cov));
        }
    }
}

/// 画一段文字（ab_glyph 字体），返回文本渲染的像素宽度。
///
/// * `x` / `y` 是文本行的左上角（与 imageproc 的 draw_text_mut 同一约定：
///   基线在 `y + ascent` 处）。
/// * `scale` 是字号（像素高度量级的缩放），必须 > 0。
pub fn draw_text(
    canvas: &mut RgbaImage,
    font: &FontVec,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: Rgba<u8>,
) -> Result<f32> {
    if canvas.width() == 0 || canvas.height() == 0 {
        bail!("画布尺寸是 0×0，画不了字");
    }
    if !scale.is_finite() || scale <= 0.0 {
        bail!("字号不合法: scale = {scale}（必须是 > 0 的有限数）");
    }
    if !x.is_finite() || !y.is_finite() {
        bail!("文字坐标不合法: ({x}, {y})");
    }
    if text.is_empty() {
        return Ok(0.0);
    }

    let px_scale = PxScale::from(scale);
    let scaled = font.as_scaled(px_scale);
    let ascent = scaled.ascent();
    let (w, h) = canvas.dimensions();

    let mut pen_x = 0.0f32;
    let mut last: Option<ab_glyph::GlyphId> = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        // 字距放在“摆放当前字形”之前算，才是对的（imageproc 里顺序反了）
        if let Some(prev) = last {
            pen_x += scaled.kern(prev, gid);
        }
        let glyph = gid.with_scale_and_position(px_scale, ab_glyph::point(pen_x, ascent));
        pen_x += scaled.h_advance(gid);
        last = Some(gid);

        let Some(outlined) = scaled.outline_glyph(glyph) else {
            continue;
        };
        let bb = outlined.px_bounds();
        let ox = x + bb.min.x;
        let oy = y + bb.min.y;
        outlined.draw(|gx, gy, gv| {
            let ix = (gx as f32 + ox).round() as i64;
            let iy = (gy as f32 + oy).round() as i64;
            if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
                return;
            }
            let cov = gv.clamp(0.0, 1.0);
            if cov <= 0.0 {
                return;
            }
            let (ix, iy) = (ix as u32, iy as u32);
            let dst = *canvas.get_pixel(ix, iy);
            canvas.put_pixel(ix, iy, blend_over(dst, color, cov));
        });
    }

    Ok(pen_x)
}

// ───────────────────────────── 内部实现 ─────────────────────────────

/// 矩形：filled 走 imageproc 现成件；描边且 width > 1 时沿四条边盖圆头笔刷。
fn draw_rect(
    canvas: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    filled: bool,
    stroke: Rgba<u8>,
    fill: Rgba<u8>,
    width: u32,
) {
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
        return;
    }
    let w = w.max(0.0);
    let h = h.max(0.0);
    let x0 = x.round();
    let y0 = y.round();
    let x1 = x0 + w.round();
    let y1 = y0 + h.round();

    if filled {
        let rect = Rect::at(x0 as i32, y0 as i32).of_size(w.round() as u32, h.round() as u32);
        drawing::draw_filled_rect_mut(canvas, rect, fill);
    } else if width <= 1 {
        let rect = Rect::at(x0 as i32, y0 as i32).of_size(w.round() as u32, h.round() as u32);
        drawing::draw_hollow_rect_mut(canvas, rect, stroke);
    } else {
        stroke_path(
            canvas,
            &[(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)],
            stroke,
            width,
        );
    }
}

/// 椭圆：filled 走 imageproc 现成件；描边且 width > 1 时沿采样轮廓盖圆头笔刷。
fn draw_ellipse(
    canvas: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    filled: bool,
    stroke: Rgba<u8>,
    fill: Rgba<u8>,
    width: u32,
) {
    if !(cx.is_finite() && cy.is_finite() && rx.is_finite() && ry.is_finite()) {
        return;
    }
    let rx = rx.max(0.0);
    let ry = ry.max(0.0);
    let c = (cx.round() as i32, cy.round() as i32);

    if filled {
        drawing::draw_filled_ellipse_mut(canvas, c, rx.round() as i32, ry.round() as i32, fill);
    } else if width <= 1 {
        drawing::draw_hollow_ellipse_mut(canvas, c, rx.round() as i32, ry.round() as i32, stroke);
    } else {
        let pts = ellipse_points(cx, cy, rx, ry, 128);
        stroke_path(canvas, &pts, stroke, width);
    }
}

/// 圆：filled 走 imageproc 现成件；描边且 width > 1 时沿采样轮廓盖圆头笔刷。
fn draw_circle(
    canvas: &mut RgbaImage,
    cx: f32,
    cy: f32,
    r: f32,
    filled: bool,
    stroke: Rgba<u8>,
    fill: Rgba<u8>,
    width: u32,
) {
    if !(cx.is_finite() && cy.is_finite() && r.is_finite()) {
        return;
    }
    let r = r.max(0.0);
    let c = (cx.round() as i32, cy.round() as i32);

    if filled {
        drawing::draw_filled_circle_mut(canvas, c, r.round() as i32, fill);
    } else if width <= 1 {
        drawing::draw_hollow_circle_mut(canvas, c, r.round() as i32, stroke);
    } else {
        let pts = ellipse_points(cx, cy, r, r, 96);
        stroke_path(canvas, &pts, stroke, width);
    }
}

/// 箭头：杆 = 描边线，头 = 三角形（用自研的抗锯齿填充）。
fn draw_arrow(
    canvas: &mut RgbaImage,
    from: (f32, f32),
    to: (f32, f32),
    stroke: Rgba<u8>,
    fill: Rgba<u8>,
    width: u32,
) {
    if !(from.0.is_finite() && from.1.is_finite() && to.0.is_finite() && to.1.is_finite()) {
        return;
    }
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-3 {
        // 太短，画个点
        stroke_path(canvas, &[from, to], stroke, width);
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (width as f32 * 4.0).max(10.0).min(len * 0.5);
    let head_half = head_len * 0.45;
    let base = (to.0 - ux * head_len, to.1 - uy * head_len);
    let left = (base.0 - uy * head_half, base.1 + ux * head_half);
    let right = (base.0 + uy * head_half, base.1 - ux * head_half);

    // 杆
    stroke_path(canvas, &[from, base], stroke, width);
    // 头（三角）
    fill_polygon_aa(canvas, &[to, left, right], fill, false);
}

/// 折线描边：width <= 1 用 imageproc 的 1px 直线，width > 1 用圆头笔刷沿路盖。
fn stroke_path(canvas: &mut RgbaImage, pts: &[(f32, f32)], color: Rgba<u8>, width: u32) {
    let pts: Vec<(f32, f32)> = pts
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if pts.is_empty() {
        return;
    }
    if width <= 1 {
        for seg in pts.windows(2) {
            drawing::draw_line_segment_mut(canvas, seg[0], seg[1], color);
        }
        if pts.len() == 1 {
            set_pixel(canvas, pts[0], color);
        }
        return;
    }

    let radius = width as f32 / 2.0;
    let step = (radius * 0.5).max(0.5);
    for seg in pts.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let d = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let n = ((d / step).ceil() as usize).max(1);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            stamp_brush(
                canvas,
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t),
                radius,
                color,
            );
        }
    }
    // 单点路径
    if pts.len() == 1 {
        stamp_brush(canvas, pts[0], radius, color);
    }
}

/// 圆头笔刷：半径 radius 的圆，按到圆心距离算覆盖率（抗锯齿），再混合到底图。
fn stamp_brush(canvas: &mut RgbaImage, center: (f32, f32), radius: f32, color: Rgba<u8>) {
    if !(radius > 0.0) || !center.0.is_finite() || !center.1.is_finite() {
        return;
    }
    let (w, h) = canvas.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let x0 = (center.0 - radius - 1.0).floor().max(0.0).min(w as f32 - 1.0) as i64;
    let x1 = (center.0 + radius + 1.0).ceil().max(0.0).min(w as f32 - 1.0) as i64;
    let y0 = (center.1 - radius - 1.0).floor().max(0.0).min(h as f32 - 1.0) as i64;
    let y1 = (center.1 + radius + 1.0).ceil().max(0.0).min(h as f32 - 1.0) as i64;
    if x0 > x1 || y0 > y1 {
        return;
    }
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - center.0;
            let dy = y as f32 + 0.5 - center.1;
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (radius + 0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let (ux, uy) = (x as u32, y as u32);
            let dst = *canvas.get_pixel(ux, uy);
            canvas.put_pixel(ux, uy, blend_over(dst, color, cov));
        }
    }
}

/// 三次贝塞尔离散成折线（自 i=0 到 i=segments）。
fn cubic_bezier_points(
    from: (f32, f32),
    to: (f32, f32),
    control_a: (f32, f32),
    control_b: (f32, f32),
    segments: usize,
) -> Vec<(f32, f32)> {
    let n = segments.max(64);
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        let a = mt * mt * mt;
        let b = 3.0 * mt * mt * t;
        let c = 3.0 * mt * t * t;
        let d = t * t * t;
        pts.push((
            a * from.0 + b * control_a.0 + c * control_b.0 + d * to.0,
            a * from.1 + b * control_a.1 + c * control_b.1 + d * to.1,
        ));
    }
    pts
}

/// 椭圆 / 圆采样成闭合折线。
fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32, segments: usize) -> Vec<(f32, f32)> {
    let n = segments.max(16);
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        pts.push((cx + rx * a.cos(), cy + ry * a.sin()));
    }
    pts
}

/// 画一个像素（越界忽略）。
fn set_pixel(canvas: &mut RgbaImage, p: (f32, f32), color: Rgba<u8>) {
    if !p.0.is_finite() || !p.1.is_finite() {
        return;
    }
    let x = p.0.round() as i64;
    let y = p.1.round() as i64;
    if x < 0 || y < 0 || x >= canvas.width() as i64 || y >= canvas.height() as i64 {
        return;
    }
    canvas.put_pixel(x as u32, y as u32, color);
}

/// source-over 混合：dst 是底图，src 是前景色，coverage 是覆盖率（0..=1）。
fn blend_over(dst: Rgba<u8>, src: Rgba<u8>, coverage: f32) -> Rgba<u8> {
    let cov = coverage.clamp(0.0, 1.0);
    if cov <= 0.0 {
        return dst;
    }
    let sa = (src.0[3] as f32 / 255.0) * cov;
    if sa >= 1.0 {
        return Rgba([src.0[0], src.0[1], src.0[2], 255]);
    }
    let da = dst.0[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    let ch = |s: u8, d: u8| -> u8 {
        let sc = s as f32 / 255.0;
        let dc = d as f32 / 255.0;
        let oc = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        (oc.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Rgba([
        ch(src.0[0], dst.0[0]),
        ch(src.0[1], dst.0[1]),
        ch(src.0[2], dst.0[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}
