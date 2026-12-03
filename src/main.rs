// NPA 图像插件。
//
// 两种跑法：
//   npa-image plugin   —— 插件模式：NPA 用 stdio 拉起本进程做握手/设置/探活，
//                        同时在本机开一个 MCP 端点（默认 127.0.0.1:56754），
//                        由 NPA 主体代理到 /plugins/image/mcp。
//   npa-image mcp      —— 只开 MCP 端点（调试用）。
//   npa-image selftest —— 自检：造测试图把全部算子跑一遍。
//
// stdout 属于插件协议，日志一律写 stderr。
mod font;
mod mcp;
mod ops;
mod pluginrpc;
mod selftest;
mod settings;
mod tools;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// 插件标识（core 用它做命名空间与代理路径）。
pub const PLUGIN_ID: &str = "npa-image";
/// 插件显示名。
pub const PLUGIN_NAME: &str = "NPA 图像插件";
/// 本地 MCP 端点的默认端口（官方插件段 56750–56799）。
pub const DEFAULT_MCP_PORT: u16 = 56754;

#[derive(Parser)]
#[command(name = "npa-image", version, about = "NPA 图像插件：格式转换 / 色彩处理 / 裁剪 / 标注绘制 / 模板匹配 / 取色块")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 插件模式：由 NPA 通过 stdio 启动。
    Plugin {
        /// 本地 MCP 端点的监听地址
        #[arg(long, default_value = "127.0.0.1")]
        mcp_bind: String,
        /// 本地 MCP 端点的监听端口
        #[arg(long, default_value_t = DEFAULT_MCP_PORT)]
        mcp_port: u16,
    },
    /// 只开本地 MCP 端点（调试用）。
    Mcp {
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        #[arg(long, default_value_t = DEFAULT_MCP_PORT)]
        port: u16,
    },
    /// 自检：造测试图把全部算子跑一遍。
    Selftest,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Plugin { mcp_bind, mcp_port } => {
            // MCP 端点放到后台线程跑，主线程进 stdio 插件循环。
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let bind = mcp_bind.clone();
            std::thread::spawn(move || {
                rt.block_on(async move {
                    if let Err(e) = mcp::serve(&bind, mcp_port).await {
                        tracing::error!(error = %e, "MCP 端点退出");
                    }
                });
            });
            let mut s = settings::Settings {
                mcp_bind,
                mcp_port,
                ..Default::default()
            };
            pluginrpc::run(&mut s)
        }
        Command::Mcp { bind, port } => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(mcp::serve(&bind, port))
        }
        Command::Selftest => selftest::run(),
    }
}
