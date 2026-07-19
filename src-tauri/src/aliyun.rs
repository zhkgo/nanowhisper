//! Aliyun Model Studio real-time ASR WebSocket client.
//!
//! The service uses a small event protocol: run-task, binary PCM frames, and
//! finish-task.  Keeping the socket here lets the recorder stream audio while
//! the rest of NanoWhisper continues to use the existing HTTP providers.

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

use crate::recorder::{AudioRecorder, RecordedAudio};
use crate::settings::AppSettings;

const AUDIO_CHUNK_MS: u64 = 100;
const DEFAULT_ENDPOINT_REGION: &str = "cn-beijing";

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

enum StreamCommand {
    Finish(RecordedAudio),
    Cancel,
}

struct ActiveStream {
    command_tx: mpsc::UnboundedSender<StreamCommand>,
    result_rx: Option<oneshot::Receiver<Result<String>>>,
}

/// Tauri-managed state for the one active Aliyun recognition task.
pub struct AliyunStreamState {
    active: Mutex<Option<ActiveStream>>,
}

impl Default for AliyunStreamState {
    fn default() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }
}

impl AliyunStreamState {
    pub fn start(
        &self,
        app_handle: &AppHandle,
        recorder: Arc<AudioRecorder>,
        settings: AppSettings,
    ) -> Result<()> {
        if settings.aliyun_api_key.trim().is_empty() {
            anyhow::bail!("请先填写阿里云 API Key");
        }
        if settings.aliyun_workspace_id.trim().is_empty() {
            anyhow::bail!("请先填写阿里云 Workspace ID");
        }

        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (result_tx, result_rx) = oneshot::channel();
        let handle = app_handle.clone();

        let mut active = self.active.lock().unwrap();
        if let Some(previous) = active.take() {
            let _ = previous.command_tx.send(StreamCommand::Cancel);
        }
        *active = Some(ActiveStream {
            command_tx,
            result_rx: Some(result_rx),
        });
        drop(active);

        // start_recording is invoked from a native OS thread, so tokio::spawn
        // would panic because that thread has no entered Tokio runtime. Tauri's
        // runtime handle is safe to call from any thread.
        tauri::async_runtime::spawn(async move {
            let result = run_live_stream(handle, recorder, settings, command_rx).await;
            let _ = result_tx.send(result);
        });
        Ok(())
    }

    /// Stop the socket after the recorder has returned its final audio.
    pub fn stop(&self, audio: &RecordedAudio) -> Option<oneshot::Receiver<Result<String>>> {
        let active = self.active.lock().unwrap().take()?;
        let _ = active.command_tx.send(StreamCommand::Finish(RecordedAudio {
            samples: audio.samples.clone(),
            sample_rate: audio.sample_rate,
        }));
        active.result_rx
    }

    pub fn cancel(&self) {
        if let Some(active) = self.active.lock().unwrap().take() {
            let _ = active.command_tx.send(StreamCommand::Cancel);
        }
    }
}

fn endpoint(workspace_id: &str) -> String {
    format!(
        "wss://{}.{}.maas.aliyuncs.com/api-ws/v1/inference",
        workspace_id.trim(),
        DEFAULT_ENDPOINT_REGION
    )
}

async fn connect(api_key: &str, workspace_id: &str) -> Result<Socket> {
    // Start from tungstenite's generated client request so the mandatory
    // Sec-WebSocket-Key/Version/Upgrade headers are present. Building a raw
    // Request from scratch omits Sec-WebSocket-Key and Aliyun rejects it.
    let mut request = endpoint(workspace_id)
        .into_client_request()
        .context("构造阿里云 WebSocket 请求失败")?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", api_key.trim()).parse().context("API Key 无效")?,
    );
    request.headers_mut().insert(
        "X-DashScope-WorkSpace",
        workspace_id.trim().parse().context("Workspace ID 无效")?,
    );
    request.headers_mut().insert(
        "User-Agent",
        "NanoWhisper".parse().context("User-Agent 无效")?,
    );
    let (socket, _) = connect_async(request).await.map_err(|error| match error {
        WebSocketError::Http(response) => anyhow::anyhow!(
            "阿里云 WebSocket 握手失败：HTTP {}（endpoint: {}）。请检查 API Key、Workspace ID、地域和模型权限",
            response.status(),
            endpoint(workspace_id)
        ),
        other => anyhow::anyhow!(
            "连接阿里云 WebSocket 失败：{}（endpoint: {}）",
            other,
            endpoint(workspace_id)
        ),
    })?;
    Ok(socket)
}

