# 实曲 Timing Benchmark

本目录维护 `timing-analyzer` 的实曲评测体系，涵盖 **196 首去重曲目**（4 个曲集，包含恒速与各类复杂变速曲）。仓库内附带用例索引、谱面参考时间点（`expected.json`）与历史评测报告；由于音频版权限制，重跑评测时请先按[音频复现说明](#音频复现说明)在本地准备对应音频。

## 当前成绩总览

以下为开启 `--auto-range`（自动选档）后的最新全量评测结果（2026-12-03，经数据清洗、自动选档守卫、无起音段清理与残差微步恢复优化后）：

| 曲集 | 曲目构成 | 平均分 / 100 | 恒速整首通过 | 变速整首通过 | 切点命中 | 多报切点 | 报告与索引 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| 主库 | 100 首（63 恒速 / 37 变速） | 85.1 | 60/63 | 1/37 | 406/1153 | 170 | [报告](100-song-microsteps-auto.txt) · [索引](cases.json) |
| 恒速集 | 30 首（全恒速） | 96.1 | 27/30 | — | — | 25 | [报告](30-song-sparse-auto.txt) |
| 混合留出集 A | 40 首（22 恒速 / 18 变速） | 80.7 | 19/22 | 3/18 | 17/373 | 68 | [报告](holdout-40/opt-auto.txt) · [索引](holdout-40/cases.json) |
| 混合留出集 B | 26 首（16 恒速 / 10 变速） | 79.6 | 12/16 | 0/10 | 14/289 | 65 | [报告](holdout-26/opt-auto.txt) · [索引](holdout-26/cases.json) |

作为对照，100 首主库在固定 `60–400 BPM` 范围下平均分为 **82.4**（整首通过 57/100，切点命中 389/1153，多报 238，见[固定范围报告](100-song-microsteps-fixed.txt)）。

> 注：混合留出集 A 中的 `PRISTINE` / `ultimer` 以及留出集 B 中的 `ATHAZA` 曾用于诊断稀疏前奏与阶梯减速问题，因此这两组数据当前主要作为回归基准。

## 运行命令

在仓库根目录执行：

```bash
# 运行 100 首主库（固定 60–400 BPM 或自动选档）
cargo run --release --locked --offline --bin bench_audio
cargo run --release --locked --offline --bin bench_audio -- --auto-range --jobs 4

# 按恒速 / 变速分组，或只跑原 43 首 / 扩容 57 首
cargo run --release --locked --offline --bin bench_audio -- --group constant
cargo run --release --locked --offline --bin bench_audio -- --group variable
cargo run --release --locked --offline --bin bench_audio -- --cohort expansion --jobs 4

# 查看指定曲目的逐段明细与切点误差
cargo run --release --locked --offline --bin bench_audio -- bpm-plus-one aleph0 skia --details

# 评测独立曲集（如 40 首或 26 首留出集）
cargo run --release --locked --offline --bin bench_audio -- --catalog benchmark/holdout-40/cases.json --auto-range --jobs 4
```

其他常用选项：
- `--bpm-min` / `--bpm-max`：修改固定模式搜索范围（`bench_audio` 默认 `60–400 BPM`）；
- `--write-predictions DIR` / `--candidate-dir DIR`：保存预测结果，或直接对外部生成的 timing JSON 做复评；
- `--legacy`：输出旧版紧凑汇总列。

## 评分规则

每首曲目需同时满足 **BPM、切点、拍点** 三项标准才判定为 `PASS`：

- **综合百分制（`Score /100`）**：BPM 正确时长占比、切点 F1、拍点 F1 三项的算术平均。F1 定义为 `2 × 命中数 / (参考数 + 输出数)`，漏报与多报均扣分；参考与输出均无切点时切点项记 100。曲集总分为各曲目等权平均。
- **BPM（`BPM correct`）**：误差 ≤ `1 BPM` 的有效时长占比达到 **99%** 即通过。比较时允许整数倍等价（将较慢 BPM 乘以最接近整数后求差，例如 90 与 180 误差为 0，120 与 180 误差为 60）。
- **切点（`Cuts hit` / `Extra cuts`）**：要求命中全部有效参考切点且零多报。单个切点命中需满足时间误差在 **±25 ms** 内，且切点两侧 BPM 误差均 ≤ 1 BPM。纯整数倍切换与同 BPM 相位锚点不计入切点，由拍点评估检验。
- **拍点（`Beats hit` / `Unmatched output beats`）**：参考拍与输出拍在 **±25 ms** 容差内的一对一双向匹配率均达到 **95%** 即通过（整段错半拍会直接反映在未匹配输出拍中）。整数倍速区间从较密网格按固定相位抽取子网格后再一对一匹配。

---

## 曲集构成与参考来源

四个曲集之间按曲名与音频 SHA-256 严格去重。100 首主库由最早的 **43 首核心曲目**（29 恒速 / 14 变速）与后续扩充的 **57 首曲目**（34 恒速 / 23 变速）组成；30 首恒速集、40 首与 26 首混合留出集均取材于同包音频与官方/预定时谱面。

### 100 首主库：恒速 BPM 分布

| 恒速参考 BPM | 曲目数 | 代表曲 |
| --- | ---: | --- |
| `< 60` | 1 | Lemonade |
| `60–<100` | 12 | All Time、Bathtub Mermaid、Que ela vem |
| `100–<140` | 16 | alive、If、Le Cirque de Minuit、elegante |
| `140–<180` | 14 | Elation、MEPHISTO、depth meter |
| `180–<220` | 7 | Mopemope、Re: End of a Dream |
| `220–<300` | 11 | Qyoh (Nine Stars)、Pixel Planet、Chronomia |
| `≥ 300` | 2 | Count down 321、Kokushi Musou |

扩容新增的 57 首中，4 首为作者发布的 [Hyparpax BMS 原谱](https://hpx.getonpictochat.com/bms/) 渲染，53 首来自 [osu! Featured Artists](https://osu.ppy.sh/beatmaps/artists) 的同包音频与预定时谱面，风格覆盖 BMS、数学摇滚、器乐、爵士融合与人声等。新增变速曲涵盖单次跳变（Hole Dwelling）、约 2 BPM 连续微调（L-Uxor）、器乐减速（Bermuda Triangle、Waterslide）、密集升速与回跳（Hello (BPM) 2021）以及大跨度往返切换（Resonant Musical Automaton of Twin Agates）。

### 原 43 首恒速参考明细

| BPM 区间 | 曲目与参考 BPM | 风格与参考来源 |
| --- | --- | --- |
| 60 ≤ BPM < 100 | ジダイ 90 | 人声后摇，[BOF:22 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=152&num=153) |
| | apartment noise 90 | 噪音嘻哈，[BOF:NT 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=142&num=248) |
| | Limen 95 | 实验电子，[BOF21 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=149&num=369) |
| | 19ZZ 84 | IDM，[Frums 同版模板](nineteen-zz/expected.json) |
| | L2M 86 | 人声流行，[City Girl 同版模板](l2m/expected.json) |
| | crystal glass 90 | 爵士，[Cranky 同版模板](crystal-glass/expected.json) |
| 100 ≤ BPM < 140 | Wavetapper 112 | Glitch，[BOFU2015 作品](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=104&num=142)，[osu! 同版音频和参考谱](https://osu.ppy.sh/beatmaps/artists/68) |
| | Venue 130 | Jackin' house，[BOF:22 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=152&num=420) |
| | Blanclands 104 | 极简氛围电子，[Hyparpax 原谱](blanclands/expected.json) |
| | sandgrains 118 | Dub techno，[MITCH DOWNVELL 原谱](sandgrains/expected.json) |
| | Poison AND÷OR Affection 120 | Artcore，[G2R2014 原谱](poison-affection/expected.json) |
| | alive 130 | 电子舞曲，[Cytoid 参考](../tests/fixtures/alive/expected.json)（已清洗演出扫线） |
| | Step to Sky 135 | Future bass，[EmoCosine 短版模板](step-to-sky/expected.json) |
| 140 ≤ BPM < 180 | MARENOL 140 | 实验电子，[G2R2018 作品](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=123&num=370)，[osu! 同版音频和参考谱](https://osu.ppy.sh/beatmaps/artists/73) |
| | リビドマテリアリズム 152 | Internet J-pop，[BOF:22 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=152&num=90) |
| | wildred 153 | Breakbeats，[Du Vel Mat Te 原谱](wildred/expected.json) |
| | Shannon's Theorem 175 | 爵士融合，[w_tre 同版模板](shannon/expected.json) |
| | Nhelv 175.89 | 实验电子，[BOFU2017 原谱](nhelv/expected.json) |
| 180 ≤ BPM < 220 | R176 190 | Happy hardcore，[osu! 同版音频和参考谱](https://osu.ppy.sh/beatmaps/artists/23) |
| | 焔 200 | 老派摇滚，[OLDSKOOL VS FUTURE 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=120&num=53) |
| | Hello, My future 185 | Future bass，[EmoCosine 同版模板](hello-my-future/expected.json) |
| | Evanescent 190 | Artcore，[LeaF 原谱](evanescent/expected.json) |
| | Calamity Fortune 200 | 东方改编电子，[LeaF 原谱](calamity-fortune/expected.json) |
| 220 ≤ BPM ≤ 300 | シロヒトリサマ 220 | 日语人声曲，[Cytoid 参考](../tests/fixtures/shirohitorisama/expected.json) |
| | Doppelganger 280 | 暗黑电子，[BOF2013 作品](https://manbow.nothing.sh/event/event.cgi?action=More_def&num=142&event=88)，[osu! 同版音频和参考谱](https://osu.ppy.sh/beatmaps/artists/73) |
| | Finixe 222 | Hardcore，[BOFU2017 原谱](finixe/expected.json) |
| | FREEDOM DiVE↓ 222.222… | Happy hardcore，[xi 同版模板](freedom-dive/expected.json) |
| | Heterochromia Iridis 223 | Breakcore，[ノンジャンル2 原谱](heterochromia-iridis/expected.json) |
| | Qyoh (Nine Stars) 242 | Speedcore，[Camellia 同版模板](qyoh/expected.json)（已清洗保相短切点） |

### 原 43 首变速参考明细

| 曲目 | 变速特征 | 参考来源 |
| --- | --- | --- |
| Dew | 长平台 150 → 200，77.989 s 突变，含同速网格锚点 | [CHON 同版模板](https://osu.ppy.sh/beatmaps/artists/354) |
| σκιά | 密集短平台与多次回跳，曲末 190 → 170 → … → 20 | [Cytoid 参考](../tests/fixtures/skia/expected.json) |
| Aleph-0 | 125 → 250，慢段 140，250 起每拍加 1 到 400，80.167 s 回到 250 | [LeaF BOFU 原发布](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=110&num=498) · [对齐说明](../tests/fixtures/aleph0/expected.json) |
| BPM = BPM + 1 | 100 起每两拍加 1 至 300（使用 Lv.9 原谱，高难度另含演出变速） | [Trina Lydia BOF:ET 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=140&num=323) |
| M1LLI0N PP | 234 阶梯减至 125，停留约 23 s 后逐级回到 234 | [Camellia 同版模板](https://osu.ppy.sh/beatmaps/artists/31) · [作者曲目页](https://www.youtube.com/watch?v=pSDZveD8ZGQ) |
| HALL | 多段升降速、密集变速与回跳，66–320 BPM | [Frums 同版模板](https://osu.ppy.sh/beatmaps/artists/68) |
| 24eeev0-$ | 100 起阶梯加速至 383，末段模板记为 100 | [Frums 同版模板](24eeev0/expected.json) |
| Aragami | 开头 98 逐步减至 48，切入 196（已裁去曲末无起音残响尾段） | [xi 同版模板](aragami/expected.json) |
| Bubble Dream | 乐队演奏，196 长平台后逐级放慢至 129 再进入 155 | [CHON 同版模板](bubble-dream/expected.json) |
| Fluffy | 乐队演奏，138 长平台后逐步减至 80 | [CHON 同版模板](fluffy/expected.json) |
| Jam with Pancake | 256 长平台后降至 168，升至 325，以 234.5 收尾 | [Frums 同版模板](jam-with-pancake/expected.json) |
| Mere Fancy | 131.933… 与 131.5 微幅切换，尾段短阶梯减至 109 | [LeaF 同版模板](mere-fancy/expected.json) |
| Sedap Malam | 低速弱鼓点，52–77 BPM，含多次微调与尾段减速 | [xi 同版模板](sedap-malam/expected.json) |
| XNOR XNOR XNOR | 9 分钟长曲，78–243 BPM 多段大幅切换，含同速相位锚点 | [Frums 同版模板](xnor/expected.json) |

---

## 数据筛查与清洗

音游谱面（BMS / Cytoid / osu!）中的 BPM 事件并不总是反映音频真实节拍，常见非声学干扰包括：纯视觉缓动/变速演出（SV/HBSCROLL/扫线）、不改变主网格相位的短时保相偏离、小于 60 ms 的微红线相位微调，以及结尾极低音量残响段里的无起音减速级联。

2026-12-03 对全库 166 首含详表曲目（全部 71 首原变速曲及多事件恒速曲）做了多信号交叉复核，结合 **Wiki/官方 BPM 查证、谱面可击打音符与实际音频起音数、变速窗口时长/拍数、回跳后相位守恒误差、相对 RMS 能量** 五项证据，共清洗 **10 首** 曲目（剔除 83 个非音乐参考切点；每首修改的 `expected.json` 均在 `source.cleaning` 中保留溯源记录）：

| 曲目 | 所属曲集 | 清洗措施 | 核心依据 |
| --- | --- | --- | --- |
| Qyoh (Nine Stars) | 主库 | 变速 → 恒速 242 BPM | 官方 BPM 242；59.65–62.50 s 的 5 个短切点总相位误差仅 -0.80 ms，23/23 起音贴合恒速 242 八分网格（谱面切点仅 11/23） |
| alive | 主库 | 变速 → 恒速 130 BPM | Cytoid 原谱 `75.23–76.15 s` 的 16 条 58 ms 扫线事件内含 0 个音符头，总时长精确等于 2.000 拍（0.00 ms 相移） |
| If (CHON) | 主库 | 变速 → 恒速 125 BPM，裁去 140.50 s 后尾段 | 140.50–166.90 s 为 -19.6..-33.6 dB 吉他残响淡出，31 个亚拍事件均无检测起音；主段 0.15–140.50 s 相位误差 0.00 ms |
| Aragami | 主库 | 保留 8 段真实变速，裁去 113.84 s 后尾段 | 保留 98→48→196 真实前奏与主段；仅裁去结尾 113.84–117.00 s 残响尾段（5/6 分段 0 起音） |
| World Fragments I / III | 主库 | 保留全部钢琴弹性速度，剔除 1 + 4 个微红线 | 剔除 `< 60 ms` 且 `≤ 0.04 拍` 的极短相位微调事件（4–53 ms），不改动真实 rubato |
| Chronostasis (`fa-4954`) | 留出集 A | 变速 → 恒速 200 BPM | 官方 BPM 200；20.19–22.59 s 的 3 条单拍微调合计 8.01 拍（+3.0 ms 相移），全曲恒速网格实测 1263/1263 拍全中 |
| Biquette (`fa-8782`) | 留出集 A | 变速 → 恒速 188 BPM（起点 12.821 s） | 官方 BPM 188；移除前奏 66 条同速非节拍红线、191.55 s 的 9 条同速音效红线及 130.91 s 的 5 拍 186 BPM 孤立微降（实测十六分起音仍为 188 BPM） |
| String Theocracy (`fa-8191`) | 留出集 A | 保留真实变速，裁去 162.06 s 后尾段 | 保留 84–89 s 与 158.7–162.1 s 真实变速；裁去 162.06–172.50 s 的 -13..-24 dB 淡出（9/10 分段 0 起音） |
| GAMEBOY (`fa-8054`) | 留出集 B | 变速 → 恒速 105 BPM，裁去 165.54 s 后尾段 | BOFU2017 BMS 官方恒速 105 BPM；165.54–192.30 s 为 -19..-27 dB 淡出，6/8 分段 0 起音 |

清洗原则严格区分演出伪切点与真实音乐变速：**所有真实变速曲目均完整保留**（例如 `LeaF - I` 的真实加速与 +33 ms 相移卡顿、`Hello (BPM) 2021` 的 200→2021 speedcore 加速、`HALL` 的连续减速、`Gaviscon` 的 185.8 s 真实 breakcore 提速、`L-Uxor` 的 198→200 渐进微调、`Gertrauda` / `Urn Part I` 的 3:2 节拍调制以及乐队实录曲目的自然弹性速度）。

仓库附带两套可复现筛查工具：
- `python3 benchmark/audit_timing.py`：结合 `experiment_pcm` 对所有曲集扫描保相短偏离、无起音衰减尾段与 `< 60 ms` 微红线；
- `python3 benchmark/import_bms.py --check-only <chart.bms>`：在导入新 BMS 谱面前自动检查 `#09 STOP`、超短变速窗（`< 0.25 拍` 或 `< 60 ms`）、无音符变速段与极端演出 BPM（`≤ 30` 或 `≥ 500`）。

---

## 演进记录与典型难点

### 100 首主库演进对比

| 阶段 | 平均分 | 恒速均分 | 变速均分 | 整首通过 | 切点命中 | 多报 | 报告 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 初始基线（固定 60–400） | 77.8 | 90.8 | 58.2 | 47/100 | 382/1212 | 263 | [查看](100-song-weak-tail-fixed.txt) |
| 初始基线（自动范围） | 80.6 | 94.3 | 60.1 | 52/100 | 394/1212 | 200 | [查看](100-song-weak-tail-auto.txt) |
| + 全曲主候选与半拍拍相复核（自动） | 82.9 | 97.7 | 60.8 | 57/100 | 394/1212 | 193 | [查看](100-song-grid-recheck-auto.txt) |
| + 等拍数阶梯与重复乐句复核（自动） | 83.2 | 97.7 | 61.4 | 57/100 | 405/1212 | 182 | [查看](100-song-patterns-auto.txt) |
| + 首尾变速与稀疏阶梯复核（自动） | 83.2 | 97.7 | 61.5 | 57/100 | 405/1212 | 177 | [查看](100-song-sparse-auto.txt) |
| + 基准数据清洗（自动） | 84.3 | 97.8 | 61.4 | 60/100 | 405/1153 | 177 | [查看](100-song-cleaned-auto.txt) |
| + 恒速倍频守卫与无起音段清理（自动） | 84.9 | 98.6 | 61.5 | 61/100 | 405/1153 | 168 | [查看](100-song-opt-auto.txt) |
| + 残差微步变速恢复（自动，当前） | **85.1** | **98.6** | **62.0** | **61/100** | **406/1153** | **170** | [查看](100-song-microsteps-auto.txt) |

其他阶段性对照报告：[43 首搜索范围对照](auto-range-report.txt) · [规律加速拟合对照](acceleration-auto-range-report.txt) · [规律加速三首逐段明细](acceleration-details.txt) · [衰减尾段对照](weak-tail-details.txt) · [100 首初始自动范围](100-song-auto.txt) · [恒速候选复核实验](100-song-stationary-recheck.txt) · [首尾复核前 40 首报告](holdout-40/edge-recovery-auto.txt) · [26 首初测报告](holdout-26/auto-range.txt)

关键改进带来的代表性案例变化：
- **自动搜索范围**：在早期 43 首基准上，自动范围在 `60–300` / `60–400` / `35–400` 间择优，整首通过达到 26/43，切点命中从 28–29 提升到 33/764。
- **规律加速 + 衰减尾段**：`BPM = BPM + 1` 借助衰减尾段弱起音新命中 293–299 BPM 的 7 个切点，拍点提升至 `408/408`。
- **主候选与正反拍复核**：`Last Noble Flame` 主速修正为 260 BPM（`878/878` 拍全中），`MARENOL` 回归 140 BPM 恒速并消除 7 个多报切点。
- **阶梯、重复乐句与首尾复核**：`Sick Rock Crazy` 借助同曲重复乐句切点从 `7/14` 提升到 `11/14`；`24eeev0` 从 `17/24` 提升到 `21/24`；留出集中 `PRISTINE` 从整曲恒速修正为 `118 → 174 BPM`（切点误差 2 ms，`849/849` 拍全中）；`ultimer` 5 个连续阶梯切点全中；`ATHAZA` 尾奏阶梯减速切点从 `1/18` 提升到 `8/18`（拍点 `719/720`）。

### 已知难点诊断

| 代表曲目 | 主要瓶颈 |
| --- | --- |
| Hole Dwelling | 开头 1.9–28.1 s 的 128 BPM 段落仅有 15 个常规起音，默认流程判成全曲 193 BPM；独立频谱分析可测得等价速度，但从纯音频稳定提出切点仍较难 |
| Waterslide | 尾段 126 / 114 / 100 BPM 平台分别只有 7 / 2 / 1 个常规起音，全局放宽起音门限反而增加大量误报 |
| Sick Rock Crazy | 首段变速区切点偏晚 187 ms，且 170 与 180 BPM 相邻平台未能完全拆开 |
| L-Uxor | 5 次变速步长仅 0.33–0.50 BPM；残差微步恢复已将 BPM 覆盖提升至 100%（拍点 126 → 228/410），但极小步长的切点精确落点仍难稳定在 ±25 ms 内 |

---

## 音频复现说明

- **BMS 曲目**：`import_bms.py` 依据所选难度的 `#BPM`、`#02`、`#03`、`#08`、`#09` 构建时间轴，混合原包 BGM 与键音导出 44.1 kHz 单声道 WAV，并记录原谱文件名与 SHA-256（需 Python、NumPy 与 FFmpeg）；导入前可用 `--check-only` 筛查演出性变速事件。
- **osu! 曲目**：`import_osu.py` 直接读取 `.osz` 内的音频与 uninherited timing points，并记录两者 SHA-256。MP3 解码带来的固定时间平移通过多频带正谱通量校准，记为 `template_time_shift_ms`，BPM 与段间时长沿用原谱包。
- **Cytoid 曲目**：沿用 [tests/fixtures/README.md](../tests/fixtures/README.md) 的本地实曲夹具。
- **文件放置**：下载或恢复音频后放到对应曲目目录即可（音频文件默认被 `.gitignore` 忽略）。每个 `expected.json` 的 `source.archive` 和 `source.chart` 字段记录了源包与谱面名称，两个导入脚本的参数详见各自的 `--help`。
