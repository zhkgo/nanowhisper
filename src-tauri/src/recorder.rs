use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat};
use std::io::Cursor;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use tauri::{AppHandle, Emitter};

// Trim first 200ms to remove start sound that may be recorded through system audio loopback
const TRIM_START_MS: u32 = 200;
// Minimum audio duration (ms) to be considered valid (not silent)
const MIN_DURATION_MS: u32 = 300;
// RMS threshold below which audio is considered silent
const SILENCE_RMS_THRESHOLD: f32 = 0.008;

pub struct RecordedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

enum Cmd {
    Snapshot(mpsc::Sender<RecordedAudio>),
    Stop(mpsc::Sender<RecordedAudio>),
    Cancel,
}

pub struct AudioRecorder {
    cmd_tx: Mutex<Option<mpsc::Sender<Cmd>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    is_recording: Arc<Mutex<bool>>,
}

impl AudioRecorder {
    pub fn new() -> Self {
        Self {
            cmd_tx: Mutex::new(None),
            worker: Mutex::new(None),
            is_recording: Arc::new(Mutex::new(false)),
        }
    }

    pub fn is_recording(&self) -> bool {
        *self.is_recording.lock().unwrap()
    }

    pub fn start(&self, app_handle: AppHandle) -> Result<()> {
        if self.is_recording() {
            return Ok(());
        }

        // Check device availability BEFORE spawning thread and setting is_recording
        let host = cpal::default_host();
        let device = host.default_input_device()
            .context("没有可用的麦克风设备，请连接麦克风后重试")?;
        
        // Verify we can get the device config
        let _config = device.default_input_config()
            .context("无法获取麦克风配置，请检查麦克风设置")?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
        let is_recording = self.is_recording.clone();

        // Mark as recording AFTER device check passes
        *is_recording.lock().unwrap() = true;

        // Build stream on worker thread so Stream doesn't need Send
        let worker = thread::spawn(move || {
            let host = cpal::default_host();
            let device = match host.default_input_device() {
                Some(d) => d,
                None => {
                    log::error!("No input device available");
                    *is_recording.lock().unwrap() = false;
                    return;
                }
            };
            let config = match device.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    log::error!("Failed to get input config: {}", e);
                    *is_recording.lock().unwrap() = false;
                    return;
                }
            };
            let sample_rate = config.sample_rate().0;
            let channels = config.channels() as usize;

            let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>();

            let stream = match config.sample_format() {
                SampleFormat::F32 => {
                    build_stream::<f32>(&device, &config.into(), audio_tx, channels)
                }
                SampleFormat::I16 => {
                    build_stream::<i16>(&device, &config.into(), audio_tx, channels)
                }
                SampleFormat::I32 => {
                    build_stream::<i32>(&device, &config.into(), audio_tx, channels)
                }
                SampleFormat::U16 => {
                    build_stream::<u16>(&device, &config.into(), audio_tx, channels)
                }
                _ => {
                    log::error!("Unsupported sample format");
                    *is_recording.lock().unwrap() = false;
                    return;
                }
            };
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    log::error!("Failed to build stream: {}", e);
                    *is_recording.lock().unwrap() = false;
                    return;
                }
            };
            if let Err(e) = stream.play() {
                log::error!("Failed to play stream: {}", e);
                *is_recording.lock().unwrap() = false;
                return;
            }

            let mut buffer: Vec<f32> = Vec::new();

            let drain_audio =
                |audio_rx: &mpsc::Receiver<Vec<f32>>,
                 buffer: &mut Vec<f32>,
                 app_handle: &AppHandle| {
                    while let Ok(chunk) = audio_rx.try_recv() {
                        buffer.extend_from_slice(&chunk);

                        if buffer.len() % 512 < chunk.len() {
                            let recent = &buffer[buffer.len().saturating_sub(512)..];
                            let rms = (recent.iter().map(|s| s * s).sum::<f32>()
                                / recent.len() as f32)
                                .sqrt();
                            let _ = app_handle.emit("audio-level", rms.min(1.0));
                        }
                    }
                };

            loop {
                // Drain audio data
                drain_audio(&audio_rx, &mut buffer, &app_handle);

                // Check commands (blocking with timeout instead of polling)
                match cmd_rx.recv_timeout(std::time::Duration::from_millis(5)) {
                    Ok(Cmd::Snapshot(reply)) => {
                        // Return a copy of everything recorded so far without stopping
                        // the stream. Live transcription uses cumulative audio so each
                        // response has enough context to revise the previous result.
                        drain_audio(&audio_rx, &mut buffer, &app_handle);
                        let _ = reply.send(trimmed_audio(&buffer, sample_rate));
                    }
                    Ok(Cmd::Stop(reply)) => {
                        // Drain remaining audio before returning
                        drain_audio(&audio_rx, &mut buffer, &app_handle);
                        *is_recording.lock().unwrap() = false;
                        
                        let _ = reply.send(trimmed_audio(&buffer, sample_rate));
                        break;
                    }
                    Ok(Cmd::Cancel) => {
                        *is_recording.lock().unwrap() = false;
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }

            drop(stream);
        });

        *self.cmd_tx.lock().unwrap() = Some(cmd_tx);
        *self.worker.lock().unwrap() = Some(worker);
        Ok(())
    }

    pub fn stop(&self) -> Result<RecordedAudio> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_cmd(Cmd::Stop(reply_tx));
        let audio = reply_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .context("Timeout waiting for audio data")?;
        self.join_worker();
        Ok(audio)
    }

    /// Copy all audio captured so far while leaving the microphone stream active.
    pub fn snapshot(&self) -> Result<RecordedAudio> {
        if !self.is_recording() {
            anyhow::bail!("Recording is not active");
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send_cmd(Cmd::Snapshot(reply_tx));
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .context("Timeout waiting for audio snapshot")
    }

    pub fn cancel(&self) {
        self.send_cmd(Cmd::Cancel);
        self.join_worker();
    }

    fn send_cmd(&self, cmd: Cmd) {
        if let Some(tx) = self.cmd_tx.lock().unwrap().as_ref() {
            let _ = tx.send(cmd);
        }
    }

    fn join_worker(&self) {
        if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
        *self.cmd_tx.lock().unwrap() = None;
    }
}

