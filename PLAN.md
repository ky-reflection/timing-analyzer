# Timing Analyzer 计划

面向音游制谱，而不是一般 MIR。「猜一个 BPM」不够；目标是：

> 给定一首音频，输出一条尽可能能直接用于制谱的 beat grid / BPM map / offset，并明确标出不确定区域供人工修正。

内部 timing 一律用 `f64` 秒，不用 sample index 当最终表示。BPM map 和 meter 分开。第一阶段不做拍号，也不上神经网络。

长期累计必须不漂：

```text
t_n = offset + Σ 60 / BPM
```

音游 timing 的强先验是：**正确答案应形成极其规则的数学 beat grid**。ArrowVortex 的 modulo folding 适合当底层 scorer。滑窗 BPM 只做变速监控；真正的 BPM 和切点在当前段的小节/拍网格上切分后，对隔离区间再 folding。

但 folding 有个硬上限：几小节 onset 折叠出来的 BPM 精度只有 ±2 左右，150 → 152 这种台阶从头到尾看不见。所以把上面那条不漂公式**直接当成测量对象**——相位残差曲线（§3 Stage C0）。它才是判恒定/变速、以及给出 0.1 BPM 级 tempo 的那一层；滑窗只剩下"大跳变在哪"这一件事。

---

## 1. 目标输出

不只是 `{ bpm, offset }`，而是：

```json
{
  "offset": 0.137421,
  "tempo": [
    { "time": 0.137421, "bpm": 180.0 },
    { "time": 42.804088, "bpm": 200.0 },
    { "time": 57.204088, "bpm": 160.0 }
  ],
  "meter": [],
  "confidence": 0.94
}
```

内部还保留，供 UI / 调试：

```text
beat timestamps
local BPM candidates
confidence curve
change-point candidates
grid residual / error curve
```

算法层只产出 `Analysis`；Cytoid / StepMania / osu! 由 exporter 另转，和谱面格式解耦。

---

## 2. 架构

```text
① Onset Detector
      ↓
② ArrowVortex-style Tempo Scorer     ← V0（已实现）
      ↓
③ Phase-residual (grid drift) curve  ← 恒定判定 + 0.1 BPM 级 tempo + 切点邻域
      ↓
④ Sliding-window BPM monitor         ← hop = 1 小节，只标「大跳变在哪」
      ↓
⑤ Bar/beat binary split              ← 小节线粗搜，左段拍网格精修
      ↓
⑥ Isolated-interval folding + grid refine
      ↓
⑦ Halftime pass                      ← 拟合分不出的 B vs B/2，用占用率分

⑧ Meter / Downbeat Detector          ← V3，完全独立
```

Fast path：先判断是不是固定 BPM。绝大多数音游曲走这条，后面的变速检测全部跳过。判定用残差曲线，不用滑窗 argmax 投票——问的是「一条网格能不能全程贴住」，那正是曲线在量的东西。

```text
audio ──► features ──► Global BPM ──► phase-residual curve r(t)
                                          │
                        直线 & coverage 够 ─┤
                             YES           │ NO
                              │            ▼
                              │      piecewise-linear DP on r(t)
                              │      ├─ runs      → 每段精确 BPM（BPM oracle）
                              │      ├─ crossings → 切点粗位置
                              │      └─ hoods     → 小台阶的搜索邻域
                              │            ▼
                              │      1-bar sliding BPM monitor（大跳变）
                              │            ▼
                              │      split on parent bar lines, then left beats
                              │            ▼
                              │      fit BPM on each isolated interval
                              │            │
                              └────────────┤
                                           ▼
                                    Halftime pass（占用率）
                                           ▼
                                    Beat-grid fit
                                           ▼
                                    BPM map + offset
```

---

## 3. 各阶段

### Stage A — Onset

不要直接拿 waveform 做 BPM。统一 rhythm feature：

```text
mono → STFT → complex-domain onset / spectral flux → peak picking → Vec<Onset>
```

采样率保留 44100 或 48000；其它率再 resample。`Onset { time: f64, strength: f32 }`。

### Stage B — 全局 BPM（ArrowVortex）

候选周期 `T = 60 / B`，把 onset 折叠 `φ_i = t_i mod T`，找相位 `φ*` 最大化：

