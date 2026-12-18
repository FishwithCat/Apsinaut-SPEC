# Apsinaut

在 Apple Silicon Mac 上从基拉韦厄火山口西缘出发，穿云升至 400 km，再回到同一块岩石旁。启动即播放 120 秒固定日照路线。按空格暂停，按方向键接管，按 **5** 看轨道日落。

| 1 · G1 西缘 | 2 · A1 10 km | 4 · O1 正下视 |
|---|---|---|
| [![地面](docs/m11/G1.png)](docs/m11/G1.png) | [![斜视](docs/m11/10km.png)](docs/m11/10km.png) | [![大岛](docs/m11/O1.png)](docs/m11/O1.png) |

[M1.1 机位、实拍和性能报告](docs/M1.1.md) · [MVP0 对照](docs/M0.5.md) · [快速上手](docs/QuickStart.txt) · [MVP1 计划](PLAN-MVP1.md)

## M2.6 · 动态天气、海浪与近地轨道云系

[完整应用](dist/Apsinaut-M2.6-arm64.zip) · [基础应用](dist/Apsinaut-Base-M2.6-arm64.zip) · [动态天气和海面录像](runs/m26/final/weather.mp4) · [轨道录像](runs/m26/final/route.mp4) · [同机位对照和测试报告](docs/M2.6.md)

| 400 km 大岛上空，同一日照和镜头 | M2.5 | M2.6 |
|---|---|---|
| 正下视 | [![旧云场](docs/m26/before-O1.png)](docs/m26/before-O1.png) | [![信风云团和迎风坡](docs/m26/O1.png)](docs/m26/O1.png) |

按 **4** 从 400 km 看云带，按 **2** 查看近景。默认路线的时钟暂停。按反引号从当前画面的太阳位置开始昼夜循环，再按一次暂停。默认速度为 1 倍，英文单引号加倍，分号减半。

想快速看昼夜交替，默认启动后按 **9** 看全盘，用英文单引号加速到 8192 倍，再按反引号，约 10.5 秒走完地球上的一天。

下面的天气和海面演示使用固定日照，都先定机位 4 秒，再横移 4 秒。天气演示用 60 倍模拟时间，海面演示用正常速度。

```sh
cargo build --release --locked
target/release/apsinaut --offline --tour weather --once
target/release/apsinaut --offline --tour sea --once
target/release/apsinaut --offline --review weather
```

`--fixed-weather` 将风、云和波浪固定在历元，可继续改变太阳。`--no-clouds` 关闭云、云影与局部雾，`--no-water` 停用水面材质并保留水位和岸线。与影像和积分模式一样，回放时需另行指定这些开关。天气来自离线程序模拟。动态演示达到了短测帧时预算，穿云和跨海仍超时，运动观感待交互评审。

## M2.5 · 轨道影像、云系、海洋与夜景

[完整应用](dist/Apsinaut-M2.5-arm64.zip) · [基础应用](dist/Apsinaut-Base-M2.5-arm64.zip) · [独立 Orbit 包](dist/Apsinaut-Orbit-M2.5.zip) · [32 秒轨道录像](runs/m25/final/route.mp4) · [昼夜对照与测试报告](docs/M2.5.md)

从富士山上空 12 km 飞向关东平原，经东京湾升至太平洋上空 400 km。解压后在应用目录运行 `./Apsinaut.app/Contents/MacOS/apsinaut --offline --replay coast.csv --once`。开发版在项目根目录运行以下命令。

```sh
cargo build --release --locked
target/release/apsinaut --offline --replay docs/m25/coast.csv --once
target/release/apsinaut --offline --review orbit
target/release/apsinaut --offline --review bench --segments coast
```

Orbit 包给日本部分地区增加约 464 m 的日间影像和夜光，全球夜光约 4.9 km。白天地表仍以 2700 × 1350 全球底图为后备。按 **I** 切换增强影像与灯光，**C** 对照晴空。可用 `--no-lights` 单独关闭夜光，`--no-orbit` 停用整个 Orbit 包，`--legacy-weather` 对照 M2.4 云场。这些选项需在回放时另行指定。离屏上穿、下穿仍超出帧时间预算，正常速度交互评审待完成。

## M2.4 · 大气与光照

[完整应用](dist/Apsinaut-M2.4-arm64.zip) · [基础应用](dist/Apsinaut-Base-M2.4-arm64.zip) · [七机位日出录像](runs/m24/final/dawn.mp4) · [原图、性能和限制](docs/M2.4.md)

