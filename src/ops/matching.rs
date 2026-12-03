// 模板匹配（template matching）：在截图里找出某个按钮/图标模板的位置并返回坐标。
//
// # 算法：金字塔粗筛 + 全分辨率精配（两级流水线）
//
// 1. **粗筛（金字塔）**：原图与模板同时按 `coarse_factor` 降采样（默认 4 倍，
//    `image::imageops::resize` + `FilterType::Triangle`），在降采样图上用
//    `imageproc::template_matching::match_template(..., MatchTemplateMethod::CrossCorrelation)`
//    得到互相关图（Σit），再用降采样图的积分图算出每个位置的 Σi、Σi²，
//    于是得到一张**粗筛 ZNCC 图**；取其中响应最大的若干个峰（带邻域抑制），
//    把坐标映射回原图。计算量降到 1/factor²。
// 2. **精配（全分辨率 ZNCC）**：在每个粗筛峰周围 `refine_radius`（默认 16 px）的窗口内，
//    用整图的积分图 O(1) 求出窗口的 Σi、Σi²，用 imageproc 的 CrossCorrelation 求出窗口的
//    Σit，再算 **ZNCC（零均值归一化互相关）**，取窗口内最大值。
//
// # ZNCC 公式
//
// ```text
// ZNCC = (Σit − T̄·Σi) / sqrt( (Σi² − Ī·Σi) · (Σt² − T̄·Σt) )
// ```
//
// 其中 `Σit` 是窗口内原图与模板的**未归一化**互相关（imageproc 的
// `MatchTemplateMethod::CrossCorrelation`），`Σi`、`Σi²` 由 `imageproc::integral_image`
// 的积分图 / 平方积分图在 O(1) 内求出，`Ī = Σi/n`，`Σt`、`Σt²`、`T̄ = Σt/n`、`n` 是
// 模板的常量（每个尺度只算一次）。
//
// 注意分子写成 `Σit − T̄·Σi` 与教科书写法等价：
// `Σ(i−Ī)(t−T̄) = Σit − ĪΣt − T̄Σi + n·Ī·T̄ = Σit − T̄Σi`（因为 `n·T̄ = Σt`），
// 分母 `(Σi²−ĪΣi)·(Σt²−T̄Σt)` 正是 `n²·Var(i)·Var(t)`，所以整个式子就是皮尔逊相关系数，
// 取值范围 [−1, 1]。分母接近 0（纯色模板 / 纯色窗口）时该点得分记 0 并跳过。
//
// # 为什么不能在全分辨率上直接暴力匹配
//
// `imageproc::template_matching::match_template` 是朴素实现，复杂度 O(W·H·w·h)。
// 实测在本机（1920×1080 图 + 200×50 模板）单次全分辨率匹配要 **约 66 秒**
// （多次实测 47–68 s），完全不可用。
// 本实现的同一张图、同一模板，单尺度总耗时 **约 0.37 秒**
// （实测：灰度 19 ms + 积分图 24 ms + 粗筛 273 ms + 精配 70 ms），
// 提速约 **180 倍**，而且命中坐标精确到 0 px、ZNCC 得分 0.9998。
//
// 粗筛阶段之所以便宜：降采样 4 倍后，互相关图是 431×258，模板是 50×13，
// 计算量从 1920·1080·200·50 ≈ 2.07e10 降到 431·258·50·13 ≈ 7.2e7 次乘加。
//
// # 两个小提醒
//
// * 粗筛阶段用的也是同一个 ZNCC 公式（只是工作在 1/factor 分辨率上），
//   这样挑出来的峰才有区分度：纯互相关图的响应里混着很大的直流分量
//   （Σ 像素值²），不同位置差别不大。粗筛分数还能用来给精配剪枝。
// * imageproc 的 CrossCorrelation 返回 f32，Σit 是上千万项的累加，
//   于是 ZNCC 会有 ~1e-4 量级的浮点误差（实测命中处 0.999808 vs 理论 1.0），
//   这是可以接受的；要求更高精度就得自己用 f64 累加。

use anyhow::{bail, Result};
use image::{imageops, GrayImage, ImageBuffer, Luma, RgbaImage};
use imageproc::integral_image::{integral_image, integral_squared_image, sum_image_pixels};
// 注意：imageproc 里也有一个同名的 match_template，本文件的公开入口也叫 match_template，
// 所以这里必须改名导入，否则 E0255（名字重复定义）。
use imageproc::template_matching::{match_template as imgproc_match_template, MatchTemplateMethod};
use std::cmp::Ordering;