```text
S(B, φ) = Σ w_i K(d(φ_i, φ)) + α Σ w_i K(d(φ_i, φ + T/2))
```

`α ≈ 0.5` 为半拍权重。保留 **Top-5**，不是只留一个。

### Stage C0 — 相位残差曲线（grid drift）

把每个 onset 按参考网格 `(B_ref, offset)` 换算成拍位置，取它到最近细分的有符号偏差，按时间分箱做强度加权圆均值，再 unwrap，得到 `r(t)`（单位：拍）。

```text
dr/dt = (B_ref − B_actual) / 60        ⇒  B_actual = B_ref − 60 · dr/dt
```

一条直线 = 一个 BPM（斜率只是在修正 `B_ref`），所以恒定判定问的是「离**任何**一条直线多远」，不是「离水平多远」。10 s 上拟合斜率能到 ~0.1 BPM，比折叠强一个数量级。变速就是斜率断点，用加权最小二乘前缀和 + DP 做分段线性回归即可。

三个产物：

- **runs** — 合并掉 `|ΔBPM| < 0.35` 的相邻段之后的恒速区间及其 BPM。当 BPM oracle 用。
- **crossings** — 相邻两条拟合直线的交点，即切点本身。
- **hoods** — 交点 ±1 小节，给下游搜索。

两个已知坑：

1. **混叠。** unwrap 只在「每个 bin 残差移动 < 半个细分」时成立。`subdivision = 4`、`bin = 0.5` 小节下，能跟住的偏离约 `|ΔBPM| ≤ 10`，超过就整步跳 `60/(q·bin)` ≈ 20 BPM（实测真值 170 报成 149.96）。所以曲线的**结构**在大跳变上不可信，只有和折叠结果吻合（`≤ 3 BPM`）时才采信它的 BPM。折叠定整数位，曲线修小数位。
2. **丢箱不是中性的。** 3:2 变速时新拍落在参考拍的三分点上，`subdivision = 4` 下三个相隔 120° 的角正好抵消，整段 bin 被判为无相干网格而丢弃。这是「测出来不在这条网格上」的证据，不是「没测」。所以 `coverage()` 低于阈值时禁止曲线宣称恒定——否则它会拿还看得见的那一半报一条漂亮的直线。

### Fast path — 是否恒定 BPM

残差曲线离最佳直线的最大偏差 `≤ 0.10` 拍、且 `coverage ≥ 0.75`，判定 `CONSTANT_TEMPO`，并用斜率把全局 BPM 精修一遍。onset 太稀（曲线点数 < 6）时退回旧的滑窗投票：8 小节窗 / 2 小节 hop，绝大多数窗 `|B_local − B_global| < 0.05`。

### Stage C — 滑窗 BPM 监控（仅非恒定）

出现可能的变速时，1 小节滑窗只回答「大约在哪变了」，**不把窗内 argmax 写成 BPM map**。混合窗会产生 194/198 这种中间值；那是监控信号，不是答案。

```text
bar      = 4 * 60 / BPM_parent
window   = 1 bar
hop      = 1 bar
alert    if |B_local − B_ref| > 3 或相邻窗跳变 > 3
```

邻域再外扩 1 窗并合并，用作 **c2 的搜索空间**。折叠用的 seed 保持未合并的 1 小节窗：把 40 秒邻域一次 folding 会回到主 BPM，一小节台阶就被丢掉。静音超过 1.5 小节时，残差 run 和 c2 都停在最后一个还有 onset 的位置，不把变速拖到下一处可听拍。

最短段 `min_segment_beats = 4`。短于 1 小节的 rit/stop（例如 alive 里 0.9 s）默认不单独成段。

### Stage D — 小节/拍网格二分切分

对每个区间 `[t0, t1)`，由监控邻域提出一段可能的变速，而不是一次切成两半（短段变完再回到原 BPM 时，二分会因为两侧都估成原速而拒切）：

