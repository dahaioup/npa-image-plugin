# npa-image —— NPA 图像插件

给 NPA 用的图像能力插件：格式转换、色彩处理、裁剪、标注绘制、模板匹配、取色块。
纯 Rust 实现（`image` + `imageproc`），零 CGO，产物在 1 MB 量级。

## 它是什么

一个标准的 NPA 插件（形态参照 `npa-remote`）：进程被 NPA 拉起后同时提供两条通道——

- **stdio JSON-RPC**：NPA 用它握手、下发参数、探活（`plugin.initialize` / `plugin.health` / `plugin.settings.*`）。
- **本地 MCP 端点**：默认 `127.0.0.1:56754` 的 `POST /mcp`，由 NPA 代理到 `/plugins/image/mcp`，Agent 通过它调工具。

插件不启用 TLS：端点只监听回环，跨机访问一律走 NPA 自己的通道。

## 工具

core 代理插件 MCP 时会自动加插件 ID 前缀，所以实际调用的全名是 `npa-image.<工具名>`。

| 工具 | 作用 |
| --- | --- |
| `convert` | 格式转换（png/jpg/webp/tiff/gif/bmp）与缩放（exact/contain/cover） |
| `color` | 色彩处理：灰度、反色、亮度、对比度、饱和度、二值化、模糊、锐化、HSV 选区、形态学开闭 |
| `crop` | 区域裁剪 |
| `annotate` | 画框 + 文字标注 |
| `draw` | 矢量绘制：直线、贝塞尔曲线、填充多边形、矩形、椭圆、圆、箭头 |
| `match` | 模板匹配：多尺度 ZNCC，返回 bbox + 置信度 |
| `find_color` | 按 HSV 区间找色块，返回 bbox + 面积 + 平均色 |

工具参数与返回值的 schema 见 `src/tools.rs`，或启动后 `POST /mcp` 调 `tools/list` 自取。

## 常用调用链

```
screen.read（core 插件，拿到设备本地截图路径）
  → npa-image.match（同一台机器上的插件，直接读那个路径）
  → 拿到 bbox
  → screen.click（点上去）
```

截图以文件形式落在本机资源目录，插件与 core 同机，不需要额外的图像传输通道。

## 字体

画文字需要字体，按这个顺序找：

1. 调用方/插件设置里显式给的路径（`font_path`）
2. 环境变量 `NPA_IMAGE_FONT`
3. 插件数据目录里的字体（`~/.npa` / `~/.config/npa` / `$XDG_DATA_HOME/npa` 等）——插件仓库的兜底字体安装时就落在这里
4. 系统字体目录

一个都没有会明确报错，不静默降级。系统中文字体覆盖不全时会自动往后找能覆盖的字体。

## 开发

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release
cargo run -- selftest     # 造测试图把七个工具全跑一遍
cargo run -- plugin       # 插件模式（stdio + 本地 MCP 端点）
cargo run -- mcp --port 56754
```

`selftest` 会输出产物到系统临时目录的 `npa-image-selftest/`。

## 构建产物

`.github/workflows/build.yml` 出五个目标：

| 目标 | 工具链 | 说明 |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | 原生 cargo | |
| `aarch64-unknown-linux-gnu.2.28` | zig + cargo-zigbuild | 链 glibc 2.28，麒麟 V10 / UOS 20 能直接跑 |
| `x86_64-pc-windows-msvc` | 原生 cargo | |
| `x86_64-apple-darwin` | macos-13 | |
| `aarch64-apple-darwin` | macos-14 | |

产物 `npa-plugin-image_<goos>_<goarch>.tar.gz`，包内可执行文件名是 `npa-image-<goos>-<goarch>`
（core 按这个名字找插件进程）。CI 带 20MB 体积门禁。

## 许可

MIT OR Apache-2.0