从珠峰南侧山谷看第一束阳光照亮山脊，再到峰顶上方看远山。两段各约 4 秒，太阳沿相同路径移动，曝光固定为 EV 0。解压后的应用目录也带有 `valley.csv` 和 `peak.csv`。日常飞行仍用固定曝光，可按逗号和句号调节。

```sh
cargo build --release --locked
target/release/apsinaut --offline --replay docs/m24/valley.csv --once
target/release/apsinaut --offline --replay docs/m24/peak.csv --once
target/release/apsinaut --offline --tour sunset --once
```

在单独目录用 `--review bench --segments dawn` 测七个高度。诊断时加 `--air-mode single` 关闭多重散射，`march` 改用逐像素视线积分，`refresh` 强制刷新启用中的白天散射表。默认 `default` 使用缓存。轨迹不记录这些对照选项。

## M2.3 · 行星时间、自转与昼夜

[完整应用](dist/Apsinaut-M2.3-arm64.zip) · [基础应用](dist/Apsinaut-Base-M2.3-arm64.zip) · [两种视角、测试与限制](docs/M2.3.md) · [地表固连录像](runs/m23/after/day.mp4) · [空间固定录像](runs/m23/after/spin.mp4)

默认路线仍为固定日照。以下两段都从 2026 年 3 月 20 日 18:00 UTC 的夏威夷上空出发，12 秒看完一天。先用 `day` 看晨昏线移过同一地点，再用 `spin` 看大陆转过视野。第三条启动命令可自由控制时间和相机。解压后可将命令里的可执行文件换为 `./Apsinaut.app/Contents/MacOS/apsinaut`。

```sh
cargo build --release --locked
target/release/apsinaut --offline --tour day --once
target/release/apsinaut --offline --tour spin --once
target/release/apsinaut --offline --globe --date 2026-03-20T18:00:00Z --time-scale 3600 --space
```

| 操作 | 按键或参数 |
|---|---|
| 输入日期，恢复日期日照 | **O**，输入 `YYYY-MM-DDTHH:MM:SSZ` 后回车，接受 1800–2199 年 UTC |
| 暂停或恢复模拟时钟 | 反引号键。保留当前时刻、太阳方向和倍率。启动加 `--paused` 可固定日期 |
| 倍率减半或加倍 | 英文分号或单引号，范围 1–86400 倍 |
| 地表固连与空间固定互切 | 反斜杠键。锁定和着陆回到地表固连，切到空间固定解除锁定 |
| 改用手动日照 | **F** 或方括号 |
| 暂停、继续或定位轨迹 | 空格控制播放，Page Up 前进 5 秒，Page Down 后退 5 秒，**R** 重播 |

从默认或手动日照启动时，窗口显示 Relative。太阳保留当前赤纬，直射点随天体自转沿纬线移动。按 **O** 输入日期或用 `--date` 启动可切换到 Date，按 UTC 日期计算太阳位置。暂停和恢复会保留该模式。含 `relative` 日照的录制文件需用支持该模式的版本回放。

时间参数只用于自由导航和内置往返路线。只给倍率、`--space` 或 `--paused` 时从 2000-01-01T12:00:00Z 开始，`--space` 默认全盘。回放与演示自带时间设置，手动调整时钟或参考系会接管。Tab 切换天体时重置时钟。M2.5 已加入夜光，M2.6 起天气和波浪跟随模拟时钟。

## MVP2 开发版 · 穿云与山脊

[实施计划](PLAN-MVP2.md) · [M2.0 固定轨迹和珠峰剖面](docs/M2.0.md) · [M2.1 稳定性、启动与性能](docs/M2.1.md) · [M2.2 地形实测](docs/M2.2.md) · [珠峰滑动对照与剖面](docs/m22/index.html)

[M2.2 完整应用](dist/Apsinaut-M2.2-arm64.zip)包含夏威夷和喜马拉雅。解压后在应用所在目录运行 `./Apsinaut.app/Contents/MacOS/apsinaut --offline --replay everest.csv --once`，或按 **J** 输入 `27.988,86.925`。独立的[基础版](dist/Apsinaut-Base-M2.2-arm64.zip)、[喜马拉雅包](dist/Apsinaut-Himalaya-M2.2.zip)和[夏威夷包](dist/Apsinaut-Hawaii-M2.2.zip)可按[说明](docs/M2.2.md)组合。归档在本机，其他工作区用 `python3 scripts/package.py` 构建当前版本。应用采用本机 ad hoc 签名，未公证。