/// 积分图类型。用 `u64`：1920×1080 的平方和最大约 1.35e11，`u32` 会溢出。
type IntegralImage = ImageBuffer<Luma<u64>, Vec<u64>>;

/// 匹配参数
#[derive(Clone, Debug)]
pub struct MatchOptions {
    /// ZNCC 阈值，[-1,1]，低于此值的结果丢弃。默认 0.75
    pub threshold: f32,
    /// 模板多尺度（相对于模板原始像素尺寸的缩放系数）。默认 vec![1.0]
    pub scales: Vec<f32>,
    /// 最多返回多少个结果。默认 10
    pub max_results: usize,
    /// 金字塔粗筛的降采样倍率（粗筛在 1/倍率 分辨率上做）。默认 4
    pub coarse_factor: u32,
    /// 精配阶段在全分辨率上搜索的半径（像素）。默认 16
    pub refine_radius: i32,
}

impl Default for MatchOptions {
    fn default() -> Self {
        Self {
            threshold: 0.75,
            scales: vec![1.0],
            max_results: 10,
            coarse_factor: 4,
            refine_radius: 16,
        }
    }
}

/// 一个命中框
#[derive(Clone, Debug, serde::Serialize)]
pub struct MatchBox {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// ZNCC 系数，[-1,1]，越大越像
    pub score: f32,
    /// 命中时模板被放大的系数（对应 MatchOptions.scales 里的那一个）
    pub scale: f32,
}

/// 主入口：在 image 里找 template。
pub fn match_template(
    image: &RgbaImage,
    template: &RgbaImage,
    opts: &MatchOptions,
) -> Result<Vec<MatchBox>> {
    // ---------- 参数与输入校验（可预期的输入错误一律 bail，不用 unwrap） ----------
    if template.width() == 0 || template.height() == 0 {
        bail!(
            "模板图像为空（{}x{}），无法做模板匹配",
            template.width(),
            template.height()
        );
    }
    if template.width() > image.width() || template.height() > image.height() {
        bail!(
            "模板尺寸 ({}x{}) 大于原图尺寸 ({}x{})，无法做模板匹配",
            template.width(),
            template.height(),
            image.width(),
            image.height()
        );
    }
    if opts.coarse_factor == 0 {
        bail!("金字塔降采样倍率 coarse_factor 必须 ≥ 1");
    }
    if opts.max_results == 0 {
        return Ok(Vec::new());
    }
    // 只保留合法的缩放系数（有限且 > 0）。
    let scales: Vec<f32> = opts
        .scales
        .iter()
        .copied()
        .filter(|s| s.is_finite() && *s > 0.0)
        .collect();
    if scales.is_empty() {
        return Ok(Vec::new());
    }

    // ---------- 预处理：灰度 + 积分图（所有尺度共用，只算一次） ----------
    let img_gray = imageops::grayscale(image);
    let integral = integral_image::<Luma<u8>, u64>(&img_gray);
    let integral_sq = integral_squared_image::<Luma<u8>, u64>(&img_gray);

    let mut candidates: Vec<MatchBox> = Vec::new();

    for scale in scales {
        // ---------- 尺度 1：把模板放大/缩小到该尺度 ----------
        let scaled_template = scale_template(template, scale);
        let tpl_gray = imageops::grayscale(&scaled_template);
        let (tw, th) = (tpl_gray.width(), tpl_gray.height());
        if tw > img_gray.width() || th > img_gray.height() {
            // 该尺度下模板比整张图还大，跳过（而不是报错）。
            continue;
        }
        // 模板常量：Σt、Σt²、T̄、n。
        let tpl_stats = TemplateStats::of(&tpl_gray);

        // ---------- 阶段 1：金字塔粗筛 ----------
        let peaks = coarse_peaks(&img_gray, &tpl_gray, opts.coarse_factor, opts.max_results);

        // ---------- 阶段 2：全分辨率精配 ----------
        // 粗筛峰按粗筛 ZNCC 从高到低排列，因此精配时越像的越先被处理；
        // 命中足够多、或后面的峰明显不可能达标时就可以提前收工。
        let best_coarse = peaks.first().map(|p| p.score).unwrap_or(0.0);
        // 粗筛 ZNCC 只有在最高分够高时才有区分度（例如模板纹理太细，降采样后
        // 方差被抹平，整张粗筛图都是 0 分）。这种情况下不能靠粗筛分数剪枝，
        // 只能把所有峰都老老实实精配一遍。
        let coarse_is_informative = best_coarse >= 0.4;
        let mut refined = 0usize;
        for peak in &peaks {
            // 剪枝 1：粗筛 ZNCC 离阈值太远（降采样只会让分数更糊，不会有更大提升）。
            // 剪枝 2：已经找到过好结果，而后面的峰比最好的那个差太多。
            let hopeless = coarse_is_informative && peak.score + 0.25 < opts.threshold;
            let far_worse = candidates.iter().any(|c| c.score >= opts.threshold)
                && peak.score + 0.20 < best_coarse;
            if refined >= 3 && (hopeless || far_worse) {
                break;
            }
            let hits = refine_window(
                &img_gray,
                &tpl_gray,
                &tpl_stats,
                &integral,
                &integral_sq,
                (peak.x, peak.y),
                opts.refine_radius,
            );
            refined += 1;
            for hit in hits {
                candidates.push(MatchBox {
                    x: hit.0,
                    y: hit.1,
                    w: tw,
                    h: th,
                    score: hit.2,
                    scale,
                });
            }
            // 已经找到足够多的命中就不必再精配剩下的粗筛峰了。
            let good = candidates.iter().filter(|c| c.score >= opts.threshold).count();
            if good >= opts.max_results {
                break;
            }
        }
    }

    // ---------- 汇总：阈值 → 去重 → 排序 → 截断 ----------
    candidates.retain(|c| c.score >= opts.threshold);
    let mut results = nms(candidates, opts.max_results);
    results.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    results.truncate(opts.max_results);
    Ok(results)
}

