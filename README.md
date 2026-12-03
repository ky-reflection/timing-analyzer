# timing-analyzer

面向音游制谱的节拍分析器。输入一份音频，输出 BPM 图、切点与拍网格的起始偏移。Rust 命令行和库可在本地独立分析，无需曲库、谱面、模型权重或 FFmpeg。

## 快速开始

安装 Rust stable 和 Cargo，在仓库根目录运行。Cargo 首次构建时会下载依赖。

```bash
cargo run --locked --release -- examples/metronome.wav --pretty
cargo run --locked --release -- "path/to/song.mp3" --auto-range --pretty
```

示例是仓库自带的 140 BPM 合成节拍，第一拍位于 0.137 秒。可以换成自己的 WAV、MP3、Ogg Vorbis、FLAC 或 AAC/M4A 文件。

```bash
cargo install --locked --path . --bin timing-analyzer
timing-analyzer "path/to/song.flac" --bpm-min 60 --bpm-max 400 > timing.json
```

- 固定搜索范围默认是 60–300 BPM。用 `--bpm-min` 和 `--bpm-max` 调整，或单独使用 `--auto-range` 比较 60–300、60–400 和 35–400 BPM 三档。自动选档会对同一批起音执行三次 tempo 跟踪。
- `--trim-leading-silence` 从第一个非零解码采样开始拟合。输出时间仍对应原音频，适合核对添加数字静音前后的结果。
- JSON 输出到 stdout。`--verbose` 将各档对齐分数、候选和分段写到 stderr。`--help` 列出完整参数。

## 输出

示例音频的精简输出如下，时间单位为秒。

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

`tempo` 中每段的 `time` 是该段拍网格的锚点，段内拍间隔为 `60 / bpm` 秒。`mode` 可以是 `constant` 或 `variable`。当前版本的 `meter` 为空。Rust 库的 `analyze_file`、`analyze_samples` 和 `analyze_onsets` 返回完整的 `Analysis`，其中 `beats` 提供逐拍时间，`timing_map()` 返回 CLI 使用的结构。

## 实测表现

2026-11-30，196 首实曲的自动选档评估中，恒速曲整首通过 111/125，变速曲通过 3/71。整首通过要求 BPM、切点和拍点同时达标，BPM 评分允许整数倍等价。全库共命中 436/1898 个变速切点，另有 341 个多报。恒速结果适合做制谱初稿，变速切点仍需人工核对。[100 首主库](benchmark/100-song-sparse-auto.txt) · [30 首恒速组](benchmark/30-song-sparse-auto.txt) · [40 首混合组](benchmark/holdout-40/sparse-auto.txt) · [26 首混合组](benchmark/holdout-26/sparse-auto.txt)

## 测试与评估

```bash
cargo test --locked --release
cargo run --locked --release --bin bench -- 4
```

默认测试包含可直接运行的 CLI 示例回归。合成基准 `bench` 将起音序列直接传给 `analyze_onsets`，按段数、BPM、切点和拍点召回评分。命令中的 `4` 是随机种子数量。可用 `BENCH_SEED=k` 重跑单个种子，`BENCH_ONLY=<name>` 过滤用例，`BENCH_DUMP=<substr>` 打印对应分段。

实曲评估需要自行准备音频。仓库提供[实曲测试说明](tests/fixtures/README.md)、[基准索引、参考时间点与历史报告](benchmark/README.md)以及[实验代码与报告](experiments/README.md)。卷积实验从本地训练曲目计算权重，日常分析无需运行实验。

## 设计原则

- 不做「猜一个 BPM」的一般 MIR 流程。
- BPM map 和 meter 分开；V1 不做拍号（窗长按 4/4 换算小节）。
- 底层 scorer 用 onset 的 modulo folding（ArrowVortex）。滑窗 BPM 只监控「哪里在变」；详细 BPM / 切点来自当前段的小节线和左段拍网格。
- 正确答案应形成长期不漂的数学 beat grid：

  `t_n = offset + Σ 60 / BPM`

  这条式子不只是不变量，它本身就是被测量的对象：onset 对参考网格的相位残差 `r(t)` 满足 `B = B_ref − 60 · dr/dt`。折叠几小节只能到 ±2 BPM，残差斜率能到 ~0.1。

## 架构