1. 邻域内 onset 单独 folding，得到 `B_mid`
2. **用 runs 修正 `B_mid`**：邻域只有两三小节，折叠分不出 150 和 152，「这真的是另一个 tempo 吗」这道闸门会在小台阶成为候选之前就把它扔掉。若曲线在该时刻的 run BPM 与折叠值相差 `≤ 3`，就换成 run 的值再重打分
3. `c1` 在 **parent 小节线** 上搜，再收到 parent 拍网格
4. `c2` 在 **`B_mid` 小节/拍** 上搜（含后续邻域起点和区间末端）
5. 三段 grid residual 优于单 BPM 才插入 `[c1, c2)`
6. 对左右和中间递归

不要注入 ±10/20/30/40，也不在滑窗 BPM 附近 ±12 重估。隔离之后在整段 BPM 范围内 folding。

**`c1` 与 `c2` 的相位不对称。** `grid_score` 是模周期折叠，把入段网格的相位钉在候选点上，目标函数就成了一把梳子——齿距是入段的**拍**，而候选点沿出段的**小节**走，两者不可通约，赢家是「碰巧落在某个拍上」的候选而不是最靠近变速点的那个，误差是整小节量级。

但两侧该不该钉，答案不同：

- `c1` 处出段网格**确实**从 `c1` 起算，且 `c1` 离一个直接拟合出来的锚点只有几小节，钉住是真实约束，也正是它把切点定住的。放开相位，一个差了整小节的候选就能自己把自己救回来，搜索最后停在「tempo 合得上」而不是「tempo 变了」的地方。
- `c2` 处那一项打的是 parent tempo **恢复**之后的网格，它的拍落在哪里由整段历史决定：`c1` 加上中段跑了多少拍。中段 BPM 只有折叠精度（~2 BPM），这个误差要累积整个中段——200 BPM 上几小节就把恢复后的网格推开一拍以上。钉在 `c2` 上是在断言一个谁都没测过的相位。

所以 `c1` 钉、`c2` 拟合。

**候选必须用真正打分的那段证据来筛。** `c1` 的右项只打到窗口右缘 `b`（邻域 ±2 小节），不是打到 `t1`。若门槛按 `t1` 写，紧贴 `b` 的候选就只用几十毫秒的 onset 受审，它的右项塌成 0，目标函数退化成「parent 把这之前全部解释得多好」——那是零假设披了个切点的外衣，靠 `min_segment_beats` 的证据量门槛把它挡掉。

**整区间插入不是切分。** `c1 ≈ t0` 且 `c2 ≈ t1` 的插入递归下去，是拿同一批 onset 换个 tempo 标签再问一遍；每层三叉，这种自我复制会指数级撞到深度上限（`late-change` 用例上直接挂死）。它的答案本来就是「整段一个 tempo」，那就是叶子。

### Stage E — Change-point 精修

切出后再用左右两套 grid 扫 `c`。粗 10ms → 细 1ms → 贴左段拍。

Grid 评分不能要求每个 onset 都落在 beat 上。应匹配 beat / 1/2 / 1/4 / 1/8 / triplet，权重递减（例如 1.00 / 0.7 / 0.4 / 0.4）。

**小台阶时这套扫描没有信号。** 切点移一拍，入段网格只位移 `|60/b1 − 60/b2|`；150 → 152 是 5 ms/拍，低于 onset 抖动，于是邻域内**任意**距离上目标函数都是平的，赢家是噪声。所以 `separation < 12 ms` 时不扫，直接取曲线 crossing、贴到最近的左段拍上。曲线不是局部的，没有这个问题。

### Stage E2 — Halftime（B vs B/2）

`B/2` 的每一拍都是 `B` 的拍，所以 grid score、fold score、残差曲线在两者上**完全打平**，前面每一层都看不见半速段。区分它们的不是拟合优度而是**占用率**：在 `B` 上，半速段有一半的拍是空的。这是一个简约性判断，所以单独一趟，而不是往切分目标函数里再加一项。

做法：按段网格算每拍能量，滑动窗口内「弱奇偶 / 强奇偶」能量比低于 `octave_uniformity_min` 的连续区间就是候选；**复核要落在最终会被吐出来的那个区间上**，不是原始的稀疏 run——窗口检测是故意放宽的探测器，15% dropout 下一段正常演奏每隔几百拍就会碰巧触发一次，run 合并再把这些零星触发粘成一段足够长的候选。把边缘还回去之后，噪声 run 会把周围密集的拍一起吸进来、占用率随之爬升，真半速段则只会更干净。

