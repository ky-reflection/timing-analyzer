# 实曲回归测试夹具

本目录存放 4 首实曲回归测试的参考数据（`expected.json`，单位均为秒）。出于版权考虑，公开仓库不包含音频和原始谱面文件；将对应版本的音频放入各自目录后，即可在本地运行实曲回归测试。

## 运行方式

放好 4 份音频后，在仓库根目录运行：

```bash
cargo test --locked --release --test real_audio -- --ignored
```

也可以直接用 CLI 单独分析某一首：

```bash
cargo run --locked --release -- tests/fixtures/skia/audio.wav --pretty --verbose
cargo run --locked --release -- tests/fixtures/aleph0/audio.mp3 --bpm-min 35 --bpm-max 400 --pretty
```

## 曲目列表

| 目录 | 曲目 | 类型 | 谱面 offset（秒） | 主 BPM | 参考来源 |
| --- | --- | --- | ---: | ---: | --- |
| `skia/` | σκιά | 多段变速 + 尾段渐慢 | `0` | `190` | Cytoid 谱面与对应 WAV 音轨 |
| `shirohitorisama/` | シロヒトリサマ | 恒速 | `0` | `220` | Cytoid 谱包（`cht.shirohitorisama.cytoidlevel`） |
| `alive/` | alive | 恒速 | `0` | `130` | Cytoid 谱包（`cht.alive.cytoidlevel`，已清洗演出扫线事件） |
| `aleph0/` | Aleph-0 | 逐拍阶梯加速 | `6.745` | `250` | [osu! Featured Artist 谱包](https://assets.ppy.sh/artists/73/osz/LeaF%20-%20Aleph-0.osz) |

## 用例说明

### `skia/`（σκιά）

高难度变速用例（注：Cytoid 谱面中的 `page` 长度只控制扫线分组，不属于变速）。

- `0–81 s`：190 BPM
- `81.16 s`：200 → `84.16 s`：210 → `87.02 s`：回到 190（持续约 6 s 的短偏离）
- `111.65 s`：200 → `114.05 s`：205 → `116.39 s`：210（长平台）
- `140.39 s` 起：215 → 220 → 225 → 230，并于 `149.54 s` 回到 190
- `157.44 s` 起：170 → … → 20 连续渐慢（单段短于 4 拍的默认最小段长，回归测试只断言此前的平台切点）

### `shirohitorisama/`（シロヒトリサマ）

恒速 220 BPM。原谱 `tempo_list` 包含多条重复的 220 BPM 事件，属于同速锚点而非变速。

### `alive/`（alive）

恒速 130 BPM。原 Cytoid 谱面在 `75.231–76.154 s` 包含 16 条每条约 58 ms 的扫线缓动事件，经核查该窗口内无任何可击打音符且总时长精确等于 2.000 拍（`0.00 ms` 相位偏移），属于纯视觉演出效果；`expected.json` 已清洗为单段 130 BPM。

### `aleph0/`（Aleph-0）

音频与 156 个参考时间点来自同一份 osu! Featured Artist 谱包，参考时间统一加 55 ms 以对齐解码后的 MP3 起音。osu! 模板将慢段记为 140 BPM（[LeaF BOFU 原谱](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=110&num=498)采用 35 BPM）；加速段从 250 BPM 起逐拍加 1 直到 400 BPM，随后回到 250 BPM。

回归测试评估 `6.745–124.000 s`，校验加速结束后的 250 BPM 平台切点与整段拍点召回率：

```bash
cargo test --locked --release --test real_audio aleph0 -- --ignored --nocapture
```
