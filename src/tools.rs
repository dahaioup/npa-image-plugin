// 工具面：JSON Schema 定义 + 分发。
//
// 同一份定义同时供两条通道使用：
//   - stdio 插件协议（core → 插件，方法名 image.xxx）
//   - 本地 MCP 端点（POST /mcp，工具名用短名）
//
// 工具名是短名（convert / color / ...）：core 代理插件 MCP 时会按插件 ID 自动加前缀
// （npa-image.convert），插件自己再带 image. 前缀就会变成 npa-image.image.convert。
use crate::ops;
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// 一个工具的定义。
#[derive(Clone, Debug)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

fn schema(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
    })
}

/// 工具清单。
pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "convert",
            description: "格式转换：把图片转成另一种格式，可选缩放。输入支持 jpeg/png/gif/tiff/bmp/webp；输出不支持 webp 编码（image 0.25 只有解码器）。",
            schema: schema(
                json!({
                    "input": {"type": "string", "description": "输入图片路径"},
                    "output": {"type": "string", "description": "输出图片路径；留空落到临时目录"},
                    "format": {"type": "string", "enum": ["auto", "jpeg", "png", "gif", "tiff", "bmp"], "description": "输出格式，默认按输出扩展名"},
                    "quality": {"type": "integer", "minimum": 1, "maximum": 100, "description": "jpeg 质量"},
                    "resize": {
                        "type": "object",
                        "description": "可选的尺寸调整",
                        "properties": {
                            "width": {"type": "integer"},
                            "height": {"type": "integer"},
                            "fit": {"type": "string", "enum": ["exact", "contain", "cover"], "description": "exact 拉伸 / contain 内接 / cover 外接后居中裁切"}
                        }
                    }
                }),
                &["input"],
            ),
        },
        Tool {
            name: "color",
            description: "色彩处理：按顺序执行一串算子（灰度/反色/亮度/对比度/饱和度/二值化/高斯模糊/锐化/HSV 选区/开闭运算）。",
            schema: schema(
                json!({
                    "input": {"type": "string", "description": "输入图片路径"},
                    "output": {"type": "string", "description": "输出图片路径；留空落到临时目录"},
                    "quality": {"type": "integer", "minimum": 1, "maximum": 100},
                    "ops": {
                        "type": "array",
                        "description": "算子列表，按顺序执行",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": {"type": "string", "enum": ["grayscale", "invert", "brightness", "contrast", "saturation", "threshold", "blur", "sharpen", "hsv_range", "morph_open", "morph_close"]},
                                "amount": {"type": "number", "description": "brightness/contrast/saturation 的强度，-1 ~ 1"},
                                "value": {"type": "integer", "description": "threshold 的阈值 0–255"},
                                "sigma": {"type": "number", "description": "blur/sharpen 的高斯半径"},
                                "radius": {"type": "integer", "description": "morph_open/morph_close 的半径 1–255"},
                                "min_h": {"type": "number"}, "max_h": {"type": "number"},
                                "min_s": {"type": "number"}, "max_s": {"type": "number"},
                                "min_v": {"type": "number"}, "max_v": {"type": "number"},
                                "mode": {"type": "string", "enum": ["mask", "keep"], "description": "hsv_range 范围外的处理方式"}
                            },
                            "required": ["op"]
                        }
                    }
                }),
                &["input", "ops"],
            ),
        },
        Tool {
            name: "crop",
            description: "裁剪：按矩形区域裁出图片。",
            schema: schema(
                json!({
                    "input": {"type": "string", "description": "输入图片路径"},
                    "output": {"type": "string", "description": "输出图片路径；留空落到临时目录"},
                    "region": {
                        "type": "object",
                        "properties": {
                            "x": {"type": "integer"}, "y": {"type": "integer"},
                            "width": {"type": "integer"}, "height": {"type": "integer"}
                        },
                        "required": ["x", "y", "width", "height"]
                    }
                }),
                &["input", "region"],
            ),
        },
        Tool {
            name: "annotate",
            description: "标注：给目标画框并加文字标签（字体按解析链找：设置路径 → 环境变量 → 插件数据目录 → 系统字体）。",
            schema: schema(
                json!({
                    "input": {"type": "string", "description": "输入图片路径"},
                    "output": {"type": "string", "description": "输出图片路径；留空落到临时目录"},
                    "annotations": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "x": {"type": "integer"}, "y": {"type": "integer"},
                                "width": {"type": "integer"}, "height": {"type": "integer"},
                                "label": {"type": "string"},
                                "color": {"type": "string", "description": "#RRGGBB"},
                                "label_color": {"type": "string", "description": "#RRGGBB"}
                            },
                            "required": ["x", "y", "width", "height"]
                        }
                    },
                    "font_path": {"type": "string", "description": "字体文件路径；留空按解析链找"},
                    "font_size": {"type": "number", "description": "字号（像素），默认 16"},
                    "stroke_width": {"type": "integer", "description": "框线粗细，默认 2"}
                }),
                &["input", "annotations"],
            ),
        },
        Tool {
            name: "draw",
            description: "矢量绘制：直线、曲线、填充区域、矩形、椭圆、圆、箭头。",
            schema: schema(
                json!({
                    "input": {"type": "string", "description": "输入图片路径"},
                    "output": {"type": "string", "description": "输出图片路径；留空落到临时目录"},
                    "shapes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "type": {"type": "string", "enum": ["line", "curve", "fill_polygon", "rect", "ellipse", "circle", "arrow"]},
                                "from": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                                "to": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                                "control_a": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                                "control_b": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                                "points": {"type": "array", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}},
                                "even_odd": {"type": "boolean"},
                                "x": {"type": "number"}, "y": {"type": "number"},
                                "width": {"type": "number"}, "height": {"type": "number"},
                                "cx": {"type": "number"}, "cy": {"type": "number"},
                                "rx": {"type": "number"}, "ry": {"type": "number"},
                                "r": {"type": "number"},
                                "filled": {"type": "boolean"}
                            },
                            "required": ["type"]
                        }
                    },
                    "stroke": {"type": "string", "description": "描边色 #RRGGBB，默认红"},
                    "fill": {"type": "string", "description": "填充色 #RRGGBB，默认同描边色"},
                    "stroke_width": {"type": "integer", "description": "描边粗细，默认 2"},
                    "quality": {"type": "integer", "minimum": 1, "maximum": 100}
                }),
                &["input", "shapes"],
            ),
        },
        Tool {
            name: "match",
            description: "模板匹配：在图里找出模板出现的位置，返回坐标与相似度。默认阈值 0.75，用 ZNCC 归一化互相关。",
            schema: schema(
                json!({
                    "image": {"type": "string", "description": "被搜索的图片路径"},
                    "template": {"type": "string", "description": "模板图片路径"},
                    "threshold": {"type": "number", "description": "相似度阈值 0–1，默认 0.75"},
                    "scales": {"type": "array", "items": {"type": "number"}, "description": "模板多尺度系数，默认 [1.0]"},
                    "max_results": {"type": "integer", "description": "最多返回几个，默认 10"}
                }),
                &["image", "template"],
            ),
        },
        Tool {
            name: "find_color",
            description: "取色块：按 HSV 区间找图里成片的区域（按钮、图标、状态灯），返回每个色块的坐标与面积。",
            schema: schema(
                json!({
                    "image": {"type": "string", "description": "图片路径"},
                    "min_h": {"type": "number", "description": "色相下界 0–360"},
                    "max_h": {"type": "number", "description": "色相上界 0–360"},
                    "min_s": {"type": "number", "description": "饱和度下界 0–1，默认 0"},
                    "max_s": {"type": "number", "description": "饱和度上界 0–1，默认 1"},
                    "min_v": {"type": "number", "description": "明度下界 0–1，默认 0"},
                    "max_v": {"type": "number", "description": "明度上界 0–1，默认 1"},
                    "min_area": {"type": "integer", "description": "最小面积（像素），默认 1"},
                    "max_results": {"type": "integer", "description": "最多返回几个"},
                    "output": {"type": "string", "description": "可选：把命中的色块画框输出到这张图"}
                }),
                &["image", "min_h", "max_h"],
            ),
        },
    ]
}