/// 模板的常量统计量（每个尺度算一次）。
struct TemplateStats {
    /// 像素数 n = w·h
    n: f64,
    /// Σt
    sum: f64,
    /// Σt²
    sum_sq: f64,
    /// T̄ = Σt / n
    mean: f64,
}

impl TemplateStats {
    fn of(tpl: &GrayImage) -> Self {
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        for p in tpl.iter() {
            let v = *p as f64;
            sum += v;
            sum_sq += v * v;
        }
        let n = (tpl.width() as f64) * (tpl.height() as f64);
        let mean = if n > 0.0 { sum / n } else { 0.0 };
        Self {
            n,
            sum,
            sum_sq,
            mean,
        }
    }
}

/// 按系数缩放模板（>1 放大，<1 缩小）。系数为 1 时原样返回。
fn scale_template(template: &RgbaImage, scale: f32) -> RgbaImage {
    if (scale - 1.0).abs() < f32::EPSILON {
        return template.clone();
    }
    let nw = ((template.width() as f32) * scale).round().max(1.0) as u32;
    let nh = ((template.height() as f32) * scale).round().max(1.0) as u32;
    imageops::resize(template, nw, nh, imageops::FilterType::Triangle)
}

/// 向上取整的除法（降采样后的尺寸至少为 1）。
fn div_ceil(v: u32, d: u32) -> u32 {
    if d == 0 {
        return v;
    }
    v.div_ceil(d).max(1)
}

/// 粗筛阶段的一个峰。
struct CoarsePeak {
    /// 映射回原图后的模板左上角 x
    x: i32,
    /// 映射回原图后的模板左上角 y
    y: i32,
    /// 粗筛阶段的 ZNCC（[-1,1]），用来排序与剪枝
    score: f32,
}

