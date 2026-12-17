# Apsinaut

在 Apple Silicon Mac 上从基拉韦厄火山口西缘出发，穿云升至 400 km，再回到同一块岩石旁。启动即播放 120 秒固定日照路线。按空格暂停，按方向键接管，按 **5** 看轨道日落。

| 1 · G1 西缘 | 2 · A1 10 km | 4 · O1 正下视 |
|---|---|---|
| [![地面](docs/m05/G1.png)](docs/m05/G1.png) | [![斜视](docs/m05/10km.png)](docs/m05/10km.png) | [![大岛](docs/m05/O1.png)](docs/m05/O1.png) |

[六个机位与实拍对照](docs/M0.5.md) · [M1 性能与稳定性报告](docs/M0.6.md) · [快速上手](docs/QuickStart.txt) · [项目计划](PLAN.md)

## 离线运行

解压 `dist/Apsinaut-M0.6-arm64.zip`，打开 **Apsinaut.app**。应用自带地形、底图和固定天气。采用本地 ad hoc 签名，未做 Apple 公证。可在解压目录运行 `shasum -a 256 -c SHA256SUMS` 校验。下列命令在解压目录中执行。

```sh
./Apsinaut.app/Contents/MacOS/apsinaut --tour sunset --once
./Apsinaut.app/Contents/MacOS/apsinaut --tour scan --once
```

日落演示用 12 秒让太阳沉入地平线。轨道扫描用 20 秒从 200 km 升至 800 km，同时扫过约 80° 方位角。两条路线都支持手动接管。`--once` 在自动驾驶停止时退出，交互时可省略。

| 操作 | 按键 |
|---|---|
| 暂停或继续，重新开始 | 空格，R |
| 平移，升降，调整航向和俯仰 | WASD，E / Q，方向键 |
| 速度翻倍或减半，转动太阳 | = / -，方括号 |
| G1 火山口，A1 10 km，A2 30 km | 1，2，3 |
| O1 正下视，O2 日落，800 km 地平线 | 4，5，6 |
| G2 低太阳，4.1 km 西海岸 | 7，8 |
| 保持当前日照，沿崖缘步行约 201 m | T |
| 曝光 − / + 0.25 EV，水平视场角 − / + 5° | 逗号 / 句号，Z / X |
| 切换晴空，恢复 0 EV、60° 和有云 | C，0 |
| 经纬网，清屏，保存画面与机位，退出 | G，B，P，Esc |

移动、转头、转动太阳或选择机位会暂停路线，空格从原时间点继续。数字机位恢复默认摄影设置。曝光范围 ±4 EV，视场角 35°–90°。默认往返和步行时可边播放边调摄影设置，回放已录制轨迹和轨道演示时改变摄影设置会暂停。R 退出步行并重播原路线。标题栏显示椭球高 h、离地高度 AGL、经纬度、脚下层级、绘制瓦片、待读组数、曝光、视场角和窗口帧间隔。海面近似取 h=0，最低离地 1.7 m，最高椭球高 800 km。内部固定 1600 × 1000，窗口按比例显示。

## 从源码构建与录制

首次构建需要 Rust、Cargo 和 macOS 命令行工具。依赖缓存齐全后可加 `--offline`。在项目根目录运行以下命令。

```sh
cargo build --release --locked
target/release/apsinaut
target/release/apsinaut --record runs/my-flight.csv
target/release/apsinaut --replay runs/my-flight.csv --once
```

录制文件必须是新文件。轨迹记录秒数、经纬度、椭球高、航向、俯仰、地固太阳向量、曝光、视场角和晴空开关。角度沿短弧插值，晴空开关在样本时刻切换。旧九列轨迹按默认摄影设置读取。P 覆盖 `runs/capture.png` 和单机位 `runs/capture.csv`，可用 `--replay runs/capture.csv` 复现。Finder 从根目录启动时输出在 `~/Library/Application Support/Apsinaut/runs/`。

`--sphere` 使用理想球，关闭真实地形和云层。`--grid` 开启经纬网。复现时需匹配这两个参数和精细包。应用读取包内 `Contents/Resources/assets/detail.tiles`，开发版优先读取可执行文件同目录的 `assets/detail.tiles`，再查构建时项目目录。缺失或加 `--no-detail` 时回退到基础地形。旧轨迹低于当地地面时会自动抬升。

## 验证与打包

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --release --locked
target/release/apsinaut --verify
target/release/apsinaut --bench earth
target/release/apsinaut --bench soak
python3 scripts/package.py
scripts/record.sh
```

`--verify` 在当前目录的 `runs/` 写入截图、参数和检查结果。测试基础层请换目录后加 `--no-detail`，以免覆盖同名输出。离屏基准可选 `empty`、`earth` 或 `soak`，前两种各 120 秒，最后一种连续 8 轮。打包脚本需要 Python 3.11+ 和本机 Cargo 缓存，录像脚本需要 Swift 和系统 H.264 编解码器，输出到 `runs/`，重录前请移走旧的同名 MP4。详见[复测说明](docs/M0.6.md)。

[底图](assets/manifest.json) · [瓦片与来源署名](assets/tiles.json) · [材质](assets/materials.json) · [天气](assets/weather.json) · [M0.4](docs/M0.4.md) · [M0.3](docs/M0.3.md) · [M0.2](docs/M0.2.md) · [M0.1](docs/M0.1.md)