喜马拉雅包覆盖珠峰及周边约 46 × 50 km，采用 Copernicus GLO-30 地表模型。冰川和雪盖是程序化推断。加 `--no-detail` 同时停用地形增强和 Orbit 包。默认 `--terrain-lod hysteresis`，可用 `adaptive` 和 `morph` 比较换级。用 `--review bench --segments mountain` 单测 20 秒山地往返，保留旧版 `all` 的时长。

从源码构建，使用本地资产即可复现。默认使用 [`stable` 穿云采样](docs/M2.1-flicker.md)。用 `--cloud-mode balanced` 复现修复前的画面，`--cloud-mode baseline` 复现 M2.0，`--cloud-mode history` 试验重投影。另有三个独立实验，`--cloud-mode density` 增加近景密度细节，`shadow` 加深云体自阴影，`scatter` 近似二次散射。回放时按空格暂停，按 **K** 在终端读取相机和指针位置，按 **N** 查看云采样诊断，历史模式下按 **Y** 查看拒绝原因。再按同一诊断键恢复。按 **M** 查看地形网格。

```sh
cargo build --release --locked
target/release/apsinaut --offline --timeline --replay docs/m20/up.csv --once
target/release/apsinaut --offline --replay docs/m20/down.csv --once
target/release/apsinaut --offline --replay docs/m20/everest.csv --once
```

`--review everest` 生成六机位默认与分级截图及剖面。`--review bench`、`--review errors` 和 `--review movie` 默认保留 54 秒六段，添加 `--segments all` 覆盖 71 秒十一段，也可指定 `--segments up,down`。`--review errors` 保留每格 4 点参考，`--review errors16` 另存每格 16 点的离线对照。输出会写入当前工作目录的 runs，另建目录保存每组。视频模式向标准输出写原始 RGBA，编码方法见 [M2.1](docs/M2.1.md)。

## M1.5 近景材质与夏威夷增强包

解压 [M1.5 离线应用](dist/Apsinaut-M1.5-arm64.zip)，打开 **Apsinaut.app**。默认包含夏威夷增强包。按 **1** 看西缘岩石，**7** 切换低太阳，**T** 沿火山口步行。按 **J** 输入 `47.4,106.5` 浏览蒙古草原，或 `23.2,12.2` 浏览撒哈拉。落地后用 **V** 平视，**F** 照亮当地。岩石和草簇只影响画面与阴影。

[七处地面对照](docs/m15/index.html) · [同轨迹录像](runs/m15/video/comparison.mp4) · [数据、测试和限制](docs/M1.5.md) · [独立增强包](dist/Apsinaut-Hawaii-M1.5.zip)

开发版可直接运行以下命令。回放轨迹固定了太阳和相机，手动跳转的方向可能不同。

```sh
cargo build --release --locked
target/release/apsinaut --offline --replay docs/m15/steppe.csv --once
target/release/apsinaut --offline --no-detail
target/release/apsinaut --offline --review ground
```

## M1.4 全球影像与水体

解压 [Apsinaut-M1.4-arm64.zip](dist/Apsinaut-M1.4-arm64.zip)，打开 **Apsinaut.app**。默认离线，内置全球底图、独立水体分类和富士山、文昌两处约 10 m 的 Sentinel-2 影像，保留夏威夷增强包。应用采用本机 ad hoc 签名，未做 Apple 公证。

按 **J** 输入 `35.3606,138.7274` 到富士山或 `19.614,110.951` 到文昌。下降到约 12 km 时滚动一下接管，按 **F** 照亮当地。用 **I** 切换高清影像，**M** 查看地形网格。标题栏显示脚下影像来源、标称分辨率和就绪页数。可用 `31.5,35.5` 和 `31.86,35.46` 对比死海与附近低洼陆地。

[同机位滑动对照](docs/m14/index.html) · [实测与复现步骤](docs/M1.4.md) · [影像清单](assets/imagery.json) · [水体清单](assets/water.json)

## M1.3 全球离线地形与流式加载