**占用率是效应量，不是证据量。** 一拍要么被打要么没有，几十拍的比值本来就晃得厉害：`staircase+messy` 上一段 26 拍的涨落比值 0.524，和真半速段 0.35 处在同一个量级，单一阈值分不开这两件事。所以再要一道 Welch 式的分离度 `parity_separation`（两个奇偶每拍能量之差 / 标准误），要求 ≥ `octave_evidence_min`：短区间必须比长区间更悬殊才算数，而这正是「除以标准误」的含义。实测真半速段 8.2–12.8 σ，那个假阳性 3.3 σ。边界落点用**全局**一步估计：只看不属于半速网格的那一半拍，它们在候选区左边被打、右边不打，取「减掉区内均值后的累积和」的极值——即单阶跃的极大似然位置。窗口对比会被边界旁边的一个漏拍直接翻盘，累积和让区内每一拍都投票。候选只在被打的奇偶上取，因为另一半在半速网格里根本不存在，对比函数在整段静默上是平的。

### Stage F — Offset

BPM 已定后单独优化相位。`φ` vs `φ + T/2` 用 onset / waveform energy 选更像强拍的一侧。

**变速曲上这个二选一要只问曲头。** 全局折叠出来的 `φ` 是整首平均出来的，而变速曲的参考网格每遇到一次变速就相对音乐滑动一次。当累积滑动量恰好落在半拍附近（「短偏离后返回」正是如此：尾段相对头段偏了整数拍加半拍），全局折叠看到的是头段在拍上、尾段在拍间，`φ` vs `φ + T/2` 就成了掷硬币——它是二选一，不是连续修正，尾段偏半拍会让它整个翻过去，而不是稍微拉偏一点。翻过去的代价是**每一条 parent 小节线都位移半拍**，切点于是没有候选可落，三段拟合永远赢不了单 BPM，整首被报成恒定。

只把半拍这道题交给曲头（第一个 crossing 之前的 onset）；折叠出来的相位值本身不用换——它是全局平均，和头段自己的相位只差几毫秒。

### 全局小优化 + 有理数 snap

参数只允许小范围动：offset ±30ms，BPM ±0.1，change point ±100ms。有理数 snap 仅当距离 ≤ 0.005 BPM（例如 179.99872 → 180），不因分数接近就强行取整。

---

## 4. 版本

| 版本 | 内容 | 状态 |
| --- | --- | --- |
| **V0** | onset → 全局 BPM top-5 → offset。固定 BPM 音游曲可用。 | **已实现** |
| **V1** | 恒定检测；变速时滑窗监控 + 小节/拍二分切分 + 段内 folding。默认 piecewise-constant BPM map。 | **已实现** |
| **V2** | 人工修正 UI：置信度曲线、候选列表、锁定 BPM / change point、×2、÷2、重分析选区。 | 未做 |
| **V3** | Meter / downbeat；accel / ritardando 用线性或 spline，不输出上百个 BPM event。 | 未做 |

V1 是最有实用价值的自动变速版本。连续 rubato 和拍号明确后置：音游里 piecewise-constant 的价值远高于真人演奏 tracking。

第一阶段明确不做：`音频 → 神经网络 → BPM events`。可用 Essentia / madmom 当 baseline，但不作为最终 timing engine。

---

## 5. 默认参数