fn run_task_message(
    model: &str,
    sample_rate: u32,
    format: &str,
    language: &str,
    vocabulary: &str,
) -> Message {
    let mut parameters = json!({
        "format": format,
        "sample_rate": sample_rate,
        "semantic_punctuation_enabled": true,
        "heartbeat": true,
    });
    if language != "auto" && !language.is_empty() {
        parameters["language_hints"] = json!([language]);
    }

    let mut input = json!({});
    if !model.starts_with("paraformer") && !vocabulary.trim().is_empty() {
        input["context"] = json!([{
            "role": "user",
            "content": [{ "type": "input_text", "text": vocabulary.trim() }]
        }]);
    }
    if model.starts_with("paraformer") {
        parameters["punctuation_prediction_enabled"] = json!(true);
    }

    Message::Text(
        json!({
            "header": {
                "action": "run-task",
                "task_id": Uuid::new_v4().to_string(),
                "streaming": "duplex"
            },
            "payload": {
                "task_group": "audio",
                "task": "asr",
                "function": "recognition",
                "model": model,
                "parameters": parameters,
                "input": input
            }
        })
        .to_string()
        .into(),
    )
}

fn finish_task_message(task_id: &str) -> Message {
    Message::Text(
        json!({
            "header": { "action": "finish-task", "task_id": task_id, "streaming": "duplex" },
            "payload": { "input": {} }
        })
        .to_string()
        .into(),
    )
}

fn task_id_from_run(message: &Message) -> Result<String> {
    let text = message.to_text().context("阿里云 run-task 消息编码失败")?;
    let value: Value = serde_json::from_str(text).context("阿里云 run-task 消息解析失败")?;
    value["header"]["task_id"]
        .as_str()
        .map(str::to_owned)
        .context("阿里云任务 ID 缺失")
}

fn event(value: &Value) -> Option<&str> {
    value["header"]["event"].as_str()
}

fn append_text(committed: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !committed.is_empty() {
        let left = committed.chars().last().unwrap_or(' ');
        let right = text.chars().next().unwrap_or(' ');
        if left.is_ascii_alphanumeric() && right.is_ascii_alphanumeric() {
            committed.push(' ');
        }
    }
    committed.push_str(text);
}

fn process_result(
    value: &Value,
    committed: &mut String,
    partial: &mut String,
    last_final: &mut Option<String>,
) -> bool {
    let sentence = &value["payload"]["output"]["sentence"];
    if sentence["heartbeat"].as_bool().unwrap_or(false) {
        return false;
    }
    let text = sentence["text"].as_str().unwrap_or_default().trim();
    if text.is_empty() {
        return false;
    }
    let final_result = sentence["sentence_end"].as_bool().unwrap_or(false);
    if final_result {
        if last_final.as_deref() != Some(text) {
            append_text(committed, text);
            *last_final = Some(text.to_owned());
        }
        partial.clear();
    } else {
        *partial = text.to_owned();
    }
    true
}

fn display_text(committed: &str, partial: &str) -> String {
    if partial.is_empty() {
        committed.to_owned()
    } else if committed.is_empty() {
        partial.to_owned()
    } else {
        format!("{}{}", committed, partial)
    }
}