```text
① Onset Detector
      ↓
② ArrowVortex-style Tempo Scorer     ← V0
      ↓
③ Phase-residual (grid drift) curve  ← 恒定判定 / 精确 BPM / 切点邻域
      ↓
④ Sliding-window BPM monitor         ← hop = 1 小节，只管大跳变
      ↓
⑤ Bar / beat binary split
      ↓
⑥ Isolated-interval folding + grid refine  ← V1
      ↓
⑦ Halftime pass                      ← 拟合分不出的 B vs B/2
      ↓
⑧ Regular BPM step fit               ← 整段起音支持的短步进
      ↓
⑨ Plateau / repeated passage refit   ← 等拍数阶梯和重复乐句的切点
```

恒定曲：残差曲线离最佳直线足够近就跳过 ④–⑥。变速时曲线给出三样东西——每段精确 BPM（当 oracle，修正折叠出来的粗值）、切点交叉时刻、搜索邻域；滑窗负责曲线相位 unwrap 跟不住的大跳变。切点先落在 parent 小节线，再收到左段拍上；两侧 tempo 太近（每拍分离 < 12 ms）时局部搜索没有信号，直接用曲线交叉点。

对已检测出的变速区间，若各平台持续相同拍数，可用平台 BPM 积分恢复中间切点。重建的时间须接回已有切点，并提高区间内的起音对齐分。另一种证据来自同曲重复乐句：两段的起音须能确定唯一时移，且在两次演奏上都更贴合的分段才会用于校正。如果长平台之间可以逐拍跟上起音，还会在同一条拍网格上尝试等幅升降速，允许中途缩短或延长一次每段的拍数。每个中间平台都需要观测支持，末段须在 12 ms 内接回原网格。

起音较稀时，分析器也会复核长恒速段后面的一串短平台。在相邻平台持续相同拍数、BPM 以固定增量变化的假设下，逐段比较实测起音与新旧网格。至少四个连续平台有足够起音，且多数平台能区分相邻两种速度，才重建切点。到曲末时，以最后一个可听起音为证据边界。

输出前会再比较全曲 BPM 候选。对单段结果，另一候选须在主拍、八分和十六分网格上都获得跨窗口的对齐收益。对分段结果，全曲恒速候选须改善主拍对齐，且细分对齐没有显著下降；原分段内若有独立支持该平台的证据，则保留分段。

单段图还会复查前奏和尾奏的拍速。先在曲首或曲尾估计局部 BPM，再比较连续窗口里的起音，看它何时转回主网格。两侧都有起音、两套网格能在同一拍接上时才输出切点。自动范围会将复核后的分段纳入选档。

音频分析得到单段 BPM 图时，会用音色变化复核正拍和反拍。每 32 拍比较一次两个候选拍相，至少两个完整窗口提供证据，且音色变化和 110 Hz 以上至少两个起音频带都支持移动时，才把 offset 和整条拍点网格平移半拍。固定范围和自动范围均默认启用，自动范围在选定结果后复核一次。只输入起音序列的 `analyze_onsets` 沿用起音估计。

多声道解码时，如果全曲声道相加后的能量比各声道能量之和低超过 10 dB，分析器会选用能量最高的原始声道，以保留被反相抵消的起音。对于波形幅度高度一致的立体声，即使只有部分乐段反相，也能从原声道保留这些乐段。生成拍点时，每段起点都是拍相锚点。切点前与新锚点相差不足约 1 ms 的拍点归入新段，只输出一次。

Meter / downbeat 是独立层，放到 V3。

## 默认参数

| 参数 | 默认值 |
| --- | ---: |
| BPM range | 60–300 |
| 假定拍号（仅用于窗长） | 4/4（4 beats / bar） |
| 监控窗 / hop | **1 小节 / 1 小节** |
| 恒定检测窗 / hop | 8 小节 / 2 小节（仅曲线点数不足时回退） |
| Local candidates | 5 |
| onset half-beat weight | 0.5 |
| BPM stability threshold | 0.05 BPM |
| Integer snap | 仅 \|ΔBPM\| ≤ 0.005 才贴 n / n/2 / n/4 |
| Minimum tempo segment | 常规分段为 4 beats（1 小节），规律加速拟合可恢复更短的步进 |
| 残差 bin / 每拍细分 | 0.5 小节 / 4 |
| 恒定判据 | 离最佳直线 ≤ 0.10 拍，且 coverage ≥ 0.75 |
| 曲线 BPM 采信 | 与折叠值相差 ≤ 3 BPM |
| 切点局部搜索失效阈值 | 每拍分离 < 12 ms |
| Halftime 占用率阈值（效应量） | 弱/强奇偶能量比 < 0.55 |
| Halftime 证据阈值（分离度） | 两奇偶每拍能量差 ≥ 4.0 个标准误 |

## 许可证

[MIT](LICENSE)