fn trimmed_audio(buffer: &[f32], sample_rate: u32) -> RecordedAudio {
    // Trim the start sound from both live snapshots and the final recording.
    let trim_samples = (sample_rate * TRIM_START_MS / 1000) as usize;
    let samples = if buffer.len() > trim_samples {
        buffer[trim_samples..].to_vec()
    } else {
        buffer.to_vec()
    };
    RecordedAudio {
        samples,
        sample_rate,
    }
}

fn build_stream<T: Sample + cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    tx: mpsc::Sender<Vec<f32>>,
    channels: usize,
) -> Result<cpal::Stream> {
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut mono = Vec::with_capacity(data.len() / channels);
            if channels == 1 {
                mono.extend(data.iter().map(|s| s.to_float_sample().to_sample::<f32>()));
            } else {
                for frame in data.chunks_exact(channels) {
                    let sum: f32 = frame
                        .iter()
                        .map(|s| s.to_float_sample().to_sample::<f32>())
                        .sum();
                    mono.push(sum / channels as f32);
                }
            }
            let _ = tx.send(mono);
        },
        |err| {
            log::error!("Audio stream error: {}", err);
        },
        None,
    )?;
    Ok(stream)
}

pub fn encode_wav(audio: &RecordedAudio) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: audio.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)?;
        for &sample in &audio.samples {
            let s = (sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
            writer.write_sample(s)?;
        }
        writer.finalize()?;
    }
    Ok(cursor.into_inner())
}

/// Check if audio has meaningful content (not just silence/noise).
/// Returns true if the audio should be transcribed.
pub fn is_audio_valid(audio: &RecordedAudio) -> bool {
    // Check minimum duration
    let duration_ms = (audio.samples.len() as u64 * 1000) / audio.sample_rate as u64;
    if duration_ms < MIN_DURATION_MS as u64 {
        log::info!("Audio too short: {}ms (min: {}ms)", duration_ms, MIN_DURATION_MS);
        return false;
    }
    
    // Calculate RMS of the entire audio
    if audio.samples.is_empty() {
        return false;
    }
    let sum_sq: f32 = audio.samples.iter().map(|s| s * s).sum();
    let rms = (sum_sq / audio.samples.len() as f32).sqrt();
    
    if rms < SILENCE_RMS_THRESHOLD {
        log::info!("Audio is silent: RMS={:.4} (threshold: {})", rms, SILENCE_RMS_THRESHOLD);
        return false;
    }
    
    true
}