/// 按名字找工具。
pub fn find(name: &str) -> Option<Tool> {
    tools().into_iter().find(|t| t.name == name)
}

/// 执行一个工具。
pub fn call(name: &str, args: Value) -> Result<Value> {
    match name {
        "convert" => {
            let p: ops::convert::ConvertParams = parse(args)?;
            let saved = ops::convert::convert(&p)?;
            Ok(serde_json::to_value(saved)?)
        }
        "color" => {
            let p: ops::color::ColorParams = parse(args)?;
            let saved = ops::color::color(&p)?;
            Ok(serde_json::to_value(saved)?)
        }
        "crop" => {
            let p: ops::crop::CropParams = parse(args)?;
            let saved = ops::crop::crop(&p)?;
            Ok(serde_json::to_value(saved)?)
        }
        "annotate" => {
            let p: ops::annotate::AnnotateParams = parse(args)?;
            let out = ops::annotate::annotate(&p)?;
            Ok(serde_json::to_value(out)?)
        }
        "draw" => {
            let p: ops::draw::DrawParams = parse(args)?;
            let saved = ops::draw::draw(&p)?;
            Ok(serde_json::to_value(saved)?)
        }
        "match" => {
            let p: ops::match_tool::MatchParams = parse(args)?;
            let boxes = ops::match_tool::match_template(&p)?;
            Ok(serde_json::to_value(boxes)?)
        }
        "find_color" => {
            let p: ops::find_color::FindColorParams = parse(args)?;
            let blobs = ops::find_color::find_color(&p)?;
            Ok(serde_json::to_value(blobs)?)
        }
        other => bail!("没有这个工具: {other}"),
    }
}

/// 解析参数。
fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|e| anyhow::anyhow!("参数不对: {e}"))
}