| 参数 | 默认值 |
| --- | ---: |
| BPM range | 60–300 |
| Global / local candidates | 5 |
| 假定拍号（仅窗长） | 4 beats / bar |
| 监控窗 / hop | **1 小节 / 1 小节**（只标邻域） |
| 切点候选 | parent 小节线 → 左段拍 |
| 恒定检测窗 / hop | 8 小节 / 2 小节（仅曲线点数不足时） |
| onset half-beat weight | 0.5 |
| BPM stability threshold | 0.05 BPM |
| Change refinement | 10 ms → 1 ms |
| Integer snap | 仅当 \|B − n\| ≤ **0.005** 才贴 n / n/2 / n/4，不强求整数 |
| Minimum tempo segment | 4 beats |
| 残差 bin / 细分 | 0.5 小节 / 每拍 4 细分 |
| 残差 bin 最少 onset / 相干度 | 2 / 0.30 |
| 恒定判据：离直线最大偏差 | **0.10 拍** |
| 恒定判据：coverage 下限 | **0.75** |
| DP 断点罚项 / 最小 ΔBPM | 24 × 噪声方差 / **0.35 BPM** |
| 曲线 BPM 采信阈值 | 与折叠值相差 ≤ **3 BPM** |
| 切点局部搜索失效阈值 | 每拍分离 < **12 ms** |
| Halftime 占用率阈值（效应量） | 弱/强奇偶能量比 < **0.55** |
| Halftime 证据阈值（分离度） | 两奇偶每拍能量差 ≥ **4.0** 个标准误 |

---

## 6. 当前代码（V1）

Rust crate + CLI。

```text
src/
  audio.rs      解码 → mono，保留 44.1/48 kHz
  onset.rs      STFT + complex-domain onset；时间戳用窗中心
  tempo.rs      modulo folding、半拍项、Top-K、近同分整数 snap
  drift.rs      相位残差曲线、分段线性 DP、runs / crossings / hoods、coverage
  tracker.rs    滑窗监控、小节/拍二分切分、最短 4-beat 合并、change-point 精修、halftime
  grid.rs       细分 grid score / piecewise beats
  analyze.rs    恒定 fast path 或曲线 + 监控 + 网格切分 map
  types.rs      Onset / TempoWindow / Analysis / TimingMap
  main.rs       JSON stdout；--verbose 打 mode/段
  bin/bench.rs  合成变速基准（10 组 × clean/messy）
```

```bash
cargo test
cargo run --release --bin bench          # 合成基准；带数字参数 = 多随机种子
cargo run --release -- tests/fixtures/skia/audio.wav --pretty --verbose
```

实曲夹具在 `tests/fixtures/`（见该目录 README）。

### 合成基准

`src/bin/bench.rs` 直接喂 onset 序列给 `analyze_onsets`，绕开 onset detector，这样量到的是 tempo 逻辑本身。10 个用例（恒定、大台阶、150→152 小台阶、半速、3:2、短偏离后返回、四级阶梯、长曲末端变速、非小节线变速、非整数 BPM），每个再复制一份 `+messy`（抖动 8 ms、漏拍 15%、八分 55%、十六分 20%、离网 ghost 0.35/s）。

判 `ok` 的四个条件：段数与真值相同、最大 BPM 误差 < 1.0、最大切点误差 < 0.35 s、beat recall（25 ms 容差）> 0.95。

`bench N` 跑 N 个种子（`0x9E3779B97F4A7C15 × (i+1)`）；**单种子的数字不能用来判断改动好坏**，一个改动很容易只是把某个种子的运气换个方向。诊断用三个环境变量：`BENCH_SEED=k` 单独重跑第 k 个种子（把 sweep 里的失败原样复现出来），`BENCH_ONLY=<name>` 只跑一个用例，`BENCH_DUMP=<substr>` 打印真值和实际切出来的段。

**当前结果**（2026-08）：4 种子 **77/80**、beat recall **1.000**；12 种子 **222/240**、recall **0.992**。作为对照，这轮变速准确度工作开始前是单种子 7/20、recall 0.829（基数不同，单种子只能当量级参考）。

12 种子下残余的 18 例失败：`step-174-87+messy` 占 9 例（§8.5 的半速边界信息下限），其余分散在 `fractional+messy` 3、`staircase` 3、`excursion+messy` / `late-change+messy` / `step-150-152+messy` 各 1。4 种子下只剩半速那一类。

---

## 7. 实曲验证（Cytoid）

音频和谱面在 `tests/fixtures/`。

### シロヒトリサマ（`tests/fixtures/shirohitorisama/`）

恒定 220 BPM，`start_offset_time = 0`。谱面 `tempo_list` 有 4 条事件，BPM 全相同，不是变速。

| | 谱面 | V0（修时间戳前） |
| --- | --- | --- |
| BPM | 220.000220 | **220.0000** |
| offset | 0.000 s | 0.023438 s（≈ STFT 半窗） |

