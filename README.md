# timing-analyzer

面向音游制谱的节拍与速度分析工具。输入一份音频，自动输出 **BPM（含变速分段）、变速切点、起始偏移（offset）以及逐拍时间戳**。

工具与库均使用纯 Rust 实现，可在本地直接运行，不依赖 FFmpeg、外部曲库、谱面或神经网络权重。

> **当前能力边界**：恒速曲表现稳定，输出通常可直接作为制谱对轴初稿；复杂变速曲（尤其是密集变拍、稀疏前奏或连续渐快/渐慢）仍需在制谱器中人工核对切点。

## 快速开始

需要安装 Rust stable 与 Cargo（首次构建会自动下载依赖）。在仓库根目录运行：

```bash
# 运行仓库自带的 140 BPM 合成节拍示例（首拍位于 0.137 s）
cargo run --locked --release -- examples/metronome.wav --pretty

# 分析自己的音频，开启自动 BPM 范围选择
cargo run --locked --release -- "path/to/song.mp3" --auto-range --pretty
```

支持常见音频格式：**WAV、MP3、Ogg Vorbis、FLAC、AAC / M4A**。

如果需要全局命令行调用，可以直接安装到本地：

```bash
cargo install --locked --path . --bin timing-analyzer
timing-analyzer "path/to/song.flac" --bpm-min 60 --bpm-max 400 > timing.json
```

### 常用参数

| 参数 | 说明 |
| --- | --- |
| `--auto-range` | 自动在 `60–300`、`60–400`、`35–400` BPM 三档搜索范围中择优（会对同一批起音做三次跟踪，适合未知曲速或极快/极慢曲目） |
| `--bpm-min <BPM>` / `--bpm-max <BPM>` | 手动指定 BPM 搜索范围（默认 `60`–`300`，与 `--auto-range` 互斥） |
| `--trim-leading-silence` | 从首个非零解码采样开始拟合，但输出时间仍按原音频计算；适合核对音频开头补零静音前后的结果一致性 |
| `--pretty` | 以易读的多行格式输出 JSON |
| `--verbose` | 将分析摘要（时长、候选 BPM、分段与自动选档得分）打印到 `stderr`，不影响 `stdout` 的 JSON 输出 |

运行 `timing-analyzer --help` 查看完整参数列表。

## 输出格式

对 `examples/metronome.wav` 运行后的精简输出如下（时间单位均为秒）：

```json
{
  "offset": 0.130577,
  "tempo": [
    { "time": 0.130577, "bpm": 140.0 }
  ],
  "meter": [],
  "confidence": 0.457731,
  "mode": "constant",
  "candidates": [
    { "bpm": 140.0, "phase": 0.130577, "score": 0.895426 }
  ]
}
```

| 字段 | 含义 |
| --- | --- |
| `offset` | 拍网格起始偏移（秒），与第一段 `tempo[0].time` 一致 |
| `tempo` | 分段速度表；每段的 `time` 是该段拍网格的相位锚点，段内相邻拍间隔为 `60 / bpm` 秒 |
| `meter` | 拍号事件列表；当前版本不做拍号识别，始终为空 |
| `confidence` | 综合置信度（`0.0`–`1.0`），结合主候选显著度与起音对齐比例 |
| `mode` | 速度模式：`constant`（恒速）或 `variable`（变速） |
| `candidates` | 全局前若干个候选 BPM 及其相位与得分 |

## 作为 Rust 库使用

库入口提供 `analyze_file`、`analyze_samples`、`analyze_onsets` 以及自动选档接口 `auto_range::analyze_file_auto_range`。它们返回完整的 `Analysis`（包含逐拍时间 `beats`、检测到的起音 `onsets` 和分析窗口），调用 `analysis.timing_map()` 即可导出与 CLI 相同的结构：

```rust
use std::path::Path;
use timing_analyzer::{analyze_file, AnalyzerConfig};

let config = AnalyzerConfig::default();
let analysis = analyze_file(Path::new("examples/metronome.wav"), &config)?;
let timing = analysis.timing_map();

println!("mode={:?}, offset={:.6}s, segments={}", timing.mode, timing.offset, timing.tempo.len());
println!("beats detected: {}", analysis.beats.len());
```

## 实测表现

在 2026-12-03 的 196 首去重实曲评估（开启 `--auto-range`，已清洗 10 首曲目中无音符/零相位偏移的演出性变速与静音淡出伪切点）中，各曲集表现如下：

| 曲集 | 曲目数 | 平均分 / 100 | 恒速整首通过 | 变速整首通过 | 变速切点命中 | 多报切点 | 详细报告 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 主库 | 100 | 84.3 | 59/63 | 1/37 | 405/1153 | 177 | [查看](benchmark/100-song-cleaned-auto.txt) |
| 恒速集 | 30 | 96.1 | 27/30 | — | — | 25 | [查看](benchmark/30-song-sparse-auto.txt) |
| 混合留出集 A | 40 | 80.3 | 19/22 | 2/18 | 17/373 | 72 | [查看](benchmark/holdout-40/cleaned-auto.txt) |
| 混合留出集 B | 26 | 79.3 | 12/16 | 0/10 | 14/289 | 67 | [查看](benchmark/holdout-26/cleaned-auto.txt) |
| **合计** | **196** | — | **117/131** | **3/65** | **436/1815** | **341** | — |