解压 [Apsinaut-M1.3-arm64.zip](dist/Apsinaut-M1.3-arm64.zip)，打开 **Apsinaut.app**。全球六面地形细化至 L8，夏威夷局部最高 L20。按 **9** 看整盘，双击山脊下降。标题栏显示脚下层级和待加载组数。全球仍用 60″ 高程和 2700 × 1350 底图，网格加密不会增加原始测量细节。

默认从本机读取。只有显式指定 `--remote URL` 才会从匹配版本的 APS4 镜像补块。加 `--offline` 时只用安装包和已校验缓存。可用 `--cache DIR`、`--cache-mib 0..10240` 指定下载缓存路径和上限，默认 5 GiB。完整包无需配置服务器。

[格式、缓存行为及流式回归](docs/M1.3.md) · [生成清单](assets/aps4.json) · [本地故障复测](scripts/check_stream.py)

## M1.2 全球导航

解压 [Apsinaut-M1.2-arm64.zip](dist/Apsinaut-M1.2-arm64.zip)，打开 **Apsinaut.app**，按 **9** 从地球上空 36,000 km 开始。也可以直接用 `target/release/apsinaut --offline --globe`。本机 ad hoc 签名，未做 Apple 公证。离线包保存在本机，其他工作区可用 `python3 scripts/package.py` 重建。

| 操作 | 控制 |
|---|---|
| 进入日照全景，按当前视场角返回全景 | 9，H 或 Home |
| 旋转地球，缩放 | 正下视时左键拖动，滚轮、双指滚动或捏合 |
| 锁定并下降到离地 1.7 m | 双击地表，滚动可中途接管高度 |
| 锁定点击处，切换中心锁定，解除锁定 | 右键，L，U |
| 跳到当地 400 km 并下降 | J，在标题栏输入纬度,经度，回车确认，Esc 取消 |
| 解除锁定并平视，将太阳移至当前地点正上方 | V，F |

在 J 输入框中可试 `35.3606,138.7274`，也可启动时加 `--goto 35.3606,138.7274`。南纬、西经用负号。斜视时左键拖动转头。地球最高椭球高 50,000 km。夏威夷以外的地形在 M1.2 为 L6，在 M1.3 为 L8。底图分辨率有限，贴地俯视可能接近纯色，可按 **V** 看地平线。

[两档全景、拾取与落地验证](docs/M1.2.md) · [跨洲轨迹](docs/m12/landing.csv) · [完整操作说明](docs/QuickStart.txt)

## M1.1 夏威夷离线版

解压 [Apsinaut-M1.1-arm64.zip](dist/Apsinaut-M1.1-arm64.zip)，打开 **Apsinaut.app**。本机 ad hoc 签名，未做 Apple 公证。按 **2** 或 **3** 观察云层，**4** 到轨道，**C** 切换晴空，**I** 切换夏威夷东部约 10 m 影像和配套坡向。地形和碰撞不随 I 改变。影像取自 2021 年合成，云是固定种子的模拟天气。

[原图滑动对照](docs/m11/index.html) · [54 秒并排录像](runs/m11/video/comparison.mp4) · [A1 转头轨迹](docs/m11/A1.csv) · [A2 转头轨迹](docs/m11/A2.csv) · [数据与校验](assets/region.json)。录像和应用包保存在本机，其他工作区可按[复测步骤](docs/M1.1.md)生成。

## 源码版

默认仍播放地球路线。按 **Tab** 切换天体，从新天体的地面重新出发。切换会退出当前回放或步行，录制继续。干燥测试星体半径 1,000 km，按 **1** 到坑底、**4** 看轨道正下方、**6** 看地平线、**8** 看山峰。无水面时椭球高可以为负，最低离地仍是 1.7 m。**T** 只在地球启用。

```sh
cargo build --release --locked
target/release/apsinaut --offline --body dry-test
target/release/apsinaut --bodies examples/thin.csv --body dry-test
target/release/apsinaut --bodies examples/bodies.csv --body ochre
```

[配置格式、对照录像和实机回归](docs/M1.0.md) · [MVP1 计划](PLAN-MVP1.md)

## MVP0 离线发行包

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
| 切换晴空，切换区域影像，恢复 0 EV、60° 和有云 | C，I，0 |
| 经纬网，清屏，保存画面与机位，退出 | G，B，P，Esc |

