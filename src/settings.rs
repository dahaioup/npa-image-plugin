// 插件参数：core 侧的「插件设置」页会按 spec() 渲染，值以字符串下发。
use serde_json::{json, Value};

/// 当前生效的参数。
#[derive(Clone, Debug)]
pub struct Settings {
    /// 字体文件路径；空 = 按解析链找（插件数据目录 → 系统字体）
    pub font_path: String,
    /// 本地 MCP 端点的监听地址
    pub mcp_bind: String,
    /// 本地 MCP 端点的监听端口
    pub mcp_port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_path: String::new(),
            mcp_bind: std::env::var("NPA_IMAGE_MCP_BIND").unwrap_or_else(|_| "127.0.0.1".to_string()),
            mcp_port: std::env::var("NPA_IMAGE_MCP_PORT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(crate::DEFAULT_MCP_PORT),
        }
    }
}

impl Settings {
    /// 参数声明（对应 core 的 internal/plugin.SettingSpec）。
    pub fn spec() -> Vec<Value> {
        vec![
            json!({
                "key": "font_path",
                "label": "字体文件路径",
                "type": "string",
                "default": "",
                "description": "画文字时用的字体。留空按解析链找：环境变量 NPA_IMAGE_FONT → 插件数据目录里的字体（插件仓库兜底字体安装时落在这里）→ 系统字体。",
                "setting": "plugin.image.font_path",
            }),
            json!({
                "key": "mcp_bind",
                "label": "MCP 监听地址",
                "type": "string",
                "default": "127.0.0.1",
                "description": "本地 MCP 端点的监听地址。默认只监听回环，由 NPA 代理到 /plugins/image/mcp。改动需要重启插件。",
                "setting": "plugin.image.mcp_bind",
            }),
            json!({
                "key": "mcp_port",
                "label": "MCP 监听端口",
                "type": "number",
                "default": crate::DEFAULT_MCP_PORT.to_string(),
                "description": "本地 MCP 端点的监听端口。改动需要重启插件。",
                "setting": "plugin.image.mcp_port",
            }),
        ]
    }

    /// 当前值（core 的 SettingsValues 是 map[string]string）。
    pub fn values(&self) -> Value {
        json!({
            "font_path": self.font_path,
            "mcp_bind": self.mcp_bind,
            "mcp_port": self.mcp_port.to_string(),
        })
    }

    /// 接收 core 下发的参数变更。
    pub fn apply(&mut self, values: &Value) -> anyhow::Result<()> {
        if let Some(v) = values.get("font_path").and_then(|v| v.as_str()) {
            self.font_path = v.trim().to_string();
        }
        if let Some(v) = values.get("mcp_bind").and_then(|v| v.as_str()) {
            let v = v.trim();
            if !v.is_empty() {
                self.mcp_bind = v.to_string();
            }
        }
        if let Some(v) = values.get("mcp_port").and_then(|v| v.as_str()) {
            if let Ok(p) = v.trim().parse::<u16>() {
                self.mcp_port = p;
            }
        }
        Ok(())
    }
}
