# 实验与诊断脚本

本目录存放开发过程中用于探索替代算法和排查疑难曲目的 Python 原型与评测报告。**日常使用 `timing-analyzer` 不需要运行这些脚本。** 所有实验基于[本地实曲基准曲库](../benchmark/README.md#音频复现说明)，各项结果报告保存在 `results/` 中可直接查阅。

## 脚本速览

| 方向 | 脚本 | 结论 / 状态 |
| --- | --- | --- |
| 连续变速与 rubato | [rubato_dp.rs](rubato_dp.rs)、[bench_rubato.py](bench_rubato.py) | 联合跟踪拍点和周期；10 首变速曲拍点 F1 提高，多报切点增加，保留作局部候选实验 |
| 局部周期与跟拍 | `period_tracker.py`、`local_pulse.py`、`artbeat.py` | 连续加减速跟拍明显优于默认流程，但在完整音游曲和离散切点定位上不足，保留作诊断工具 |
| 音色自相似与恒速复核 | `spectral_recurrence.py`、`recheck_stationary.py` | 启发了 Rust 主流程中的全曲主候选复核 |
| 半拍拍相复核 | `recheck_phase.py` | 已集成进 Rust 默认音频分析流程（`src/phase.rs`） |
| 时域卷积拍点原型 | `temporal_conv.py` | 可为稀疏尾段补充候选，但直接解码会引入大量误报，未合入主流程 |
| 连续 / 阶梯变速分析 | `geometric_steps.py`、`ramp_scan.py`、`ramp_resolution.py`、`beat_slope.py` | 用于分析持续变速区间定位、步长分辨率与等比例阶梯假设 |
| 稳健性与谱面错位评测 | `input_variants.py`、`beat_cut_coverage.py`、`note_displacement.py`、`cytoid_note_displacement.py` | 量化音量/静音/重采样敏感度，以及变速段内音符相对位移 |
| 自适应监控窗补丁 | `adaptive_monitor.patch`、`run_adaptive_monitor.sh` | 扩窗有得有失且破坏实曲回归，未合入 |

---

## 连续变速与 rubato 的逐拍 DP

原型直接读取音频，用 V1 的起音检测和全曲 60–400 BPM 折叠估计初始周期。全曲相位残差可由一条直线解释时输出单个恒速段。其余音频进入联合 DP，状态为拍点时刻和上一拍周期。拍点落在 5 ms 时间格上，周期搜索覆盖 20–400 BPM，超过一秒的周期以 25 ms 为步长。每秒更新一次六秒窗的起音加权自相关，用一拍和两拍滞后的证据约束局部周期。主拍与半拍附近的起音参与打分。相邻周期间的代价为 `min(40 × ln(T新/T旧)², 1)`，突跳只付一次封顶代价。

回溯后依次连接拍点，只要直线预测的所有中间拍距离 DP 拍点都在 15 ms 内，就延长同一个恒速段。这个误差上限针对压缩前的跟踪轨迹。输出 JSON 仅含 `tempo`，由评分器从实际交付的图重建拍点。

| 样本 | 方法 | 拍点 F1 | 命中拍 / 参考拍 | 未匹配输出拍 | BPM 正确时长占比 | 命中切点 / 参考切点 | 多报切点 |
|---|---|---:|---:|---:|---:|---:|---:|
| 指定变速 10 首 | V1 自动范围 | 0.768 | 6375/8195 | 2022 | 88.5% | 18/507 | 49 |
| 同上 | 逐拍 DP | 0.808 | 6086/7778 | 1203 | 81.8% | 14/507 | 265 |
| 恒速对照 10 首 | V1 自动范围 | 0.917 | 3380/3687 | 305 | 100.0% | 0/0 | 0 |
| 同上 | 逐拍 DP | 0.734 | 2674/3653 | 955 | 97.7% | 0/0 | 18 |

V1 基线为 `0d2afe9`。两种方法的全曲预测都经 `bench_audio --candidate-dir` 复评。F1 汇总命中、漏拍和未匹配输出拍后计算；BPM 列为各曲正确时长占比的算术平均。评分器在 BPM 成整数倍且误差不超过 1 BPM 的区间折算到共同拍速，因此同一首曲目的参考拍分母可能随输出改变。恒速样本按主库 63 个恒速 ID 排序后含首尾等距取 10 个，推理只接收音频。[20 首逐曲及片段结果](results/rubato-dp.md)

- **真人弹性速度。** `sedap-malam` 拍点 F1 从 0.216 升至 0.831，未匹配输出拍从 277 降至 60。
  `swan-song` 从 0.717 升至 0.852，切点从 1/59 升至 9/59，同时多报从 16 增至 40。变速组有 5 首拍点 F1 提升。
- **连续减速。** 单独复评 `hall` 的 289.787–302.848 秒，两种方法都命中 0/178 个内部切点。该谱面以 1/6 拍为步长写入此段速度变化，评分器从每个参考段起点重建网格，逐拍恒速段无法表达所有这些切点。`skia` 尾奏 157.439–170.800 秒，V1 命中 4/10 拍，DP 命中 3/10 拍，两者 BPM 正确时长均为 0%。
- **恒速碎切。** 10 首中有 7 首走单段分支。其余 3 首 `blaze-your-soul`、`depth-meter`、`le-cirque-de-minuit` 分别多报 8、5、5 个切点。单段分支也会选错拍相，`homura` 和 `shannon` 均为 BPM 全对、拍点零命中。

这批结果支持在 V3 中继续验证**局部拍点候选**，暂不并入 V1，也不直接用作 V3 的全曲速度图。下一步可固定两端有起音支持的 V1 网格，只在中间失配区尝试 DP，分别验收局部拍点 F1 和新引入的切点。尚未检验跨曲库泛化。

从仓库根目录运行，批量脚本仅依赖 Python 标准库，将两种预测和评分器原始输出写入指定目录。

```sh
cargo build --locked --release --bin bench_audio --example rubato_dp
target/release/examples/rubato_dp benchmark/hall/audio.mp3 > /tmp/hall.json
python3 experiments/bench_rubato.py --out-dir /tmp/timing-rubato
cargo test --locked --release --example rubato_dp
```

## 早期 43 首实曲方法对比

以当时 Rust 分析器固定 `60–400 BPM` 的结果为基线，对比自适应监控窗与三种独立原型方法。整曲评测共用 `bench_audio`（BPM 容差 ±1 且整数倍等价，切点与拍点容差 ±25 ms）。时域卷积仅使用 40 首训练、3 首留出测试。

| 方法 | 整首通过 | BPM 通过 | 拍点通过 | 切点命中 | 多报切点 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 当前流程，固定 60–400 BPM | 23/43 | 25/43 | 28/43 | 369/764 | 108 |
| 当前流程，自动范围 | 26/43 | 28/43 | 32/43 | 375/764 | 96 |
| 稀疏时扩大窗口到两小节 | 24/43 | 26/43 | 28/43 | 366/764 | 101 |
| 局部 Fourier / 自相关 + Viterbi + 拍点 DP | 15/43 | 19/43 | 18/43 | 6/764 | 276 |
| 音色复现，局部分段 | 11/43 | 14/43 | 12/43 | 1/764 | 213 |
| 音色复现，全曲单段 | 22/43 | 28/43 | 23/43 | 0/764 | 0 |

切点全通过要求命中所有参考切点且零多报。上表的各实验均为 **0/16** 首变速曲整首通过。[当前固定范围](../benchmark/acceleration-report.txt) · [当前自动范围](../benchmark/acceleration-auto-range-report.txt) · [自适应窗](results/adaptive-monitor.txt) · [局部周期跟踪](results/period-tracker.txt) · [局部复现](results/spectral-recurrence.txt) · [全曲复现](results/spectral-recurrence-global.txt)

- **稀疏窗口**。窗口内不足一小节拍数的起音，或首尾起音的间隔不足半窗时，尝试保持中心不动并扩大到两小节。扩窗后每半窗至少需要两个起音。M1LLI0N PP 的拍点召回从 36.6% 升至 65.7%，HALL 从 78.8% 降至 56.3%。19ZZ 整首通过，同时 σκιά 和 Aleph-0 的两项现有实曲回归均失败。其中 σκιά 的 114.046 s 切点晚了 294 ms。FMP 的自适应分窗以起音或拍点作为分界，本实验测的是根据起音覆盖率扩大长度的简单规则。[Müller 的 Adaptive Windowing](https://audiolabs-erlangen.de/resources/MIR/FMP/C6/C6S3_AdaptiveWindowing.html)
- **局部周期跟踪**。从四频带谱通量的 4 秒和 10 秒窗估计周期，以 Viterbi 选 BPM 序列，以拍点 DP 估计相位。Aragami 拍点召回从 0.6% 升至 96.6%，主段解为 392 BPM，允许整数倍后仍有 53 个输出拍未匹配。FREEDOM DiVE↓ 的 BPM 正确，533 个输出拍全部偏约 135 ms。当前切点固定落在相隔 250 ms 的时间格，764 个参考切点中只有 152 个靠近某个候选位置至 ±25 ms 内。需要连续时间的落点拟合才能达到制谱精度。[Peeters 的时变速度估计](https://link.springer.com/article/10.1155/2007/67215) · [Ellis 的拍点动态规划](https://doi.org/10.1080/09298210701653344)
- **音色复现**。相似频谱起音之间的时间差为周期投票。全曲单段在 27 首恒速曲上 BPM 全部通过，整首通过 22 首。Marenol 的全曲结果为约 70 BPM，与参考 140 BPM 等价，公共网格 169/169 命中。现行自动范围在此曲的 BPM 正确时长占比为 79.5%，多报 7 个切点。[Antonopoulos 等人的自相似研究](https://cgi.di.uoa.gr/~jantonop/tempo.htm)

整库运行的观测量级为 Rust 固定范围约 69 秒、扩窗约 70 秒，局部周期跟踪约 38 秒，相似起音复现约 13 秒（局部）或 10 秒（单段）。Rust 数字包含评分，Python 数字包含解码、推理和写出预测。外部预测的独立评分耗时另计。[周期跟踪逐曲耗时](results/period-tracker-runtime.txt)

## 时域卷积留出实测

输入为 100 Hz、16 路频带通量和能量特征。卷积覆盖中心前后各 640 ms，训练目标为近拍帧。整曲解码只输入模型激活。下表在三个预先选定的失败区间内，一对一匹配谱面四分音符，不做倍频折算。括号内为多报数。现行自动范围的原始网格按同一规则计算。[Davies 与 Böck 的时域卷积论文](https://www.eurasip.org/Proceedings/Eusipco/eusipco2019/Proceedings/papers/1570533824.pdf)

| 留出区间 | Rust 原始起音 | 固定多频带通量 | Rust 自动范围基线 | 卷积峰 | 卷积 + 全曲 DP |
| --- | ---: | ---: | ---: | ---: | ---: |
| σκιά 157.439–170.800 s | 2/10（+2） | 5/10（+3） | 4/10（+39） | 8/10（+8） | 3/10（+9） |
| Aleph-0 41.476–47.116 s | 8/24（+36） | 4/24（+18） | 4/24（+21） | 2/24（+9） | 2/24（+11） |
| BPM = BPM + 1 134.196–137.834 s | 0/18（+0） | 0/18（+0） | 11/18（+7） | 0/18（+0） | 2/18（+3） |

在 `σκιά` 尾段，卷积对谱面拍点和两拍中点的平均 logit 分别为 0.371 和 −0.740；`BPM = BPM + 1` 尾段两者分别为 −1.492 和 −1.427。模型能为前者补充起音候选，但对后者的拍相区分仍弱。将全曲 DP 的相邻拍间隔直接转成 BPM 会把时间量化与拍点抖动放大为大量碎切点，最终仅命中 **5/371** 并多报 **493** 个；作为对照，Rust 自动范围基线在相同三首上命中 **355/371**、多报 **5** 个。[片段原始结果](results/temporal-conv-excerpts.json) · [时域卷积整曲报告](results/temporal-conv.txt)

单线程 NumPy 在热特征缓存下训练约 0.45 秒，每首留出曲的激活计算与全曲解码约 0.30–0.45 秒。冷缓存运行约 35 秒，包含 43 首特征提取、训练、三首解码及 Rust 自动范围对照。

## 集成判断

优先试验独立候选加现有精拟合。全曲音色复现可给恒速判定多一个候选，局部周期跟踪可给变速区间多一个 BPM 和相位假设。候选需要在相邻且起音充足的区间通过网格验证，再交给现有流程估切点。卷积适合补充低召回区域的拍点权重。验收时跟踪原有 43 首的回归，并用新增整曲留出测量跨曲泛化。

## 复现

从项目根目录运行。Python 实验只依赖 NumPy。音频经共用的 Rust 解码器读取。输出和中间特征可放在临时目录。以下命令使用现有曲库，历史 43 首成绩对应 `--cohort original`。卷积复现固定使用原 43 首中的同一批 40 首训练和三首留出。

```bash
cargo build --release --locked --bins --example experiment_pcm
decoder=target/release/examples/experiment_pcm
export VECLIB_MAXIMUM_THREADS=1 OPENBLAS_NUM_THREADS=1

python3 experiments/period_tracker.py --decoder "$decoder" --out-dir /tmp/tempo-period
target/release/bench_audio --candidate-dir /tmp/tempo-period

python3 experiments/spectral_recurrence.py --decoder "$decoder" --out-dir /tmp/tempo-recurrence
python3 experiments/spectral_recurrence.py --decoder "$decoder" --out-dir /tmp/tempo-recurrence-global --global-only
target/release/bench_audio --candidate-dir /tmp/tempo-recurrence
target/release/bench_audio --candidate-dir /tmp/tempo-recurrence-global

python3 experiments/temporal_conv.py --decoder "$decoder" --cache /tmp/tempo-conv-cache \
  --result /tmp/tempo-conv-excerpts.json --candidate-dir /tmp/tempo-conv
target/release/bench_audio --candidate-dir /tmp/tempo-conv aleph0 skia bpm-plus-one

sh experiments/run_adaptive_monitor.sh
```

`--candidate-dir` 需要为每个用例提供 `<case-id>.json`。其中 `tempo` 为按时间严格递增的秒和 BPM，例如 `{"tempo":[{"time":0.125,"bpm":180}]}`。可选 `beats` 是递增的秒数列表，省去该项时评分器从 BPM 和起始相位生成拍点。使用新音频或更换卷积前端时换一个缓存目录。报告使用 NumPy 2.5.2。

## 100 首恒速候选复核

用全曲音色复现为已有分段输出提供一个恒速候选。复核只读取音频起音，比较候选与原网格的对齐。主拍要有显著收益，细分网格如果显著变差就否决。两段连续五秒窗口如果都位于一段不同 BPM 的原平台内，且均支持原网格，也保留分段。第一轮要求主拍与细分都显著变好，100 首均保留原网格。修订后，只有 Marenol 采用候选，53.8 → 100.0 分，消除 7 个多报切点。其余 99 首的评估行一致，属于扩容组的 57 首均保留原输出。[原自动范围](../benchmark/100-song-auto.txt) · [复核报告](../benchmark/100-song-stationary-recheck.txt)

该复核作为 Python 实验运行。切点仍集中在前一轮的规律升速用例，新增 24 首变速曲只命中 12/448。全曲复现单独用于 100 首的平均分为 74.9，变速组为 42.4。

```bash
cargo build --release --locked --bins --example experiment_pcm
decoder=target/release/examples/experiment_pcm
target/release/bench_audio --auto-range --jobs 4 --write-predictions /tmp/tempo-auto
python3 experiments/spectral_recurrence.py --decoder "$decoder" --out-dir /tmp/tempo-steady --global-only
python3 experiments/recheck_stationary.py --decoder "$decoder" --baseline /tmp/tempo-auto \
  --challenger /tmp/tempo-steady --out-dir /tmp/tempo-rechecked
target/release/bench_audio --candidate-dir /tmp/tempo-rechecked --jobs 4
```

## 半拍拍相复核

对分析器输出为一段的曲目比较原拍相和偏移半拍后的拍相。比较每个候选拍点两侧 30–160 ms 的频谱形状，并在 32 拍窗内用分频带起音复核。频谱形状变化和 110 Hz 以上至少两个频带都需要在多数有信号的窗口支持偏移。复核保留原 BPM 和变速结构。[频带重音研究](https://cris.tuni.fi/ws/portalfiles/portal/2308383/eronen.pdf)

| 样本 | 基线平均分 | 复核平均分 | 基线整首通过 | 复核整首通过 |
| --- | ---: | ---: | ---: | ---: |
| 100 首主库 | 80.6 | 81.9 | 52/100 | 55/100 |
| 库外 30 首恒速曲 | 92.5 | 93.6 | 24/30 | 25/30 |

单用频谱形状变化会误翻 Step to Sky 和 wildred 的拍相。加入分频带复核后，The New Han River Anthem、Pixel Planet 和 G ELV 2 整首过关，Aragami 的拍点召回由 0.6% 到 91.5%。实际仍需处理 Aragami 的变速切点。Blaze Your Soul 的候选拍相只有一个高于 110 Hz 的频带通过复核，因此保持原输出。

库外曲目来自现有未入库的同包音频和谱面，按恒定 BPM、去重及参考时移一致性筛选。固定复核规则后执行，唯一改动是 PUPA，拍点由 0/414 到 414/414。两批合计改动 5 首，另 125 首的评分行一致。[主库复核报告](results/phase-recheck-100.txt) · [库外复核和谱包来源](results/phase-recheck-holdout.txt)

Rust 音频分析入口已集成此规则。当前版本可直接运行 `bench_audio --auto-range` 核对实现结果。以下 Python 对照命令需要使用集成前保存的预测作为 `--baseline`。

```bash
cargo build --release --locked --bins --example experiment_pcm
# /tmp/tempo-phase-base 保存集成前由 bench_audio --write-predictions 导出的结果
python3 experiments/recheck_phase.py --decoder target/release/examples/experiment_pcm \
  --baseline /tmp/tempo-phase-base --out-dir /tmp/tempo-phase-rechecked
target/release/bench_audio --candidate-dir /tmp/tempo-phase-rechecked --jobs 4
```


## 变速切点的后续对照

在 100 首主库上用同一份参考谱和 ±25 ms 容差对照了以下方法。

| 对照 | 实曲结果 |
| --- | --- |
| 在起音稀疏的开头按 4 秒窗口降低门限，把弱起音并入跟踪 | 在已启用半拍复核的版本上，Hole Dwelling 拍点召回由 91.4% 到 97.6%，全库均分从 81.9 降到 81.4，切点命中从 394 降到 388，多报从 200 增至 231。 |
| 用局部四频带周期估计提出单段图的开头拍速，再从右侧网格选切点 | Hole Dwelling 命中 581/584 拍，估计切点为 26.283 秒，谱面为 28.148 秒。Barbecue 的 BPM 正确时长也有改善，但 alive 出现误报。全库切点命中仍为 394，多报从 193 增至 197。 |
| 对单段图的细分拍相残差拟合缓慢、单向的斜率变化 | L-Uxor 的 BPM 正确时长由 88.8% 到 100%，拍点召回由 30.7% 到 55.6%；给出的 4 个切点均未命中 5 个参考切点。 |
| 用交错时间窗独立估计全曲 BPM 与相位的微调量 | 要求两组估计的首尾校正相差不超过 12 ms，并用主拍和细分拍复核。全库平均分、通过数和切点指标相同。 |

加入等拍数阶梯和重复乐句复核前，Rust 自动范围的 818 个漏检中，807 个在参考切点前后四拍内没有两侧 BPM 同时匹配的候选。其余 11 个有匹配速度的候选，其中只有 4 个距离参考点在 250 ms 内。原始计数来自该版 `bench_audio --auto-range --group variable --details` 的 `MISS` 行。[该轮 100 首报告](../benchmark/100-song-grid-recheck-auto.txt)

## 等比例变速候选

从两个已测长平台的 BPM 和起始时刻推算中间的等比例升降速。每个平台占相同拍数，候选必须在取整后仍能于 25 ms 内接回末端拍网格。首末两个中间平台还须与粗分段 BPM 相合。脚本读取当前预测和音频起音，目录索引只用于定位文件。

在当前 Rust 自动范围输出上，实验只改动 M1LLI0N PP。174.15–184.34 秒的减速区间恢复为 215、198、182、167、154、141、130 BPM，随后进入 125 BPM。该曲切点由 5/26 到 13/26，全库命中由 405 到 413，多报由 182 到 179；40 首混合留出曲目均保留原预测。该段首两个平台合计只有一个常规起音，单独按主拍与按八分音符给出的网格评分方向相反。目前此模型保留为 Python 实验。[100 首实验报告](results/geometric-steps-100.txt)

```sh
cargo build --release --offline --locked --bins --example experiment_pcm
target/release/bench_audio --auto-range --jobs 4 --write-predictions /tmp/grid-base
python3 experiments/geometric_steps.py --baseline /tmp/grid-base --out-dir /tmp/grid-geometric
target/release/bench_audio --candidate-dir /tmp/grid-geometric --jobs 4
```

## 连续减速的步长分辨率

Hall 在约 289.8 秒开始持续减速。以 6 秒滑窗比较恒速网格与局部加减速网格，292.5 秒处估得 188 BPM、每秒下降 19 BPM，297 秒处估得其倍速 240 BPM、每秒下降 24 BPM。两者对应每拍约下降 6 BPM。把进入减速前的 246 BPM 作为起点，在相同的连续拍位置上比较不同的阶梯写法。每种写法独立搜索起点和拍相，评分仅使用音频起音。

| 每次变速间隔 | 每次下降 | 最佳起点（秒） | 起音对齐分 |
| ---: | ---: | ---: | ---: |
| 1/6 拍 | 1 BPM | 289.792 | 0.38181 |
| 1/3 拍 | 2 BPM | 289.812 | 0.38235 |
| 1/2 拍 | 3 BPM | 289.832 | 0.38235 |
| 1 拍 | 6 BPM | 289.892 | 0.37760 |
| 2 拍 | 12 BPM | 290.014 | 0.34868 |

谱面选用每 1/6 拍下降 1 BPM，首个切点为 289.787 秒。前三种写法的计时轨迹很接近，起音评分最高的两种都对应不同的谱面切点。实验脚本接受人工指定的区间、起始速度和平均下降量，用于检验一段音频能区分哪些步长。

```bash
cargo build --release --locked --example experiment_pcm
python3 experiments/ramp_resolution.py benchmark/hall/audio.mp3 --window 285 302 \
  --start-range 289.35 290.65 --bpm 246 --change-per-beat=-6
```

## 从整曲起音定位持续变速

`ramp_scan.py` 以 6 秒为窗，每 3 秒比较恒速网格与不同速率的升降速网格。连续三个窗口都改善起音对齐，且速度和斜率相连时，输出首末窗口的中心。这里只能定位变速的大致区间。196 首音频中有 8 段通过，包含 Hall 的 291–300 秒、ATHAZA 的 147–156 秒，以及 Tool-Assisted Speedcore (TQBF Frame Advance RMX) 的 3–27 秒。完整离散切点仍需逐段复核。

```sh
cargo build --release --locked --example experiment_pcm
python3 experiments/ramp_scan.py benchmark/hall/audio.mp3
```

ATHAZA 的尾奏中，一条从 280 BPM 开始、每 8 拍下降 10 BPM 的网格得到连续七个短平台的起音支持。默认分析器现在用已有的粗分段限定搜索区间，逐段比较起音证据，直接输出切点。对 Tool-Assisted Speedcore 则试过从实测拍间距拟合不等步长的整数 BPM。交替留出四分之一的起音，比较两种拍速层级与四种分段代价。八组参数均未在四组留出数据上同时满足接回后段网格、提高起音对齐这两个条件，该方法保留在诊断阶段。

另将 30–600 BPM 作为自动选档的第四个候选。旧有三档在 26 首组的基线为 76.9 分，命中 7/297 个切点，多报 71 个。增加第四档后为 76.0 分，命中 4 个，多报 82 个。40 首组均分从 78.5 降至 77.9，多报也从 72 增至 88。当前自动模式沿用原有三档。

## 同一首音频变换后的稳定性

`input_variants.py` 从一份音频生成四个单声道 PCM16 版本，分别用于格式对照、音量减半、曲首增加 350 ms 静音，以及在 44.1 kHz 和 48 kHz 之间线性重采样。加静音时，参考切点、显式拍点和评分终点同步平移。每个版本走常规的音频解码与自动选档入口。

| 版本 | ATHAZA 切点命中 / 18 | Alain 多报切点 |
| --- | ---: | ---: |
| 数据集原音频 | 8 | 0 |
| PCM16 对照 | 8 | 0 |
| 音量减半 | 7 | 6 |
| 加前导静音 | 2 | 4 |
| 重采样 | 1 | 5 |

两首曲子是该阶段在原音频上取得改善的典型用例，用于直观展示输入变换可能引入的偏差（样本量不足以估计全库发生率）。若将所有版本强制统一到 44.1 kHz、归一化峰值并对齐首个有效采样，ATHAZA 原音频的拍点命中率反而降至 58.1%，Alain 原音频重新出现 3 个多报切点。

```sh
cargo build --release --offline --locked --bins --example experiment_pcm
python3 experiments/input_variants.py --catalog benchmark/holdout-26/cases.json \
  --out-dir /tmp/athaza-variants fa-1978
target/release/bench_audio --auto-range --catalog /tmp/athaza-variants/cases.json
```

另在全部 196 首上试验第二套起音。两次 FFT 的起始位置相差 256 个采样，扣除位移后各自估计完整拍速图。只有新图在两套起音的主拍、八分和十六分网格上都提高窗口对齐分，才替换旧图。100 首主库命中由 405 增至 407，多报由 177 增至 187。40 首混合集的命中数持平，多报由 72 增至 94，整首通过减少 1 首。30 首恒速集整首通过从 27 降至 25。26 首混合集多命中 1 个切点，同时多报增加 8 个。

继续限制为仅复核已有变速且段数不增加的图，196 首原音频的逐曲评分只剩 Sound Chimera 有变化，命中从 0/8 到 2/8。它的 PCM16 对照、半音量、加静音及重采样版本再比较两种分析器，四个版本的逐曲评分均相同。默认分析继续使用一次起音提取。

## 前导静音复现与变速文献

ATHAZA 的 44.1 kHz PCM16 对照与前置 350 ms 的 WAV，去掉新增的 15,435 个零采样后，音乐数据逐字节相同；谱面切点同步平移。现有起音窗长 2,048 个采样、步长 512，15,435 除以 512 余 75。按文件起点分帧时，全曲实测起音数由 1,139 变为 1,157，原曲时间 145 秒以后的起音数由 40 变为 38。自动选档分别选了 35–400 和 60–300 BPM。即便两版都固定在 35–400 BPM，切点命中仍从 8/18 变为 0/18。尾奏 145.88 秒附近，对照版输出 270、260、250、240、230、220、210 BPM，静音版从约 135 BPM 起，后半段丢失了这条减速轨迹。

使用 `--trim-leading-silence` 后，两版使用相同的非零起始采样和同一段音乐拟合。自动范围均命中 9/18 个切点，多报 4 个；固定 60–300 BPM 得到相同指标。命令导出的时间对应各自的原始文件。

为判断是否适合作为默认行为，另在 196 首原音频上打开同一个裁剪开关。整首通过由 114 降至 107，切点命中由 436/1898 降至 248/1898，多报由 341 增至 368。其中 Aleph-0 单曲从 152/153 降至 1/153。裁剪解决了相同 PCM 的前导零平移一致性；底层算法对起始位置和微小起音差异的敏感性仍然存在。因此裁剪通过显式选项启用。

| 研究 | 可在本项目验证的问题 |
| --- | --- |
| Grosche、Müller、Kurth，ICASSP 2010。把相差 2 的整数次幂的脉冲速度折叠到同一条局部速度表示上。[Cyclic Tempogram](https://www.audiolabs-erlangen.de/content/resources/MIR/tempogramtoolbox/2010_GroscheMuellerKurth_TempogramCyclic_ICASSP.pdf) | 针对 270/135 BPM 歧义，比较折叠前后识别减速区间的连续性；再用两侧稳定段的拍相、段间拍数和绝对 BPM 检查阶梯切点。折叠后的轨迹本身无法决定谱面用哪一倍速。 |
| Chiu 等，2023。PLPDP 用局部脉冲周期和拍点证据共同约束动态规划。在两套表现性钢琴数据上，召回提高而精度降低。[PLPDP 论文](https://arxiv.org/abs/2308.10355) | 把局部周期用于补充粗分段候选。冻结起音检测与切点评分，分别统计新增真切点和新增误报，检验钢琴数据上的收益能否迁移到音游。 |
| Foscarin、Schlüter、Widmer，ISMIR 2024。Beat This! 给出可运行的节拍和小节首拍模型，作者同时报告了连续性指标上的不足。[论文](https://arxiv.org/abs/2407.21658) · [官方实现](https://github.com/CPJKU/beat_this) | 用模型输出作独立的拍点基线。先比较原始拍点与谱面在 ±25 ms 内的命中，再评估从拍点拟合 BPM 段的误差，将节拍提取与切点重建分开。 |
| Böck、Widmer，DAFx 2013。SuperFlux 通过频率方向的最大值滤波抑制颤音产生的假起音。[论文与摘要](https://www.dafx.de/paper-archive/details.php?id=0oee-99Z88WL7pSo749gcA) · [参考实现](https://github.com/CPJKU/SuperFlux) | 在有人声、弦乐持续音的片段上，用相同后端比较当前复数域起音与 SuperFlux。ATHAZA 的平移实验本身没有证明颤音是原因。 |

### 独立短片段基线

使用 Rico Rosenbusch（FAU，2024，CC BY 4.0）的 ARTBeaT 原始 WAV 和包内 `Annotations/gt_csv` 标注，默认自动选档逐首运行。每首在首末标注拍前后各 25 ms 的区间内统计输出，按 ±25 ms 一对一匹配，保留谱面实际拍速层级。下表中的 F1 为项目此次实测。25 段逐曲 F1 的算术平均为 0.621。[数据与许可](https://audiolabs-erlangen.de/resources/MIR/2024-ARTBeaT) · [全部 25 段结果](results/artbeat-auto.txt)

| 片段 | 命中 / 标注拍 | 输出拍 | F1 |
| --- | ---: | ---: | ---: |
| 19，80 → 200 连续加速 | 23/40 | 33 | 0.630 |
| 20，200 → 80 连续减速 | 25/40 | 49 | 0.562 |
| 23，节奏错觉（102 BPM） | 0/33 | 46 | 0.000 |
| 24，切分（文件名 94，标注间距对应 115 BPM） | 0/42 | 82 | 0.000 |

第 23 段前半输出约 204 BPM、后半约 102 BPM，拍点仍全部超出容差。第 24 段输出整段约 230 BPM。后续可以分别检查拍相选择与基本拍速选择。复现只需下载数据页的 ZIP，在仓库根目录运行以下命令。

```sh
cargo build --release --locked --bin timing-analyzer
python3 experiments/artbeat.py /path/to/ARTBeaT_Dataset.zip
```

### 局部周期跟拍实验

[`local_pulse.py`](local_pulse.py) 只读取音频。从四个频带提取起音，在 6 秒窗内每隔 0.25 秒计算一次傅里叶系数。合并 BPM 之比为 2、4 或 8 的候选的周期证据，同时保留每个候选自身的强度。沿速度轨迹取傅里叶相位合成局部脉冲，再用动态规划按局部拍间距和起音强度选拍。脚本输出以原始音频起点为零的拍点秒数。实验借鉴 Cyclic Tempogram 和 PLPDP，使用本项目的频带特征及权重。[Cyclic Tempogram 原文](https://www.audiolabs-erlangen.de/content/resources/MIR/tempogramtoolbox/2010_GroscheMuellerKurth_TempogramCyclic_ICASSP.pdf) · [PLPDP 原文](https://arxiv.org/abs/2308.10355)

两套数据使用相同的 ±25 ms 一对一匹配，在原标注的拍速层级计算每首 F1，再对各首等权平均。ARTBeaT 取首末标注拍前后各 25 ms；26 首实曲取首个谱面定时点（最早为 0）到 `comparison_end`。实曲比较默认分析器导出的拍点和实验输出。此项评分与 `bench_audio` 允许整数倍速等价的综合分单独报告。

| 测试集及用法 | 默认拍点 F1 | 实验拍点 F1 | 提高 / 持平 / 降低 |
| --- | ---: | ---: | ---: |
| [ARTBeaT 25 个片段](results/artbeat-local-pulse.txt)，全段跟拍 | 0.621 | 0.671 | 14 / 2 / 9 |
| [26 首完整音游曲](results/local-pulse-holdout-26.txt)，全曲跟拍 | 0.828 | 0.549 | 3 / 0 / 23 |
| [同 26 首，仅替换持续变速区间](results/local-pulse-holdout-26-ramps.txt) | 0.828 | 0.828 | 0 / 25 / 1 |

ARTBeaT 的连续加速与减速片段分别由 23/40、25/40 提高到 40/40、38/40。第 23 段仍为 0/33，新预测的拍间距中位数对应 101.9 BPM，与标注 102.0 BPM 接近。每个标注拍到最近输出拍的距离中位数为 151 ms，约四分之一拍。第 24 段包内标注的 41 个间距均约为 0.521739 秒，对应 115 BPM。默认分析器给出约 230 BPM，实验输出的拍间距中位数对应 227 BPM，仅命中 6/42。这两段分别暴露了拍相与倍速判定的问题。

ATHAZA 的 PCM16 对照与前置 350 ms 版本另按原曲时间 [145, 159) 秒评分，静音版将区间与标注一同平移。57 个参考拍中，默认结果从命中 57 拍降到 26 拍，输出数从 57 变为 43。局部跟拍在两个版本中都输出 56 拍、命中 53 拍。对 26 首原始音频，仅在已有 `ramp_scan.py` 检出的首末窗口中心之间替换拍点，ATHAZA 在 147–156 秒替换后全曲命中数持平，fa-2458 在 3–27 秒替换后少命中 4 拍。现有实曲结果支持把该方法保留为拍点诊断工具。它不产生 BPM 切点。

复现需要 NumPy、项目的 release 工具和已解压的官方 WAV。目录参数可以换成自己的临时路径。

```sh
cargo build --release --locked --bins --example experiment_pcm
python3 experiments/local_pulse.py --out-dir /tmp/pulse-artbeat ARTBeaT_Dataset/Audio/*.wav
python3 experiments/artbeat.py ARTBeaT_Dataset.zip --beats-dir /tmp/pulse-artbeat

target/release/bench_audio --auto-range --catalog benchmark/holdout-26/cases.json \
  --write-predictions /tmp/pulse-base26
python3 experiments/local_pulse.py --out-dir /tmp/pulse-26 benchmark/holdout-26/*/audio.*
python3 experiments/compare_chart_beats.py benchmark/holdout-26/cases.json \
  /tmp/pulse-base26 /tmp/pulse-26
python3 experiments/compare_chart_beats.py benchmark/holdout-26/cases.json \
  /tmp/pulse-base26 /tmp/pulse-26 --ramp-decoder target/release/examples/experiment_pcm
```

### 拍点能恢复多少个变速切点

在 26 首组上用同一个拟合器处理三种拍点。给第 k 拍的时间记作 t(k)，恒速段的斜率是每拍秒数，等于 60/BPM。[`beat_slope.py`](beat_slope.py) 用动态规划最小化整曲拍点时间残差的平方和，每增加一段付出 `(scale_ms / 1000)² × log(拍数)` 的代价。每段两个端点固定在输入拍点上。CPOP 原算法还允许调整端点高度，并可独立指定候选拐点网格。下表是本项目简化模型的实测。[CPOP 论文及作者实现](https://www.jstatsoft.org/article/view/v109i07)

| 拟合器输入 | 25 ms 惩罚尺度，命中 / 多报 | 1 ms 惩罚尺度，命中 / 多报 |
| --- | ---: | ---: |
| 谱面参考拍点，由参考速度图展开，仅作诊断 | 43 / 87 | 249 / 113 |
| 默认分析器导出拍点 | 10 / 72 | 11 / 82 |
| 音频局部周期跟拍 | 1 / 1027 | 0 / 12126 |

两列都用项目原有切点评分。共有 297 个参考切点，容差始终为 ±25 ms，还要求两侧 BPM 匹配。现有默认分析器直接输出速度图时为 14 个命中、67 个多报。默认拍点来自它已经选定的速度图。把这些拍点重新拟合，缺乏独立的音频证据。1 ms 尺度在精确参考拍点上的优势也没有迁移到带抖动的拍点。ATHAZA 原始 MP3 的参考拍点在此尺度下恢复 17/18 个切点，多报 3 个；输入默认拍点则为 8/18，多报 5 个。

[`beat_cut_coverage.py`](beat_cut_coverage.py) 单独核对时间。297 个切点中，201 个距默认拍点不超过 25 ms，把相邻拍点的中点也列为候选后覆盖 234 个。默认分析器最终给出 81 个切点，23 个时间正确，其中 14 个也通过两侧 BPM 检查。候选覆盖只表示位置可达。

后续可尝试用 Redline 的变速概率给候选位置打分，再用原始起音拟合两侧 BPM（该实现区分了声学变化与谱师实际写定时点的位置；若引入预训练模型需核对曲目与训练集是否重合，并按本项目 ±25 ms 与两侧 BPM 约束重评）。另一项独立对照是 Mapperatorinator 的 Super Timing，可聚合多次推理并单独导出 timing。两者目前仅完成了实现调研，尚未集成评测。[Redline](https://github.com/Tiger14n/Redline) · [Mapperatorinator](https://github.com/OliBomby/Mapperatorinator#super-timing-generator)

以下命令复用上节导出的 `/tmp/pulse-base26` 和 `/tmp/pulse-26`。将 `--scale-ms` 改为 25 可复现另一列。

```sh
python3 experiments/beat_cut_coverage.py benchmark/holdout-26/cases.json \
  /tmp/pulse-base26 /tmp/pulse-26 --map-dir /tmp/pulse-base26
python3 experiments/beat_slope.py --scale-ms 1 --out-dir /tmp/slope-reference \
  --reference-catalog benchmark/holdout-26/cases.json
python3 experiments/beat_slope.py --scale-ms 1 --out-dir /tmp/slope-rust /tmp/pulse-base26/*.json
python3 experiments/beat_slope.py --scale-ms 1 --out-dir /tmp/slope-pulse /tmp/pulse-26/*.json
for prediction in /tmp/slope-reference /tmp/slope-rust /tmp/slope-pulse; do
  target/release/bench_audio --catalog benchmark/holdout-26/cases.json --candidate-dir "$prediction"
done
```

### 变速段内的音符错位与段末漂移

以默认自动选档重新分析三个曲集的全部 71 首变速曲。对参考图上的每次 BPM 变化向两侧各取 4 拍，包含倍速、半速切换，合并相交窗口，得到 317 段。这里用段内相对拍数定义同一个谱面位置。设参考和预测的累计四分音符拍数分别为 R(t)、P(t)，变速窗口左端为 L。给定参考音符时间 t，预测落点为 P⁻¹(P(L) + R(t) − R(L))。二者相减即毫秒误差。每段只对齐入口一次；段末使用同一公式。这样能衡量插入已有谱面后内部如何变形。全局 offset、输出相位锚点及重新选择最近格子的效果不计入这项相对时间指标。若对应拍号越过音频末尾，按最后 BPM 外推以测量缺少的拍长。[评测实现](note_displacement.py) · [逐曲实测](results/note-displacement.txt)

大部分参考是只有 timing 的制谱模板。全曲组统一在参考累计拍数轴上每 1/4 拍（十六分音符）取一个位置，严格排除窗口端点，每个位置等权。22,708 个位置中，38.5% 在 ±25 ms 内，各曲命中率等权平均为 31.8%。只取连续变速的首末切点之间，12,675 个位置中有 37.2% 达标。若用参考入口 BPM 帮助选一次倍速层级（整段取固定的 2 的整数次幂换算），22,708 个位置的达标率为 51.9%。另按输出图各段实际相位锚点生成十六分格线，把每个参考位置独立吸附到最近格线，75.5% 距离不超过 25 ms；这种吸附允许换格和复用同一格。

固定原始拍数，79/317 段末端在 ±25 ms 内；这些段的 5,818 个内部格点中 97.7% 达标，绝对误差中位数 1.2 ms、P95 为 18.6 ms。若直接给分析结果提供两端标注，按段首末拍数比例缩放整段，所有窗口的达标率为 45.5%。窗口半径改为 2 拍和 8 拍时，单端对齐的全体达标率分别为 43.3% 和 29.9%，实际接回的子集分别为 96.5% 和 97.4%。全曲只对齐一次起点、沿用原始拍数至评分终点时，6/71 首的终点误差不超过 25 ms。这个终点是同一拍数在预测图中的时间，音频文件时长本身固定。

实际谱面按每个可玩音符的起点计数，和弦各键分别计，长音只计头，BMS 排除背景音轨。Cytoid 使用原谱 tick 和 tempo_list 积分。对同包、同谱的可玩音符实测如下；“严格内部”取同一合并窗口内首个到末个参考变速点的开区间，入口仍与全组实验相同。

| 实际谱面 | 窗口内音符数 | ±25 ms | 严格内部 |
| --- | ---: | ---: | --- |
| BPM = BPM + 1，Lv.9 原谱 | 1,383 | 100% | 1,374 个音符全数通过，绝对误差中位数 0.9 ms，P95 为 1.3 ms |
| alive | 23 | 100% | 75.231–76.154 秒内部没有音符头，两端有音符；原切点评分 0/16 |
| RIGHT NOWWW，另测本地 Cytoid 谱包，不在 71 首中 | 406 | 31.8% | 217 个音符仅 3.7% 通过。该谱含 3 处零时长跳拍，分别评测可逆区间，跳拍上的 6 个音符不计入 |

ATHAZA 的原始 MP3 在 145.020–158.830 秒段末误差为 +0.2 ms，224 个格点全部在 ±25 ms 内；71.939–76.448 秒段末误差为 +536.4 ms，80 个格点仅 1.2% 达标。另在 PCM16 和前置 350 ms 版本上按原曲 [145, 159) 秒评 227 个格点，默认模式分别有 100% 和 7.5% 达标；启用静音裁剪后两版均为 100%，P95 均为 1.5 ms。

```sh
cargo build --release --locked --bins
target/release/bench_audio --auto-range --group variable --catalog benchmark/cases.json --write-predictions /tmp/note-main
target/release/bench_audio --auto-range --group variable --catalog benchmark/holdout-40/cases.json --write-predictions /tmp/note-40
target/release/bench_audio --auto-range --group variable --catalog benchmark/holdout-26/cases.json --write-predictions /tmp/note-26
python3 experiments/note_displacement.py --set benchmark/cases.json /tmp/note-main \
  --set benchmark/holdout-40/cases.json /tmp/note-40 --set benchmark/holdout-26/cases.json /tmp/note-26 \
  --bms bpm-plus-one '/path/to/bpm = bpm + 1 - 7k lv9.bms' --detail alive --detail fa-1978
python3 experiments/cytoid_note_displacement.py /path/to/helamind.right_nowww.cytoidlevel
```