第二候选 110（半速），分数约 94%。

### alive（`tests/fixtures/alive/`）

主 BPM 130；仅 75.23–76.15s（约 0.92s，不足 1 小节）有 rit/stop，随后回到 130。

| | 谱面 | V0（修时间戳前） |
| --- | --- | --- |
| 主 BPM | 130.000130 | 130.003（第二名 130.000，同分未优先 snap） |
| offset | 0.000 s | 0.019831 s |

V1 会把这首判成恒定 130（0.9 s < 4 beats）。那一段需要 V2 人工或 V3 连续变速，不应当成普通 BPM event 洪流。

### σκιά（`tests/fixtures/skia/`）

变速难例。谱面 offset 0，主 190；81s 短台阶、116s 长 210、140s 五 BPM 阶梯、157s rit。page 长度不是 tempo。对照见 `expected.json`。

---

## 8. 已处理 / 仍在的问题

1. **Onset 时间戳**  
   分析窗用中心时刻。Cytoid 实曲上曾看到约 +20–23 ms 的相位（半窗 / 编码延迟 / 起振叠在一起），尚未做联合微调。

2. **有理数 snap**  
   只在距离 ≤ **0.005 BPM** 时贴到 n / n/2 / n/4。不强求整数；130.02 保持 130.02。

3. **octave 转移**  
   切分时对 `×2/÷2` 要求更大的 grid 增益，不允许免费跳倍速。真半速段由 §3 Stage E2 单独处理——那不是 octave 选错，是拟合根本分不出来。

4. **残差曲线混叠**  
   见 Stage C0。目前靠「和折叠结果吻合才采信」绕开。可追踪的台阶上限是

   `|ΔBPM| < BPM / (8 · subdivision · bin_bars)`

   默认参数（170 BPM、每拍 4 细分、0.5 小节）算出来是 **10.6 BPM**，而 `staircase` 用例的台阶正好是 10——曲线卡在自己的极限上，`170 / 180 / 190` 三段会被并成一条 169.9 的 run。这不是可以调参绕过去的：把 bin 减半确实把上限翻倍，但 0.25 小节就是一拍，clean 曲每拍只有一个 onset，低于 `drift_min_onsets_per_bin`，曲线整个死掉（80 例里掉到 47）；把细分降到 2 则让十六分音符落在半拍网格的反相点上，反过来打自己。

   混叠时 run BPM 是**错的**，不是不精确的——把它当 oracle 回灌给切分器（例如用它修正 parent BPM）会连带毁掉本来能过的用例。要真正解决得做多参考网格（对每个 run 的 BPM 重算一次曲线），或者按 bin 自适应细分。滑窗监控存在的理由正是覆盖曲线追不住的大跳变。

5. **半速边界的信息下限**  
   变速点前最后一个「非半速网格」拍如果正好被 dropout 吃掉，占用率序列里没有任何东西能把它和真半速拍区分开——似然本身就偏向早一拍。messy 用例把这件事放大了一层：生成器在半速段仍然按 55% 概率打八分音符，而 87 BPM 的八分正落在 174 的拍上，所以「本该空掉」的那一半拍有一多半被填了回去，每拍的对数似然比因此薄得多。

   残余误差是 `−0.689 / +1.380 / +0.690 / 0.000 s`——符号两边都有、且量化在 87 BPM 的整数拍上，是一个无偏估计量在自己的噪声底上抖，不是系统性偏移。它几乎不影响 beat grid（recall 0.992–1.000）：半速网格的拍本来就是母网格拍的子集，切点差一拍，没有任何一条拍线因此移动。要再往下需要 onset 强度/音色，占用率不够。

6. **未做**  
   全局 θ 小范围联合优化；V2 UI；不足 1 小节的 stop/rit。

---

## 9. 下一步

1. 用 `tests/fixtures/` 再测 シロヒトリサマ / alive / σκιά（合成基准只覆盖 tempo 逻辑，不含 onset detector）。  
2. 残差曲线多参考网格迭代，去掉混叠限制。  
3. 全局 offset / BPM / change-point 小范围联合优化。  
4. V2 人工修正 UI。  
5. V3 meter 与连续变速。