fn pcm16(samples: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        bytes
            .extend_from_slice(&((sample * 32767.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    bytes
}

fn resample_to_16k(samples: &[f32], source_rate: u32) -> Vec<u8> {
    if source_rate == 16_000 {
        return pcm16(samples);
    }
    if samples.is_empty() || source_rate == 0 {
        return Vec::new();
    }
    let output_len = ((samples.len() as u64 * 16_000) / source_rate as u64) as usize;
    let mut output = Vec::with_capacity(output_len * 2);
    for i in 0..output_len {
        let position = i as f64 * source_rate as f64 / 16_000.0;
        let index = position.floor() as usize;
        let fraction = (position - index as f64) as f32;
        let a = samples[index.min(samples.len() - 1)];
        let b = samples[(index + 1).min(samples.len() - 1)];
        let value = a + (b - a) * fraction;
        output
            .extend_from_slice(&((value * 32767.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    output
}

async fn run_live_stream(
    app_handle: AppHandle,
    recorder: Arc<AudioRecorder>,
    settings: AppSettings,
    mut commands: mpsc::UnboundedReceiver<StreamCommand>,
) -> Result<String> {
    let mut socket = connect(&settings.aliyun_api_key, &settings.aliyun_workspace_id).await?;
    let run = run_task_message(
        &settings.model,
        16_000,
        "pcm",
        &settings.language,
        &settings.custom_vocabulary,
    );
    let task_id = task_id_from_run(&run)?;
    socket.send(run).await.context("发送阿里云 run-task 失败")?;

    let mut started = false;
    let mut finishing = false;
    let mut sent_samples = 0usize;
    let mut committed = String::new();
    let mut partial = String::new();
    let mut last_final = None;
    let mut interval = tokio::time::interval(Duration::from_millis(AUDIO_CHUNK_MS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            command = commands.recv(), if !finishing => {
                match command {
                    Some(StreamCommand::Finish(audio)) => {
                        if started {
                            if audio.samples.len() > sent_samples {
                                let chunk = resample_to_16k(&audio.samples[sent_samples..], audio.sample_rate);
                                if !chunk.is_empty() { socket.send(Message::Binary(chunk.into())).await?; }
                            }
                            socket.send(finish_task_message(&task_id)).await.context("发送阿里云 finish-task 失败")?;
                            finishing = true;
                        } else {
                            return Err(anyhow::anyhow!("阿里云实时识别任务尚未启动"));
                        }
                    }
                    Some(StreamCommand::Cancel) | None => return Err(anyhow::anyhow!("录音已取消")),
                }
            }
            _ = interval.tick(), if started && !finishing => {
                if let Ok(audio) = recorder.snapshot() {
                    if audio.samples.len() > sent_samples {
                        let chunk = resample_to_16k(&audio.samples[sent_samples..], audio.sample_rate);
                        sent_samples = audio.samples.len();
                        if !chunk.is_empty() { socket.send(Message::Binary(chunk.into())).await?; }
                    }
                }
            }
            message = socket.next() => {
                let message = message.context("阿里云 WebSocket 已断开")??;
                match message {
                    Message::Text(text) => {
                        let value: Value = serde_json::from_str(&text).context("解析阿里云事件失败")?;
                        match event(&value) {
                            Some("task-started") => started = true,
                            Some("result-generated") => {
                                if process_result(&value, &mut committed, &mut partial, &mut last_final) {
                                    let text = display_text(&committed, &partial);
                                    if !text.is_empty() { let _ = app_handle.emit("live-transcription", text); }
                                }
                            }
                            Some("task-finished") => {
                                let text = display_text(&committed, &partial).trim().to_owned();
                                return if text.is_empty() { Err(anyhow::anyhow!("阿里云未返回识别文本")) } else { Ok(text) };
                            }
                            Some("task-failed") => {
                                let code = value["header"]["error_code"].as_str().unwrap_or("unknown");
                                let error = value["header"]["error_message"].as_str().unwrap_or("阿里云识别任务失败");
                                return Err(anyhow::anyhow!("阿里云识别失败 [{}]: {}", code, error));
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(payload) => { socket.send(Message::Pong(payload)).await?; }
                    Message::Close(_) => return Err(anyhow::anyhow!("阿里云 WebSocket 已关闭")),
                    _ => {}
                }
            }
        }
    }
}

async fn finish_validation_task(mut socket: Socket, task_id: String) -> Result<()> {
    // A task-started event proves the handshake, but Aliyun still requires at
    // least one binary audio frame before finish-task. Send 500ms of valid
    // mono PCM tone so the service does not classify an all-zero frame as
    // EmptyAudio. This is only a connection check; no transcript is used.
    let mut probe_audio = Vec::with_capacity(16_000);
    for sample_index in 0..8_000 {
        let phase = sample_index as f32 * std::f32::consts::TAU * 440.0 / 16_000.0;
        let sample = (phase.sin() * 0.08 * i16::MAX as f32) as i16;
        probe_audio.extend_from_slice(&sample.to_le_bytes());
    }
    socket
        .send(Message::Binary(probe_audio.into()))
        .await
        .context("发送阿里云连接测试音频失败")?;
    socket.send(finish_task_message(&task_id)).await?;
    while let Some(message) = socket.next().await {
        let message = message?;
        if let Message::Text(text) = message {
            let value: Value = serde_json::from_str(&text)?;
            match event(&value) {
                Some("task-finished") => return Ok(()),
                Some("task-failed") => anyhow::bail!(
                    "阿里云任务失败 [{}]: {}",
                    value["header"]["error_code"].as_str().unwrap_or("unknown"),
                    value["header"]["error_message"].as_str().unwrap_or("未知错误")
                ),
                _ => {}
            }
        }
    }
    anyhow::bail!("阿里云 WebSocket 在任务结束前断开")
}

pub async fn validate_api_key(api_key: &str, workspace_id: &str, model: &str) -> Result<()> {
    if api_key.trim().is_empty() {
        anyhow::bail!("请填写阿里云 API Key");
    }
    if workspace_id.trim().is_empty() {
        anyhow::bail!("请填写阿里云 Workspace ID");
    }
    let mut socket = connect(api_key, workspace_id).await?;
    let run = run_task_message(model, 16_000, "pcm", "auto", "");
    let task_id = task_id_from_run(&run)?;
    socket.send(run).await?;
    while let Some(message) = socket.next().await {
        let message = message?;
        if let Message::Text(text) = message {
            let value: Value = serde_json::from_str(&text)?;
            match event(&value) {
                Some("task-started") => return finish_validation_task(socket, task_id).await,
                Some("task-failed") => anyhow::bail!(
                    "阿里云任务失败 [{}]: {}",
                    value["header"]["error_code"].as_str().unwrap_or("unknown"),
                    value["header"]["error_message"].as_str().unwrap_or("未知错误")
                ),
                _ => {}
            }
        }
    }
    anyhow::bail!("阿里云未返回 task-started")
}

/// Retry a saved WAV using the same WebSocket protocol.
pub async fn transcribe_wav(
    api_key: &str,
    workspace_id: &str,
    model: &str,
    wav_data: Vec<u8>,
    language: &str,
) -> Result<String> {
    let mut socket = connect(api_key, workspace_id).await?;
    let sample_rate = hound::WavReader::new(std::io::Cursor::new(&wav_data))
        .map(|r| r.spec().sample_rate)
        .unwrap_or(16_000);
    let run = run_task_message(model, sample_rate, "wav", language, "");
    let task_id = task_id_from_run(&run)?;
    socket.send(run).await?;
    let mut committed = String::new();
    let mut partial = String::new();
    let mut last_final = None;
    let mut started = false;
    while let Some(message) = socket.next().await {
        let message = message?;
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text)?;
                match event(&value) {
                    Some("task-started") => {
                        started = true;
                        for chunk in wav_data.chunks(64 * 1024) {
                            socket.send(Message::Binary(chunk.to_vec().into())).await?;
                        }
                        socket.send(finish_task_message(&task_id)).await?;
                    }
                    Some("result-generated") => {
                        process_result(&value, &mut committed, &mut partial, &mut last_final);
                    }
                    Some("task-finished") => {
                        let text = display_text(&committed, &partial).trim().to_owned();
                        if text.is_empty() {
                            anyhow::bail!("阿里云未返回识别文本");
                        }
                        return Ok(text);
                    }
                    Some("task-failed") => anyhow::bail!(
                        "阿里云任务失败 [{}]: {}",
                        value["header"]["error_code"].as_str().unwrap_or("unknown"),
                        value["header"]["error_message"].as_str().unwrap_or("未知错误")
                    ),
                    _ => {}
                }
            }
            Message::Ping(payload) => {
                socket.send(Message::Pong(payload)).await?;
            }
            _ => {}
        }
    }
    if !started {
        anyhow::bail!("阿里云任务未启动");
    }
    anyhow::bail!("阿里云 WebSocket 在任务结束前断开")
}
