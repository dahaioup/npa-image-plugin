// 模板匹配的工具层包装：把 JSON 参数翻译成 matching 模块的调用。
use super::matching::{match_template as match_impl, MatchBox, MatchOptions};
use super::load;
use anyhow::Result;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct MatchParams {
    /// 被搜索的图片路径
    pub image: String,
    /// 模板图片路径
    pub template: String,
    /// 相似度阈值（ZNCC，0–1），默认 0.75
    #[serde(default)]
    pub threshold: Option<f32>,
    /// 模板多尺度系数，默认 [1.0]
    #[serde(default)]
    pub scales: Option<Vec<f32>>,
    /// 最多返回几个，默认 10
    #[serde(default)]
    pub max_results: Option<usize>,
}

pub fn match_template(p: &MatchParams) -> Result<Vec<MatchBox>> {
    let image = load(&PathBuf::from(&p.image))?;
    let template = load(&PathBuf::from(&p.template))?;
    let opts = MatchOptions {
        threshold: p.threshold.unwrap_or(0.75),
        scales: p.scales.clone().unwrap_or_else(|| vec![1.0]),
        max_results: p.max_results.unwrap_or(10),
        ..MatchOptions::default()
    };
    match_impl(&image, &template, &opts)
}