/// 阶段 1：金字塔粗筛。
///
/// 图像与模板同时降采样 `factor` 倍，在降采样图上做 CrossCorrelation 得到 Σit，
/// 配合降采样图的积分图算出每个位置的 ZNCC，再取 ZNCC 最大的若干个峰
/// （带邻域抑制），最后把坐标映射回原图（返回原图上的左上角坐标）。
fn coarse_peaks(
    img: &GrayImage,
    tpl: &GrayImage,
    factor: u32,
    max_results: usize,
) -> Vec<CoarsePeak> {
    let f = factor.max(1);
    let (iw, ih) = img.dimensions();
    let sw = div_ceil(iw, f);
    let sh = div_ceil(ih, f);
    let tw = div_ceil(tpl.width(), f);
    let th = div_ceil(tpl.height(), f);
    // 降采样后的模板必须放得下，否则 imageproc 会 panic（这里直接放弃该尺度）。
    if tw > sw || th > sh {
        return Vec::new();
    }

    let small_img = imageops::resize(img, sw, sh, imageops::FilterType::Triangle);
    let small_tpl = imageops::resize(tpl, tw, th, imageops::FilterType::Triangle);

    // 未归一化的互相关图 Σit（imageproc 的 CrossCorrelation）。
    let corr = imgproc_match_template(
        &small_img,
        &small_tpl,
        MatchTemplateMethod::CrossCorrelation,
    );

    // 降采样图的积分图 / 平方积分图，用来 O(1) 求每个位置的 Σi、Σi²。
    let small_integral = integral_image::<Luma<u8>, u64>(&small_img);
    let small_integral_sq = integral_squared_image::<Luma<u8>, u64>(&small_img);
    let small_stats = TemplateStats::of(&small_tpl);

    // 粗筛 ZNCC 图：和精配阶段用的是同一个公式，只是工作在降采样分辨率上。
    let (cw, ch) = corr.dimensions();
    let mut zncc_map = vec![0.0f32; (cw * ch) as usize];
    for j in 0..ch {
        for i in 0..cw {
            let sum = sum_image_pixels(&small_integral, i, j, i + tw - 1, j + th - 1)[0] as f64;
            let sum_sq =
                sum_image_pixels(&small_integral_sq, i, j, i + tw - 1, j + th - 1)[0] as f64;
            let sum_it = corr.get_pixel(i, j)[0] as f64;
            zncc_map[(j * cw + i) as usize] = zncc(sum_it, sum, sum_sq, &small_stats);
        }
    }

    // 峰值抑制半径：约半个模板，两个峰至少要隔开半个模板才算两个物体。
    let rx = (tw / 2).max(1);
    let ry = (th / 2).max(1);
    let max_peaks = max_results.saturating_mul(2).clamp(1, 16);

    let mut peaks: Vec<CoarsePeak> = pick_peaks(&zncc_map, cw, ch, rx, ry, max_peaks)
        .into_iter()
        .map(|(cx, cy, score)| {
            // 降采样图坐标 → 原图坐标（resize 的采样网格：输出第 j 个像素对应输入
            // (j+0.5)·in/out − 0.5，所以左上角约为 j·in/out）。
            let fx = ((cx as f64) * (iw as f64) / (sw as f64)).round() as i32;
            let fy = ((cy as f64) * (ih as f64) / (sh as f64)).round() as i32;
            CoarsePeak {
                x: fx,
                y: fy,
                score,
            }
        })
        .collect();
    // 分数高的峰先精配。
    peaks.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    peaks
}

/// 从一张分数图里挑出响应最大的若干个峰（贪心 + 邻域抑制）。
fn pick_peaks(
    values: &[f32],
    w: u32,
    h: u32,
    rx: u32,
    ry: u32,
    max_peaks: usize,
) -> Vec<(u32, u32, f32)> {
    if w == 0 || h == 0 || values.is_empty() {
        return Vec::new();
    }
    let mut taken = vec![false; values.len()];
    let mut peaks = Vec::new();

    for _ in 0..max_peaks {
        let mut best_idx: Option<usize> = None;
        let mut best_val = f32::NEG_INFINITY;
        for (i, &v) in values.iter().enumerate() {
            if !taken[i] && v.is_finite() && v > best_val {
                best_val = v;
                best_idx = Some(i);
            }
        }
        let Some(idx) = best_idx else { break };
        let bx = (idx as u32) % w;
        let by = (idx as u32) / w;
        peaks.push((bx, by, best_val));

        // 抑制这个峰周围的邻域。
        let x0 = bx.saturating_sub(rx);
        let x1 = (bx + rx).min(w - 1);
        let y0 = by.saturating_sub(ry);
        let y1 = (by + ry).min(h - 1);
        for y in y0..=y1 {
            let row = y as usize * w as usize;
            for x in x0..=x1 {
                taken[row + x as usize] = true;
            }
        }
    }
    peaks
}

