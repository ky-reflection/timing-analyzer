# 实曲 Timing Benchmark

100 首曲目，60 首恒速，40 首变速。每个用例使用本地音频、谱面导出的 `expected.json` 和评分区间。仓库提供参考文件与历史报告，重跑评分时请按[音频复现说明](#参考和音频复现)准备本地音频。时间以秒计，BPM 沿用所选谱面的标法。[用例索引](cases.json) · [100 首固定范围报告](100-song-sparse-fixed.txt) · [100 首自动范围报告](100-song-sparse-auto.txt)

| 100 首结果 | 平均分 | 恒速平均分 | 变速平均分 | 整首通过 | 切点命中 | 多报 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 固定 60–400 BPM | 81.1 | 95.4 | 59.6 | 54/100 | 388/1212 | 240 |
| 自动范围 | 83.2 | 97.7 | 61.5 | 57/100 | 405/1212 | 177 |
| 首尾变速复核前，固定范围 | 81.0 | 95.4 | 59.3 | 54/100 | 388/1212 | 239 |
| 首尾变速复核前，自动范围 | 83.2 | 97.7 | 61.4 | 57/100 | 405/1212 | 182 |
| 加入阶梯和重复乐句前，固定范围 | 80.9 | 95.4 | 59.0 | 54/100 | 382/1212 | 247 |
| 加入阶梯和重复乐句前，自动范围 | 82.9 | 97.7 | 60.8 | 57/100 | 394/1212 | 193 |
| 复核前固定 60–400 BPM | 77.8 | 90.8 | 58.2 | 47/100 | 382/1212 | 263 |
| 复核前自动范围 | 80.6 | 94.3 | 60.1 | 52/100 | 394/1212 | 200 |
| 此前的实验性恒速候选复核 | 81.1 | 95.1 | 60.0 | 53/100 | 387/1212 | 193 |

本轮复核了 196 首去重音频，另对 100 首主库重跑固定范围。表中的切点容差为 ±25 ms，两侧 BPM 也须匹配。26 首混合集中的 ATHAZA 已用于诊断，此组数据反映回归表现。

| 自动范围 | 平均分，前 → 后 | 整首通过，前 → 后 | 切点命中，前 → 后 | 多报，前 → 后 |
| --- | ---: | ---: | ---: | ---: |
| [100 首主库](100-song-sparse-auto.txt) | 83.2 → 83.2 | 57 → 57 | 405 → 405 / 1212 | 177 → 177 |
| [40 首混合](holdout-40/sparse-auto.txt) | 78.5 → 78.5 | 19 → 19 | 17 → 17 / 389 | 72 → 72 |
| [30 首恒速](30-song-sparse-auto.txt) | 94.9 → 96.1 | 26 → 27 | 无参考切点 | 28 → 25 |
| [26 首混合](holdout-26/sparse-auto.txt) | 76.9 → 77.7 | 11 → 11 | 7 → 14 / 297 | 71 → 67 |

ATHAZA 曲末从 280 BPM 起每 8 拍下降 10 BPM，重建后切点由 1/18 到 8/18，拍点由 686/720 到 719/720。Alain 的 3 个多报切点消失，现有 705 个参考拍全部命中。另对切点附近的毫秒舍入去重，并让合成基准直接使用分析器发布的拍点。原有 100 首与 40 首的自动输出中共移除 7 个相距不到约 1 ms 的重复拍点。[上一轮主库报告](100-song-edges-auto.txt) · [上一轮混合集报告](holdout-40/edge-recovery-auto.txt)

首尾变速复核后，Bermuda Triangle 的自动范围拍点命中由 621/645 到 636/645，多报由 6 个降至 1 个。固定范围原先输出整曲恒速，复核后也命中 636/645 拍，产生 1 个多报切点。该曲参考谱在两段长平台之间有 12 次切换，当前模型只恢复了两侧的主要速度。[此前的自动范围报告](100-song-patterns-auto.txt) · [此前的固定范围报告](100-song-patterns-fixed.txt)

40 首混合集已用于诊断稀疏前奏和短阶梯变速。PRISTINE 的输出从整曲 174 BPM 修正为 118 → 174 BPM，切点位于 69.359 秒，参考为 69.357 秒，849 个参考拍全部命中。ultimer 的两段长平台之间有可追踪的主拍和八分音符，逐拍复核后 5 个切点全部命中，时间误差均小于 3 毫秒。该组均分由 76.5 到 78.5，整首通过由 17 到 19，切点命中由 11/389 到 17/389，多报由 74 降到 72。其余 38 首逐曲相同。30 首恒速集逐曲结果相同。[首尾复核后的 40 首报告](holdout-40/edge-recovery-auto.txt)

另从本地谱包取 26 首去重实曲，恒速 15 首、变速 11 首。按音频哈希和曲名排除已有 170 首，按谱面切点类型和多段音频时移一致性筛选。当时的两个版本逐曲评分相同，均分 76.9，整首通过 11/26，变速切点命中 7/297，多报 71 个。[26 首索引](holdout-26/cases.json) · [逐曲结果](holdout-26/auto-range.txt)

此前加入阶梯与重复乐句复核后，M1LLI0N PP 的切点从 2/26 到 5/26，24eeev0 从 17/24 到 21/24。Sick Rock Crazy 的两处变速乐句相隔约 135.64 秒，其中一处保留了更完整的变速网格，复核后从 7/14 到 11/14。其余 97 首评分行相同。固定范围有 2 首提高，其余 98 首评分行相同。先前的 30 首恒速库及 40 首混合留出库在本轮复测中逐行一致。[上一轮自动范围](100-song-grid-recheck-auto.txt) · [上一轮固定范围](100-song-grid-recheck-fixed.txt)

上一轮全曲候选和拍相复核中，固定范围有 8 首分数提高，自动范围有 6 首提高，两档其余曲目逐行一致。自动范围下，Last Noble Flame 的主速由 173.333 改为 260 BPM，878 个参考拍全部命中。MARENOL 改用 140 BPM 恒速图后消除了 7 个多报切点。30 首库外恒速曲的均分由 92.5 升至 94.9，整首通过由 24 升至 26。[复核前固定范围](100-song-weak-tail-fixed.txt) · [复核前自动范围](100-song-weak-tail-auto.txt) · [30 首库外报告](30-song-grid-recheck-auto.txt)

另从本机缓存的 osu! 同包音频与谱面选取 40 首留出曲，恒速和变速各 20 首。按标题和音频 SHA-256 与前两组去重，同一作者每组最多 3 首；筛选仅使用曲长、谱面时移一致性及参考类型。冻结算法后，前后版本在这 40 首上的逐曲评分一致，均分 76.5，17/40 首通过。20 首变速曲的 389 个参考切点仅命中 11 个。独立曲库可用 `--catalog` 指定索引，索引中的 `reference` 使用项目根目录相对路径或绝对路径。[曲目与谱包参考](holdout-40/cases.json) · [逐曲评分](holdout-40/auto-range.txt)

100 首初始自动范围基线中，原 43 首平均 85.1 分，新增 57 首平均 77.2 分。初始基线在新增变速曲上命中 12/448 个切点。当前 40 首变速曲中，Afflict 通过整首检查。[固定范围基线](100-song-fixed.txt) · [自动范围基线](100-song-auto.txt) · [恒速候选复核报告](100-song-stationary-recheck.txt) · [实验说明](../experiments/README.md)

## 本次新增 57 首

33 首恒速、24 首变速。4 首为作者发布的 BMS 原谱渲染，53 首采用 osu! Featured Artist 的同包音频与预定时谱面，包含 BMS 原曲、数学摇滚、器乐、爵士融合和人声等类型。新曲的参考文件记录了源包、所用谱面、两份数据的 SHA-256。osu! 曲目的固定时移由谱面拍点与对应音频的多频带起音共同核对，参考 BPM 和段间时长沿用谱面。[Hyparpax 原谱](https://hpx.getonpictochat.com/bms/) · [osu! 官方曲库](https://osu.ppy.sh/beatmaps/artists)

| 恒速参考 BPM | 现有首数 | 代表曲 |
| --- | ---: | --- |
| <60 | 1 | Lemonade |
| 60–<100 | 12 | All Time、Bathtub Mermaid、Que ela vem |
| 100–<140 | 14 | Le Cirque de Minuit、elegante、G ELV 2 |
| 140–<180 | 14 | Elation、MEPHISTO、depth meter |
| 180–<220 | 7 | Mopemope、Re: End of a Dream |
| 220–<300 | 10 | Pixel Planet、Chronomia、Last Noble Flame |
| ≥300 | 2 | Count down 321、Kokushi Musou |

新增变速覆盖单次跳变（Hole Dwelling）、接近 2 BPM 的一系列小变化（L-Uxor）、演奏减速（Bermuda Triangle、Waterslide）、密集升速与回跳（Hello (BPM) 2021）和宽范围来回切换（Resonant Musical Automaton of Twin Agates）。少数谱面事件超出现行搜索范围，原样进入评分。逐曲标签与参考路径见用例索引。

## 原 43 首恒速参考

| BPM 区间 | 曲目与参考 BPM | 风格和参考来源 |
| --- | --- | --- |
| 60 ≤ BPM < 100 | ジダイ 90 | 人声后摇，[BOF:22 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=152&num=153) |
| | apartment noise 90 | 噪音嘻哈，[BOF:NT 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=142&num=248) |
| | Limen 95 | 实验电子，[BOF21 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=149&num=369) |
| | 19ZZ 84 | IDM，[Frums 同版模板](nineteen-zz/expected.json) |
| | L2M 86 | 人声流行，[City Girl 同版模板](l2m/expected.json) |
| | crystal glass 90 | 爵士，[Cranky 同版模板](crystal-glass/expected.json) |
| 100 ≤ BPM < 140 | Wavetapper 112 | Glitch，[BOFU2015 作品](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=104&num=142)，[osu! 同版音频和参考谱](https://osu.ppy.sh/beatmaps/artists/68) |
| | Venue 130 | Jackin’ house，[BOF:22 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=152&num=420) |
| | Blanclands 104 | 极简氛围电子，[Hyparpax 原谱](blanclands/expected.json) |
| | sandgrains 118 | Dub techno，[MITCH DOWNVELL 原谱](sandgrains/expected.json) |
| | Poison AND÷OR Affection 120 | Artcore，[G2R2014 原谱](poison-affection/expected.json) |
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

## 原 43 首变速参考

| 曲目 | 覆盖的变化 | 参考来源 |
| --- | --- | --- |
| Dew | 长平台 150→200，77.989 秒突变。谱内也有同 BPM 的判定网格锚点 | [CHON 同版模板](https://osu.ppy.sh/beatmaps/artists/354) |
| σκιά | 密集短平台和几次回跳，曲末 190→170→…→20 | [Cytoid 参考](../tests/fixtures/skia/expected.json) |
| Aleph-0 | 125→250，慢段 140，250 起每拍加 1 到 400，80.167 秒回到 250 | [LeaF BOFU 原发布](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=110&num=498)，[同版模板和对齐说明](../tests/fixtures/aleph0/expected.json) |
| BPM = BPM + 1 | 100 起每两拍加 1，6.000 秒到 101，137.034 秒到 300。使用 Lv.9 原谱，较高难度的谱面另含变速效果 | [Trina Lydia BOF:ET 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=140&num=323) |
| M1LLI0N PP | 234 阶梯减到 125，停留约 23 秒，再逐级回到 234 | [Camellia 同版模板](https://osu.ppy.sh/beatmaps/artists/31)，[作者曲目页](https://www.youtube.com/watch?v=pSDZveD8ZGQ) |
| HALL | 多段升降速，含密集变速和回跳，66–320 BPM | [Frums 同版模板](https://osu.ppy.sh/beatmaps/artists/68) |
| Qyoh (Nine Stars) | 242 在约 2.85 秒内连续切换 209.2、174.2、220 和 173，再回到 242 | [Camellia 同版模板](https://osu.ppy.sh/beatmaps/artists/31) |
| alive | 主速 130，75.231–76.154 秒有一串短于一拍的 tempo 事件 | [Cytoid 参考](../tests/fixtures/alive/expected.json) |
| 24eeev0-$ | 100 起阶梯加速至 383，末段模板写作 100 | [Frums 同版模板](24eeev0/expected.json) |
| Aragami | 开头 98 逐步减至 48，切入 196，结尾短阶梯减速 | [xi 同版模板](aragami/expected.json) |
| Bubble Dream | 乐队演奏，196 长平台后逐级放慢至 129，再进入 155 | [CHON 同版模板](bubble-dream/expected.json) |
| Fluffy | 乐队演奏，138 长平台后逐步减至 80 | [CHON 同版模板](fluffy/expected.json) |
| Jam with Pancake | 256 长平台后降至 168，再升至 325，以 234.5 收尾 | [Frums 同版模板](jam-with-pancake/expected.json) |
| Mere Fancy | 131.933… 与 131.5 小幅切换，尾段短阶梯减至 109 | [LeaF 同版模板](mere-fancy/expected.json) |
| Sedap Malam | 低速、弱鼓点的演奏，52–77，含多次小幅速率调整和尾段减速 | [xi 同版模板](sedap-malam/expected.json) |
| XNOR XNOR XNOR | 9 分钟长曲，多段稳定速度大幅切换，78–243，另有同 BPM 相位锚点 | [Frums 同版模板](xnor/expected.json) |

Qyoh 的五个切点保留为 osu! 谱面参考。59.651–62.502 秒内的 23 个音频起音全部落在固定 242 BPM 八分音符网格的 ±13 ms 以内，作者也标注了 242 BPM。评价纯音频变速检测时，这五个谱面切点仍待独立确认。[作者曲目页](https://www.youtube.com/watch?v=yr00RAkG2H0)

## 运行和评分

```bash
cargo run --release --locked --offline --bin bench_audio
cargo run --release --locked --offline --bin bench_audio -- --group constant
cargo run --release --locked --offline --bin bench_audio -- --group variable
cargo run --release --locked --offline --bin bench_audio -- --cohort expansion --jobs 4
cargo run --release --locked --offline --bin bench_audio -- bpm-plus-one aleph0 skia --details
cargo run --release --locked --offline --bin bench_audio -- --legacy
cargo run --release --locked --offline --bin bench_audio -- --catalog benchmark/holdout-40/cases.json --auto-range --jobs 4
cargo run --release --locked --offline --bin bench_audio -- --auto-range
```

默认报告分恒速和变速统计通过首数，再列出每首在哪些项目失分。每首需要同时满足三项条件才显示 `PASS`。

- **百分制**。每首的 `Score /100` 是 BPM 正确时长百分比、切点 F1 百分比和拍点 F1 百分比的算术平均。F1 为 `2 × 命中数 / (参考数 + 输出数)`，漏报和多报都会扣分。谱面与输出都没有切点时，切点项给满分。全库与分组对曲目等权平均。
- **BPM**。`BPM correct` 是误差在 1 BPM 以内的时长占比，达到 99% 即通过。计算误差时，将较慢 BPM 乘以最接近的整数，再与较快 BPM 求差。例如 90 和 180 等价，120 和 180 的误差为 60 BPM。
- **切点**。`Cuts hit` 显示命中数和谱面有效切点数，`Extra cuts` 显示程序多报的切点数。匹配要求时间在 ±25 ms 内，且两侧 BPM 的误差都在 1 BPM 内。命中全部且无多报即通过。`-` 表示谱面没有有效切点，程序多报仍计入。纯整数倍切换及同 BPM 的相位锚点由拍点评估。
- **拍点**。`Beats hit` 显示命中数、参考拍数和召回率。`Unmatched output beats` 是程序输出中未能配对的拍数，整段错半拍时也会记在这里。参考拍点与输出拍点各至少 95% 匹配才通过，时间容差为 ±25 ms。整数倍速度区间从密网格取固定相位的子网格，再做一对一匹配。

`--details` 给出 BPM 超差秒数、各段谱面 BPM 和程序在该段中点的 BPM、切点的命中状态及早晚毫秒数，并列出多报切点。`--cohort original` 可单跑原 43 首。`--jobs` 并行分析并保持报告顺序。`--write-predictions DIR` 保存实际 BPM 图和拍点，可用 `--candidate-dir DIR` 复评。`--legacy` 保留历史汇总列。用例读取或计算失败时命令返回错误，评分未过关的曲目仍会正常出现在报告中。

全库基线统一用 60–400 BPM 搜索区间，同时评分谱面上的全部已选区间。σκιά、alive、Aragami 和 Sedap Malam 等保留了低于 60 BPM 的参考事件。可用 `--bpm-min` 和 `--bpm-max` 改搜索范围。独立回归测试检查 σκιά 前 157.439 秒的切点。

## 自动搜索范围

`--auto-range` 输出每首选中的 `BPM search`。它用同一批音频起音比较三档结果。比较时以共用的主 BPM 折叠倍频网格，保留各段输出相位，扣掉随机落点也能获得的分数。每个有足够起音的五秒窗口权重相同。扩大范围需要平均收益超过各窗口差值的标准误。从恒速改判成变速时，主拍网格也要通过同样的对齐检验。选定结果后才与参考谱面评分。

下表是加入规律加速拟合前的 43 首范围对比。[60–400 BPM 全库报告](phase-refit-report.txt)

| 搜索范围 | 整首通过 | 切点命中 | 未匹配输出切点 |
| --- | ---: | ---: | ---: |
| 60–300 BPM | 26/43 | 28/764 | 149 |
| 60–360 BPM | 25/43 | 26/764 | 150 |
| 60–400 BPM | 23/43 | 29/764 | 171 |
| 35–400 BPM | 23/43 | 20/764 | 168 |
| 自动范围 | 26/43 | 33/764 | 157 |

全库自动选择了 39 首 60–300 BPM、3 首 60–400 BPM、1 首 35–400 BPM。逐曲拍点召回的平均值为 90.0%，固定 60–300 和 60–400 BPM 都约为 88.0%。全库拍点通过 31/43，变速曲整首通过仍为 0/16。[自动范围全库报告](auto-range-report.txt)

即使用谱面答案逐首从上述四档中挑切点命中最多的一档，合计也只有 38/764。密集变速还受四拍最短分段限制。主拍相位错开时，细分网格可能仍然对齐，`BPM = BPM + 1` 是已观察到的例子。

在固定 60–400 BPM 下，单独把监控窗从一小节加长到两小节，或把步长从一小节减到半小节，均使 σκιά 从 5/18 降到 0/18。两种改动分别把 M1LLI0N PP 的拍点召回率从 36.6% 提到 59.7% 和 54.6%。监控窗与步长需要按段的起音密度和节拍稳定性选择。

## 规律加速拟合

粗分段提供候选时间区间。在该区间内，用起音对积分拍相的对齐程度，估计每拍的 BPM 增量。比较每一、二、四拍变化一次的整数步进，再用各段 BPM 的拍长积分，恢复切点。整段对齐改善后才替换原分段。边缘用相邻音频验证，最后的步进受可检测起音范围约束。

目前覆盖连续的规律升速。稀疏起音、减速和不等幅跳变仍由通用分段处理。[固定范围全库报告](acceleration-report.txt) · [自动范围全库报告](acceleration-auto-range-report.txt) · [三首逐段报告](acceleration-details.txt)

### 衰减尾段

常规起音选完后，在最后一个强起音之后用短窗重新估计峰值门限。弱起音独立保存。只有既有升速网格已经通过强起音拟合、末端又受起音覆盖限制时，才检查弱起音能否延续同一网格。支持需要覆盖至少一小节并超过网格密度所预期的随机匹配，且比保持末段 BPM 更贴合起音。空出一小节即停止续接。

BPM = BPM + 1 新命中 293–299 BPM 的七个切点，拍点从 401/408 到 408/408。137.034 秒的 300 BPM 切点仍缺少邻近起音支持。[尾段改进逐段对照](weak-tail-details.txt)

### 新增变速曲诊断

| 曲目 | 实测缺口 |
| --- | --- |
| Hole Dwelling | 1.905–28.148 秒的 128 BPM 开头仅有 15 个常规起音，程序全曲采用 193 BPM。用谱面区间做诊断时，独立频谱检测取得 276 个候选并拟合出 63.947 BPM，与区间参考值等价。切点仍需从音频提出。 |
| Waterslide | 尾段 126、114 和 100 BPM 平台分别只有 7、2 和 1 个常规起音。全局加入弱起音的试验仍漏掉三处切点，并多报了 5 处。 |
| Sick Rock Crazy | 已找到第一段变速区，但 32.035 秒的切点晚 187 ms，后续 170 和 180 BPM 平台未分开。167.667 秒起的四个连续切点全部命中。 |
| L-Uxor | 五次增量为 0.33–0.50 BPM，低于当前约 1.6 BPM 的相邻段合并容差。原输出为一段，拍点召回 30.7%。 |

## 参考和音频复现

- BMS 用例以所选难度的 `#BPM`、`#02`、`#03`、`#08` 和 `#09` 建立时间轴。`import_bms.py` 混合原包的 BGM 和键音，输出统一的 44.1 kHz 单声道 WAV，并保留原谱文件名与 SHA-256。Trina 的 `ZM` 在原谱里没有 `#WAV` 定义，按静音处理。脚本需要 Python、NumPy 和 FFmpeg。
- `import_osu.py` 从同一 `.osz` 读取音频和 uninherited timing points，并记录两者 SHA-256。每首 MP3 的时间轴平移记录在 `template_time_shift_ms`。用独立的多频带正谱通量在不同乐段校准该固定量，BPM 和段间时长沿用谱包。
- 参考跟随音频版本。Aleph-0 的慢段按同版 osu! 模板记为 140 BPM，Nhelv 用 BOFU2017 原包重建，BPM 为 175.89。24eeev0-$ 保留官方模板末段的 100 BPM 标法，评分允许整数倍。
- Cytoid 用例使用[本地实曲夹具及配套参考](../tests/fixtures/README.md)。alive 的显式拍点按 `tempo_list` 和每拍 480 ticks 积分，能跨过拍内变速。片尾静音和谱面外区间通过各用例的 `comparison_end` 控制。
- 新音频放在本机各用例目录，沿用仓库的音频忽略规则。恢复用例时，按 `expected.json` 的 `source.archive` 取源包，选 `source.chart`，并用相应导入脚本重建。导入参数见两个脚本的 `--help`。
