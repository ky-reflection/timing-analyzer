# 实曲测试夹具

`expected.json` 保存评分所需的参考时间点（秒）与 BPM。请将相同版本的音频按下表放入对应目录。公开仓库附带参考数据，实曲音轨和原始谱面文件留在本地。

准备四份文件后，从仓库根目录运行实曲回归。

```bash
cargo test --locked --release --test real_audio -- --ignored
```

也可以单独分析任意一份。

```bash
cargo run --locked --release -- tests/fixtures/skia/audio.wav --pretty --verbose
cargo run --locked --release -- tests/fixtures/aleph0/audio.mp3 --bpm-min 35 --bpm-max 400 --pretty
```

| 目录 | 曲目 | 类型 | 谱面 offset | 主 BPM | 来源 |
| --- | --- | --- | ---: | ---: | --- |
| `skia/` | σκιά | 变速 | 0 | 190 | `8.wav` + `sample_σκιά.json` |
| `shirohitorisama/` | シロヒトリサマ | 恒定 | 0 | 220 | `cht.shirohitorisama.cytoidlevel` |
| `alive/` | alive | 恒定（中间 0.9s rit） | 0 | 130 | `cht.alive.cytoidlevel` |
| `aleph0/` | Aleph-0 | 逐拍加速 | 6.745 | 250 | osu! Featured Artist 谱包 |

## skia

难例。page 长度是扫键分组，不是变速。

- 0–81s：190
- 81.16：200 → 84.16：210 → 87.02：回到 190（约 6s）
- 111.65：200 → 114.05：205 → 116.39：210（长平台）
- 140.39 起 215→220→225→230，149.54 回到 190
- 157.44 起 rit 170→20（短于 `min_segment_beats`）

## shirohitorisama

恒定 220。谱面 `tempo_list` 有重复事件，BPM 相同，不是变速。

## alive

主 130。仅 75.23–76.15s 有 rit/stop，不足 1 小节。V1 应判成恒定 130。

## aleph0

音频和 156 个参考时间点来自同一份 [osu! Featured Artist 谱包](https://assets.ppy.sh/artists/73/osz/LeaF%20-%20Aleph-0.osz)。参考时间点统一加 55 ms，以本项目解码后 MP3 的起音对齐。osu! 谱包把慢段记为 140 BPM，LeaF 的 BOFU 原谱采用 35 BPM。加速段从 250 开始逐拍升到 400 BPM，然后回到 250 BPM。[LeaF 原谱发布页](https://manbow.nothing.sh/event/event.cgi?action=More_def&event=110&num=498)

测试评估 6.745–124.000 秒，断言加速后的 250 BPM 平台，并打印整个参考区间的拍点召回。可用以下命令查看结果。

```bash
cargo test --locked --release --test real_audio aleph0 -- --ignored --nocapture
```