/// 阶段 2：全分辨率精配。
///
/// 在 `center`（原图上的模板左上角）周围 `radius` 像素的窗口内算 ZNCC，
/// 返回窗口内所有局部极大（x, y, score）。
fn refine_window(
    img: &GrayImage,
    tpl: &GrayImage,
    tpl_stats: &TemplateStats,
    integral: &IntegralImage,
    integral_sq: &IntegralImage,
    center: (i32, i32),
    radius: i32,
) -> Vec<(i32, i32, f32)> {
    let (iw, ih) = img.dimensions();
    let (tw, th) = (tpl.width(), tpl.height());
    if tw > iw || th > ih || tw == 0 || th == 0 {
        return Vec::new();
    }
    let r = radius.max(0);
    let max_x = iw as i64 - tw as i64;
    let max_y = ih as i64 - th as i64;

    // 候选左上角坐标范围 [x0, x1] × [y0, y1]（并裁到图内）。
    let x0 = (center.0 as i64 - r as i64).max(0);
    let y0 = (center.1 as i64 - r as i64).max(0);
    let x1 = (center.0 as i64 + r as i64).min(max_x);
    let y1 = (center.1 as i64 + r as i64).min(max_y);
    if x1 < x0 || y1 < y0 {
        return Vec::new();
    }

    // 裁出窗口区域，连同模板一起做 CrossCorrelation，
    // 得到窗口内每个位置的 Σit（未归一化互相关）。
    let cx = x0 as u32;
    let cy = y0 as u32;
    let cw = ((x1 - x0) as u32) + tw;
    let ch = ((y1 - y0) as u32) + th;
    let crop = imageops::crop_imm(img, cx, cy, cw, ch).to_image();
    let corr = imgproc_match_template(&crop, tpl, MatchTemplateMethod::CrossCorrelation);

    // 逐位置算 ZNCC（Σi、Σi² 用积分图 O(1) 求）。
    let mut scored: Vec<(i32, i32, f32)> = Vec::new();
    for j in 0..corr.height() {
        for i in 0..corr.width() {
            let px = cx + i;
            let py = cy + j;
            let sum = sum_image_pixels(integral, px, py, px + tw - 1, py + th - 1)[0] as f64;
            let sum_sq = sum_image_pixels(integral_sq, px, py, px + tw - 1, py + th - 1)[0] as f64;
            let sum_it = corr.get_pixel(i, j)[0] as f64;
            let score = zncc(sum_it, sum, sum_sq, tpl_stats);
            if score > 0.0 {
                scored.push((px as i32, py as i32, score));
            }
        }
    }

    // 窗口内按分数从高到低做一次 NMS（同一次命中不要重复报）。
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(Ordering::Equal));
    let mut hits: Vec<(i32, i32, f32)> = Vec::new();
    for cand in scored {
        let dup = hits.iter().any(|k| {
            let dx = (k.0 - cand.0).abs() as f64;
            let dy = (k.1 - cand.1).abs() as f64;
            dx <= (tw as f64) * 0.5 && dy <= (th as f64) * 0.5
        });
        if !dup {
            hits.push(cand);
        }
    }
    hits
}

/// ZNCC = (Σit − T̄·Σi) / sqrt((Σi² − Ī·Σi)·(Σt² − T̄·Σt))
///
/// 分母接近 0（纯色模板 / 纯色窗口）时返回 0（该点无效）。
fn zncc(sum_it: f64, sum: f64, sum_sq: f64, tpl: &TemplateStats) -> f32 {
    if tpl.n <= 0.0 {
        return 0.0;
    }
    let mean_i = sum / tpl.n;
    // n·Var(i) 与 n·Var(t)
    let var_i = sum_sq - mean_i * sum;
    let var_t = tpl.sum_sq - tpl.mean * tpl.sum;
    if var_i <= 1e-9 || var_t <= 1e-9 {
        return 0.0;
    }
    let num = sum_it - tpl.mean * sum;
    let den = (var_i * var_t).sqrt();
    if den <= 1e-12 {
        return 0.0;
    }
    let z = (num / den) as f32;
    if z.is_finite() {
        z.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// 两个框的 IoU。
fn iou(a: &MatchBox, b: &MatchBox) -> f32 {
    let ax2 = a.x + a.w as i32;
    let ay2 = a.y + a.h as i32;
    let bx2 = b.x + b.w as i32;
    let by2 = b.y + b.h as i32;
    let ix = (ax2.min(bx2) - a.x.max(b.x)).max(0);
    let iy = (ay2.min(by2) - a.y.max(b.y)).max(0);
    let inter = (ix * iy) as f32;
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = (a.w * a.h) as f32;
    let area_b = (b.w * b.h) as f32;
    let union = area_a + area_b - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// 两个框的中心距离。
fn center_distance(a: &MatchBox, b: &MatchBox) -> f32 {
    let ax = a.x as f32 + a.w as f32 * 0.5;
    let ay = a.y as f32 + a.h as f32 * 0.5;
    let bx = b.x as f32 + b.w as f32 * 0.5;
    let by = b.y as f32 + b.h as f32 * 0.5;
    ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt()
}

/// 去重（NMS）：IoU 过大或中心过近的算同一个命中，保留分数高的。
fn nms(mut boxes: Vec<MatchBox>, max_keep: usize) -> Vec<MatchBox> {
    boxes.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    let mut kept: Vec<MatchBox> = Vec::new();
    for b in boxes {
        let min_dim = b
            .w
            .min(b.h)
            .min(kept.iter().map(|k| k.w.min(k.h)).min().unwrap_or(u32::MAX));
        let dup = kept.iter().any(|k| {
            iou(k, &b) > 0.3 || center_distance(k, &b) < (min_dim as f32) * 0.5
        });
        if dup {
            continue;
        }
        kept.push(b);
        if kept.len() >= max_keep {
            break;
        }
    }
    kept
}