**评分口径说明**：
- **整首通过**：要求 BPM、切点和拍点三项同时达标（BPM 正确时长 ≥ 99%，所有有效切点全部命中且零多报，参考拍与输出拍双向匹配率均 ≥ 95%）。
- **容差与倍速**：BPM 容差为 ±1（允许整数倍等价，例如 90 与 180 视为等价）；切点和拍点时间容差为 ±25 ms，且切点两侧 BPM 均须匹配。

更多指标细节与历史演进见 [实曲基准说明](benchmark/README.md)。

## 工作原理

普通音乐信息检索（MIR）往往只追求「猜出一个大概的 BPM」，但音游制谱真正需要的是**长期不漂移的数学拍网格**：

$$t_n = \text{offset} + \sum \frac{60}{\text{BPM}}$$

本分析器围绕这一约束设计，核心流程分为五个阶段：

1. **音频解码与防抵消混音**  
   解码为单声道（保留 44.1 / 48 kHz 原采样率，其他采样率线性重采样）。若多声道直接相加导致能量比各声道之和低超过 10 dB（或立体声存在局部反相），自动退回能量最高的单个声道，避免反相抵消吃掉鼓点起音。
2. **起音检测（Onset）**  
   基于 STFT 的复数域起音包络提取起音时刻与强度，并在末尾衰减段单独提取弱起音，供后续渐快/渐慢段延伸校验。
3. **全局估速与恒速快路径**  
   使用类似 ArrowVortex 的模周期折叠（modulo folding）找出 Top-K 候选 BPM，并沿参考网格计算**相位残差曲线**——直接测量实际起音相对匀速网格是否发生持续漂移。如果全曲残差贴近一条直线且覆盖充分，说明整首可用单一网格解释，直接由斜率精修精确 BPM 并结束流程。
4. **变速切分与精修**  
   若判定为非恒速，同时结合两种互补信号寻找变速区间：
   - **残差曲线斜率断点**：擅长发现滑窗折叠分辨不出的小幅变速（如 150 → 152 BPM），并给出约 0.1 BPM 级精度；
   - **1 小节滑窗监控**：擅长捕捉相位残差会混叠的大幅跳变。  
   随后按小节线与拍网格二分切分、独立重估各段速度并精修切点；最后还会对比全曲恒速候选，若拆分并没有带来可观的主拍/细分对齐收益，则退回单段以减少误报。
5. **制谱常见场景专项处理**  
   - **半速段识别**：`B` 与 `B/2` 的拍网格拟合得分完全相同，因此单独按奇偶拍能量分布与统计分离度判断真正的半速切换；
   - **规律变速与重复乐句**：对等幅阶梯升/减速、稀疏起音阶梯以及同曲重复出现的变速乐句做专门的网格重建；
   - **正反拍与首尾复核**：对单段曲目结合频谱音色变化与多频带起音复核是否偏移半拍，并检查曲首和曲尾是否存在独立于主速的段落。

更深入的算法细节、参数推导与演进规划见 [设计文档](PLAN.md)。

### 核心默认配置

可在 `AnalyzerConfig` 中调整（完整字段与说明见 [src/config.rs](src/config.rs)）：

| 配置项 | 默认值 | 说明 |
| --- | ---: | --- |
| 搜索范围（`bpm_min`–`bpm_max`） | `60–300` | 固定模式默认搜索区间 |
| 窗长参考拍号（`beats_per_bar`） | `4` 拍 / 小节 | 仅用于换算小节窗长，不代表识别出的拍号 |
| 最短分段长度（`min_segment_beats`） | `4` 拍 | 常规变速分段下限（规律升/减速拟合可恢复更短步进） |
| 恒速判定阈值 | 偏离 ≤ `0.10` 拍，覆盖率 ≥ `0.75` | 相位残差曲线满足该条件时直接走恒速快路径 |
| 有理数吸附（`integer_snap_threshold`） | `±0.005` BPM | 仅在极接近整数 / 半整数 / 四分之一整数时才吸附，不强行取整 |
| 半速段检测（`detect_halftime`） | 开启 | 可关闭以保持单一主速网格与小节编号连续 |

## 测试、基准与实验

```bash
# 单元测试与 CLI 回归测试
cargo test --locked --release

# 合成起音基准（直接测速与变速逻辑，数字表示随机种子数量）
cargo run --locked --release --bin bench -- 4
```

合成基准 `bench` 支持环境变量 `BENCH_SEED=k`（重跑指定种子）、`BENCH_ONLY=<用例名>`（过滤用例）和 `BENCH_DUMP=<子串>`（打印分段详情）。

实曲评估需要自行准备本地音频文件，相关索引、导入脚本与实验报告见：
- [tests/fixtures/README.md](tests/fixtures/README.md) — 4 首实曲回归夹具说明
- [benchmark/README.md](benchmark/README.md) — 196 首实曲基准索引、评分标准与历史报告
- [experiments/README.md](experiments/README.md) — 替代算法与诊断脚本（如局部周期跟踪、音色复现、时域卷积等；日常使用无需运行）

## 许可证

本项目基于 [MIT 许可证](LICENSE) 开源。
