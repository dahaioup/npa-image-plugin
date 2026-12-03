// 字体解析链。
//
// 优先级（用户定的策略）：
//   1. 调用方/插件设置里显式给的字体路径
//   2. 环境变量 NPA_IMAGE_FONT
//   3. 插件数据目录里的字体（插件仓库兜底字体，安装时由插件管理器自动下载到数据目录）
//   4. 系统字体目录
//
// 找不到就用系统字体；一个都没有就明确报错，不静默降级（仓库规范：不假装成功）。
use ab_glyph::{Font, FontVec};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// 解析出来的字体，带来源说明（回给调用方，方便定位问题）。
pub struct ResolvedFont {
    pub font: FontVec,
    pub source: String,
}

/// 字体文件扩展名。
const FONT_EXTS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// 按优先级收集候选字体文件。
fn candidates(explicit: Option<&str>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(PathBuf::from(p));
        return out; // 显式指定了就不再兜底
    }
    if let Ok(p) = std::env::var("NPA_IMAGE_FONT") {
        let p = p.trim();
        if !p.is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    // 插件数据目录（插件管理器安装依赖的落点）
    for dir in data_dirs() {
        collect_fonts(&dir, 0, &mut out);
    }
    // 系统字体目录
    for dir in system_font_dirs() {
        collect_fonts(&dir, 0, &mut out);
    }
    out
}

/// 插件数据目录候选。
fn data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(d) = std::env::var("NPA_DATA_DIR") {
        if !d.trim().is_empty() {
            out.push(PathBuf::from(d));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        out.push(PathBuf::from(&home).join(".npa"));
        out.push(PathBuf::from(&home).join(".config").join("npa"));
    }
    if let Ok(app) = std::env::var("XDG_DATA_HOME") {
        if !app.trim().is_empty() {
            out.push(PathBuf::from(app).join("npa"));
        }
    }
    out
}

/// 系统字体目录候选。
fn system_font_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from("/System/Library/Fonts"));
        out.push(PathBuf::from("/System/Library/Fonts/Supplemental"));
        out.push(PathBuf::from("/Library/Fonts"));
    }
    #[cfg(target_os = "linux")]
    {
        out.push(PathBuf::from("/usr/share/fonts"));
        out.push(PathBuf::from("/usr/local/share/fonts"));
        out.push(PathBuf::from("/usr/share/fonts/truetype"));
        if let Ok(home) = std::env::var("HOME") {
            out.push(PathBuf::from(&home).join(".fonts"));
            out.push(PathBuf::from(&home).join(".local/share/fonts"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(windir) = std::env::var("WINDIR") {
            out.push(PathBuf::from(windir).join("Fonts"));
        }
        out.push(PathBuf::from("C:\\Windows\\Fonts"));
    }
    out
}

/// 在目录里递归找字体文件（限深 3 层，避免太慢）。
fn collect_fonts(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 3 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_fonts(&p, depth + 1, out);
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            if FONT_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
                out.push(p);
            }
        }
    }
}

/// 解析字体。sample 是待渲染的文本（可为空）：若候选字体缺字（尤其是中文），
/// 就继续往后找能覆盖的字体。
pub fn resolve(explicit: Option<&str>, sample: &str) -> Result<ResolvedFont> {
    let list = candidates(explicit);
    if list.is_empty() {
        bail!("找不到任何字体：设置里指定字体路径，或安装一个字体（插件仓库的兜底字体会自动装到插件数据目录），或依赖系统字体");
    }
    let mut first_ok: Option<(FontVec, String)> = None;
    for path in &list {
        let Some((font, source)) = load_font(path) else {
            continue;
        };
        if covers(&font, sample) {
            return Ok(ResolvedFont { font, source });
        }
        if first_ok.is_none() {
            first_ok = Some((font, source));
        }
    }
    match first_ok {
        Some((font, source)) => Ok(ResolvedFont { font, source }),
        None => bail!(
            "找到的字体都加载失败（试了 {} 个）",
            list.len()
        ),
    }
}

/// 读一个字体文件。TTC/OTC 取第一个字库。
fn load_font(path: &Path) -> Option<(FontVec, String)> {
    let data = std::fs::read(path).ok()?;
    let source = path.display().to_string();
    if let Ok(font) = FontVec::try_from_vec(data.clone()) {
        return Some((font, source));
    }
    // 字体集合（TTC/OTC）：逐个索引试
    for idx in 0..8u32 {
        if let Ok(font) = FontVec::try_from_vec_and_index(data.clone(), idx) {
            return Some((font, format!("{source}#{idx}")));
        }
    }
    None
}

/// 字体是否覆盖 sample 里的所有字符（空白跳过）。
fn covers(font: &FontVec, sample: &str) -> bool {
    if sample.trim().is_empty() {
        return true;
    }
    sample.chars().all(|c| {
        c.is_whitespace() || c.is_control() || font.glyph_id(c).0 != 0
    })
}

/// 供 annotate 算子使用：拿不到字体时给出可操作的错误信息。
pub fn require(explicit: Option<&str>, sample: &str) -> Result<ResolvedFont> {
    resolve(explicit, sample).with_context(|| "解析字体失败".to_string())
}
