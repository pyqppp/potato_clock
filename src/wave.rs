//! 阶段切换时的全屏彩虹波浪色块动效。

use std::f64::consts::TAU;
use std::io::{self, Write};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FPS: f64 = 60.0;

const ENTER: f64 = 0.72;
const HOLD: f64 = 0.43;
const EXIT: f64 = 0.65;
const TOTAL: f64 = ENTER + HOLD + EXIT;

/// 轻量 xorshift 随机数，避免为动效引入额外依赖。
struct Rng(u64);

impl Rng {
    fn seeded(seed: u64) -> Self {
        Self((seed ^ 0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, min: f64, max: f64) -> f64 {
        min + (max - min) * self.unit()
    }
}

#[derive(Clone)]
struct Block {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    delay_jitter: f64,
    hue_jitter: f64,
    sat_jitter: f64,
    light_jitter: f64,
    pulse_phase: f64,
}

struct Mosaic {
    blocks: Vec<Block>,
    rows: Vec<Vec<usize>>,
}

fn build_mosaic(width: usize, height: usize, rng: &mut Rng) -> Mosaic {
    let mut blocks = Vec::new();
    let mut rows = vec![Vec::new(); height];
    let mut y = 0;
    while y < height {
        let remain_h = height - y;
        let bh = if remain_h >= 2 && rng.unit() < 0.25 {
            2
        } else {
            1
        };
        let mut x = 0;
        while x < width {
            let remain_w = width - x;
            let bw = if remain_w <= 3 {
                remain_w
            } else {
                let max_w = remain_w.min(6);
                let mut candidate = 3 + (rng.unit() * (max_w - 2) as f64) as usize;
                // 避免剩下一个 1 列的细碎色块。
                if remain_w - candidate == 1 {
                    if candidate > 3 {
                        candidate -= 1;
                    } else {
                        candidate += 1;
                    }
                }
                candidate.min(remain_w)
            };

            let index = blocks.len();
            blocks.push(Block {
                x,
                y,
                w: bw,
                h: bh,
                delay_jitter: rng.range(-1.0, 1.0),
                hue_jitter: rng.range(-1.0, 1.0),
                sat_jitter: rng.range(-1.0, 1.0),
                light_jitter: rng.range(-1.0, 1.0),
                pulse_phase: rng.range(0.0, TAU),
            });
            for row in rows.iter_mut().skip(y).take(bh) {
                row.push(index);
            }
            x += bw;
        }
        y += bh;
    }
    Mosaic { blocks, rows }
}

fn hsl_to_rgb(hue: f64, sat: f64, light: f64) -> (u8, u8, u8) {
    let h = hue.rem_euclid(1.0) * 6.0;
    let sector = h.floor() as i32;
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * sat;
    let x = chroma * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match sector.rem_euclid(6) {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = light - chroma * 0.5;
    (
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn blend_to_white(rgb: (u8, u8, u8), amount: f64) -> (u8, u8, u8) {
    let t = amount.clamp(0.0, 1.0);
    let mix = |c: u8| (c as f64 + (255.0 - c as f64) * t).round() as u8;
    (mix(rgb.0), mix(rgb.1), mix(rgb.2))
}

fn scale_rgb(rgb: (u8, u8, u8), factor: f64) -> (u8, u8, u8) {
    let f = factor.clamp(0.0, 1.0);
    (
        (rgb.0 as f64 * f).round() as u8,
        (rgb.1 as f64 * f).round() as u8,
        (rgb.2 as f64 * f).round() as u8,
    )
}

/// 把一屏内容铺到终端上；每行用绝对定位，避免最后一行触发滚动。
fn draw_backdrop(out: &mut String, lines: &[String], height: usize, clear: bool) {
    if clear {
        out.push_str("\x1b[2J");
    }
    for row in 0..height {
        out.push_str(&format!("\x1b[{};1H", row + 1));
        if let Some(line) = lines.get(row) {
            out.push_str(line);
        }
        out.push_str("\x1b[0m\x1b[K");
    }
}

fn overlay_blocks(out: &mut String, mosaic: &Mosaic, colors: &[Option<(u8, u8, u8)>]) {
    for (row, row_blocks) in mosaic.rows.iter().enumerate() {
        for &index in row_blocks {
            let Some((r, g, b)) = colors[index] else {
                continue;
            };
            let block = &mosaic.blocks[index];
            out.push_str(&format!(
                "\x1b[{};{}H\x1b[48;2;{};{};{}m",
                row + 1,
                block.x + 1,
                r,
                g,
                b
            ));
            for _ in 0..block.w {
                out.push(' ');
            }
        }
    }
    out.push_str("\x1b[0m");
}

/// 播放一次阶段切换动画：旧界面被彩虹色块从左上到右下覆盖，
/// 流动片刻后再从左上到右下退场，露出新界面。
pub fn play(
    width: usize,
    height: usize,
    old_lines: &[String],
    new_lines: &[String],
) -> io::Result<()> {
    let width = width.max(4);
    let height = height.max(2);
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let mut rng = Rng::seeded(seed);
    let mosaic = build_mosaic(width, height, &mut rng);

    let start = Instant::now();
    let frame_time = Duration::from_secs_f64(1.0 / FPS);
    let mut entered = false;

    loop {
        let frame_start = Instant::now();
        let t = start.elapsed().as_secs_f64();
        if t >= TOTAL {
            break;
        }
        let elapsed = t;
        let entering = t < ENTER;
        let exiting = t >= ENTER + HOLD;
        let front_in = if entering {
            -0.08 + 1.18 * (t / ENTER)
        } else {
            2.0
        };
        let front_out = if exiting {
            -0.08 + 1.18 * ((t - ENTER - HOLD) / EXIT)
        } else {
            -1.0
        };

        let mut colors: Vec<Option<(u8, u8, u8)>> = vec![None; mosaic.blocks.len()];
        for (index, b) in mosaic.blocks.iter().enumerate() {
            let u = (b.x as f64 + b.w as f64 * 0.5) / width as f64;
            let v = (b.y as f64 + b.h as f64 * 0.5) / height as f64;

            // 从左上到右下的对角波前，叠加轻微横向起伏和逐块随机延迟。
            let front_wiggle = ((u - v) * 5.5 + elapsed * 1.8).sin();
            let p = (u + v) * 0.5 + front_wiggle * 0.018 + b.delay_jitter * 0.035;

            if entering && p > front_in {
                continue;
            }
            if exiting && p <= front_out {
                continue;
            }

            // 整体是沿对角线流动的彩虹带，再叠加较克制的横向波纹与逐块色相抖动。
            let wave = ((u - v) * 4.8 + elapsed * 2.2).sin();
            let hue = (0.85 * (u + v) + 0.06 * wave - elapsed * 0.38 + b.hue_jitter * 0.03)
                .rem_euclid(1.0);
            // 柔和糖果/粉彩色系，贴合主界面的暖橙、薄荷青与薰衣草紫，降低对比度。
            let sat = (0.58 + 0.08 * b.sat_jitter).clamp(0.48, 0.68);
            let light =
                (0.76 + 0.04 * b.light_jitter + 0.018 * (elapsed * 4.2 + b.pulse_phase).sin())
                    .clamp(0.70, 0.82);

            let mut rgb = hsl_to_rgb(hue, sat, light);
            if entering {
                let dist = front_in - p;
                let crest = (1.0 - dist / 0.09).clamp(0.0, 1.0);
                rgb = blend_to_white(rgb, crest * 0.55);
            }
            if exiting {
                let dist = p - front_out;
                let fade = (dist / 0.07).clamp(0.0, 1.0);
                rgb = scale_rgb(rgb, 0.35 + 0.65 * fade);
            }
            colors[index] = Some(rgb);
        }

        let mut out = String::with_capacity(width * height * 24);
        if exiting {
            // 退场时每帧重画新界面，色块消失的位置便露出新界面。
            draw_backdrop(&mut out, new_lines, height, false);
        } else if !entered {
            draw_backdrop(&mut out, old_lines, height, true);
            entered = true;
        }
        overlay_blocks(&mut out, &mosaic, &colors);

        let mut stdout = io::stdout().lock();
        stdout.write_all(out.as_bytes())?;
        stdout.flush()?;

        if let Some(rest) = frame_time.checked_sub(frame_start.elapsed()) {
            thread::sleep(rest);
        }
    }
    Ok(())
}
