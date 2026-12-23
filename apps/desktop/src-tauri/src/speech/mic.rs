//! Convert interleaved WASAPI frames into 20 ms mono blocks without
//! allocating or blocking on the audio callback.
use super::AudioResult;
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;

const HZ: u32 = 16_000;
type Block = [i16; 320];

pub(crate) struct Frames {
    rate: u32,
    channels: usize,
    phase: u32,
    integrated: f32,
    next: usize,
    block: Block,
}
impl Frames {
    pub(crate) fn new(rate: u32, channels: usize) -> AudioResult<Self> {
        if rate < HZ || channels == 0 {
            return Err("麦克风采样率至少需 16 kHz");
        }
        Ok(Self {
            rate,
            channels,
            phase: 0,
            integrated: 0.0,
            next: 0,
            block: [0; 320],
        })
    }
    // One input frame spans HZ ticks, one output sample spans rate ticks.
    // Carry fractional frame area between outputs, including across callbacks.
    pub(crate) fn push<T: SizedSample>(
        &mut self,
        data: &[T],
        mut accept: impl FnMut(Block) -> bool,
    ) -> bool
    where
        f32: FromSample<T>,
    {
        if !data.len().is_multiple_of(self.channels) {
            return false;
        }
        for frame in data.chunks_exact(self.channels) {
            let mono =
                frame.iter().map(|&s| s.to_sample::<f32>()).sum::<f32>() / self.channels as f32;
            let mono = if mono.is_finite() {
                mono.clamp(-1., 1.)
            } else {
                0.
            };
            let left = self.rate - self.phase;
            if left > HZ {
                self.integrated += mono * HZ as f32;
                self.phase += HZ;
                continue;
            }
            let sample = (self.integrated + mono * left as f32) / self.rate as f32;
            self.phase = HZ - left;
            self.integrated = mono * self.phase as f32;
            self.block[self.next] = (sample * 32768.0).round() as i16;
            self.next += 1;
            if self.next == self.block.len() {
                self.next = 0;
                if !accept(self.block) {
                    return false;
                }
            }
        }
        true
    }
}

fn build<T: SizedSample>(
    device: &Device,
    config: &StreamConfig,
    tx: mpsc::Sender<Block>,
    fault: Arc<AtomicBool>,
) -> AudioResult<Stream>
where
    f32: FromSample<T>,
{
    let mut frames = Frames::new(config.sample_rate.0, config.channels as usize)?;
    let fail = fault.clone();
    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                if !frames.push(data, |block| tx.try_send(block).is_ok()) {
                    fault.store(true, Ordering::Release);
                }
            },
            move |_| fail.store(true, Ordering::Release),
            None,
        )
        .map_err(|_| "打开麦克风失败")?;
    stream.play().map_err(|_| "麦克风启动失败")?;
    Ok(stream)
}

pub(super) fn open(tx: mpsc::Sender<Block>, fault: Arc<AtomicBool>) -> AudioResult<Stream> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("未检测到麦克风")?;
    let input = device
        .default_input_config()
        .map_err(|_| "无法读取麦克风")?;
    let config = input.config();
    match input.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, tx, fault),
        SampleFormat::I16 => build::<i16>(&device, &config, tx, fault),
        SampleFormat::I24 => build::<cpal::I24>(&device, &config, tx, fault),
        SampleFormat::I32 => build::<i32>(&device, &config, tx, fault),
        SampleFormat::U16 => build::<u16>(&device, &config, tx, fault),
        _ => Err("不支持此麦克风的格式，请选择 16 位 PCM 或 32 位浮点格式"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stereo_44100_and_48000_produce_exact_20ms_blocks() {
        for rate in [16_000, 22_050, 44_100, 48_000, 96_000] {
            let mut input = Frames::new(rate, 2).unwrap();
            let source = [0.75f32, -0.25].repeat(rate as usize);
            let mut count = 0;
            for slice in source.chunks(194) {
                assert!(input.push(slice, |block| {
                    assert_eq!(block, [8192; 320]);
                    count += 1;
                    true
                }));
            }
            assert_eq!((count, input.phase, input.next), (50, 0, 0));
        }
    }
    #[test]
    fn pcm_preserves_level_and_handles_unsigned_silence() {
        let mut input = Frames::new(48_000, 1).unwrap();
        let mut blocks = Vec::new();
        let mut add = |block| {
            blocks.push(block);
            true
        };
        assert!(input.push(&[32768u16; 960], &mut add));
        assert!(input.push(&[-2156i16; 960], &mut add));
        assert!(input.push(&[i32::MAX; 960], &mut add));
        assert!(input.push(&[f32::NAN; 960], &mut add));
        assert_eq!(blocks, vec![[0; 320], [-2156; 320], [32767; 320], [0; 320]]);
    }
    #[test]
    fn one_bad_buffer_or_congested_queue_stops_the_callback() {
        assert!(Frames::new(8_000, 1).is_err());
        assert!(Frames::new(16_000, 0).is_err());
        let mut input = Frames::new(16_000, 2).unwrap();
        assert!(!input.push(&[1i16; 3], |_| true));
        let mut count = 0;
        assert!(!input.push(&[1i16; 1920], |_| {
            count += 1;
            false
        }));
        assert_eq!(count, 1);
    }
}