移动、转头、转动太阳或选择机位会暂停路线，空格从原时间点继续。数字机位恢复默认摄影设置。曝光范围 ±4 EV，视场角 35°–90°。默认往返和步行时可边播放边调摄影设置，回放已录制轨迹和轨道演示时改变摄影设置会暂停。R 退出步行并重播原路线。标题栏显示椭球高 h、离地高度 AGL、经纬度、脚下层级、绘制瓦片、待读组数、曝光、视场角和窗口帧间隔。海面近似取 h=0，最低离地 1.7 m。MVP0 包的最高椭球高为 800 km，M1.2 地球为 50,000 km。内部固定 1600 × 1000，窗口按比例显示。

## 从源码构建与录制

首次构建需要 Rust、Cargo 和 macOS 命令行工具。依赖缓存齐全后可加 `--offline`。在项目根目录运行以下命令。

```sh
cargo build --release --locked
target/release/apsinaut
target/release/apsinaut --offline --replay docs/m12/landing.csv --once
target/release/apsinaut --record runs/my-flight.csv
target/release/apsinaut --replay runs/my-flight.csv --once
```

录制文件必须是新文件。轨迹记录秒数、经纬度、椭球高、航向、俯仰、地固太阳向量、曝光、视场角和晴空开关。角度沿短弧插值，极区在同一局部基底中插值航向，晴空开关在样本时刻切换。M2.3 在天体 ID 和数据版本之后追加回放版本、模拟秒、倍率、暂停位、参考系、日照模式、随机种子与跳转编号。旧 9、12、14 列轨迹保留固定地固日照。回放自动选择天体，并在样本处直接切换。自定义天体需提供相同的 `--bodies` 配置。旧九列和十二列轨迹默认指向地球，九列轨迹使用默认摄影设置。P 覆盖 `runs/capture.png` 和单机位 `runs/capture.csv`，可用 `--replay runs/capture.csv` 复现。Finder 从根目录启动时输出在 `~/Library/Application Support/Apsinaut/runs/`。

`--sphere` 使用理想球，关闭真实地形和云层。`--grid` 开启经纬网。新版录制会标明解析球，复现时还需匹配经纬网和精细包。应用从包内 `Contents/Resources/assets/` 读取 APS4，开发版先查可执行文件同目录的 `assets/`，再查构建时项目目录。`--assets DIR` 可指定独立目录。根目录损坏或缺失时自动回退到内嵌 APS3，也可用 `--aps3` 强制切回旧地形、`detail.tiles` 和旧底图。全球影像目录 `imagery.idx` 和 `imagery.aps4` 与 `earth.aps4` 同目录，缺页时保留父页或底图。M1.5 安装版将可选文件放在 `assets/packs/hawaii/`，开发版兼容原来的平铺目录。`--no-detail` 停用夏威夷、喜马拉雅及 Orbit 包，保留富士山与文昌的 Sentinel-2 影像。`--no-imagery` 关闭所有高清影像，保留精细地形和地面材质。两项可叠加。I 和 M 的状态不写入轨迹，回放时需保持一致。旧轨迹低于当地地面时会自动抬升。

## 验证与打包

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --release --locked
target/release/apsinaut --verify
target/release/apsinaut --verify-switches
target/release/apsinaut --offline --verify-stream --stream-stats
python3 scripts/check_stream.py runs/stream-check
python3 scripts/check_stream.py runs/image-check --imagery
target/release/apsinaut --offline --review atlas
target/release/apsinaut --offline --review views
target/release/apsinaut --offline --review bench
target/release/apsinaut --bench earth
target/release/apsinaut --bench soak
python3 scripts/package.py
scripts/record.sh
```

`--verify` 在当前目录的 `runs/` 写入截图、参数和检查结果。测试基础层请换目录后加 `--no-detail`，以免覆盖同名输出。离屏基准可选 `empty`、`earth` 或 `soak`，前两种各 120 秒，最后一种连续 8 轮。打包脚本需要 Python 3.11+ 和本机 Cargo 缓存，录像脚本需要 Swift 和系统 H.264 编解码器，输出到 `runs/`，重录前请移走旧的同名 MP4。详见[复测说明](docs/M0.6.md)。

[底图](assets/manifest.json) · [瓦片与来源署名](assets/tiles.json) · [材质](assets/materials.json) · [天气](assets/weather.json) · [M0.4](docs/M0.4.md) · [M0.3](docs/M0.3.md) · [M0.2](docs/M0.2.md) · [M0.1](docs/M0.1.md)
