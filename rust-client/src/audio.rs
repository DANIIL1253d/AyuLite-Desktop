use eframe::egui;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use std::{
    fs::File,
    num::{NonZeroU16, NonZeroU32},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{CODEC_TYPE_OPUS, CodecRegistry, Decoder, DecoderOptions},
    formats::{FormatOptions, FormatReader},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};

#[derive(Clone, Default)]
pub struct Status {
    pub id: i64,
    pub label: String,
    pub position: f32,
    pub duration: f32,
    pub playing: bool,
    pub error: Option<String>,
}

#[derive(Clone)]
enum Action {
    Play(PathBuf, i64, String, f32),
    Pause,
    Resume,
    Stop,
    Close,
}

#[derive(Default)]
pub struct Audio {
    commands: Option<mpsc::SyncSender<Action>>,
    thread: Option<thread::JoinHandle<()>>,
    status: Arc<Mutex<Status>>,
}

impl Audio {
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn play(
        &mut self,
        context: &egui::Context,
        path: PathBuf,
        id: i64,
        label: String,
        duration: f32,
    ) -> Result<(), String> {
        if !duration.is_finite() || duration < 0.0 {
            return Err("Некорректная длительность голосового".into());
        }
        if self.commands.is_none() {
            let (send, receive) = mpsc::sync_channel(4);
            let status = Arc::clone(&self.status);
            let context = context.clone();
            self.thread = Some(
                thread::Builder::new()
                    .name("voice-playback".into())
                    .spawn(move || worker(receive, status, context))
                    .map_err(|e| e.to_string())?,
            );
            self.commands = Some(send);
        }
        self.command(Action::Play(path, id, label, duration))
    }

    fn command(&self, action: Action) -> Result<(), String> {
        self.commands
            .as_ref()
            .ok_or("Проигрыватель ещё не запущен")?
            .try_send(action)
            .map_err(|_| "Проигрыватель занят. Повтори действие".into())
    }

    pub fn controls(&mut self, ui: &mut egui::Ui) {
        let state = self.status();
        if state.id == 0 {
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .button(if state.playing {
                    "Пауза"
                } else {
                    "Слушать"
                })
                .clicked()
            {
                let _ = self.command(if state.playing {
                    Action::Pause
                } else {
                    Action::Resume
                });
            }
            ui.label(&state.label);
            ui.label(format!(
                "{}:{:02} / {}:{:02}",
                state.position as u32 / 60,
                state.position as u32 % 60,
                state.duration as u32 / 60,
                state.duration as u32 % 60
            ));
            if ui
                .small_button("×")
                .on_hover_text("Остановить голосовое")
                .clicked()
            {
                let _ = self.command(Action::Stop);
            }
        });
        ui.add(egui::ProgressBar::new(if state.duration > 0.0 {
            (state.position / state.duration).clamp(0.0, 1.0)
        } else {
            0.0
        }));
        if let Some(error) = state.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if state.playing {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Some(send) = self.commands.take() {
            let _ = send.send(Action::Close);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn worker(receive: mpsc::Receiver<Action>, state: Arc<Mutex<Status>>, context: egui::Context) {
    let mut output: Option<(MixerDeviceSink, Player)> = None;
    let mut last = None;
    loop {
        let action = match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(Action::Resume) if output.is_none() => Ok(last.clone().unwrap_or(Action::Stop)),
            other => other,
        };
        let mut repaint = action.is_ok();
        match action {
            Ok(Action::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(Action::Play(path, id, label, duration)) => {
                last = Some(Action::Play(path.clone(), id, label.clone(), duration));
                output = None;
                *state.lock().unwrap_or_else(|e| e.into_inner()) = Status {
                    id,
                    label,
                    duration,
                    ..Default::default()
                };
                let result = (|| {
                    let source = VoiceSource::open(&path, Arc::clone(&state))?;
                    let mut stream = DeviceSinkBuilder::open_default_sink()
                        .map_err(|e| format!("Звуковое устройство: {e}"))?;
                    stream.log_on_drop(false);
                    let player = Player::connect_new(stream.mixer());
                    player.append(source);
                    Ok::<_, String>((stream, player))
                })();
                match result {
                    Ok(pair) => {
                        output = Some(pair);
                        state.lock().unwrap_or_else(|e| e.into_inner()).playing = true;
                    }
                    Err(error) => {
                        state.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error)
                    }
                }
            }
            Ok(Action::Pause) => {
                if let Some((_, p)) = &output {
                    p.pause();
                }
            }
            Ok(Action::Resume) => {
                if let Some((_, p)) = &output {
                    p.play();
                }
            }
            Ok(Action::Stop) => {
                output = None;
                last = None;
                *state.lock().unwrap_or_else(|e| e.into_inner()) = Status::default();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some((_, player)) = &output {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.position = player.get_pos().as_secs_f32();
            s.playing = !player.is_paused() && !player.empty();
            if player.empty() {
                drop(s);
                output = None;
                repaint = true;
            }
        }
        if repaint {
            context.request_repaint();
        }
    }
}

struct VoiceSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    samples: Vec<f32>,
    position: usize,
    track: u32,
    channels: NonZeroU16,
    rate: NonZeroU32,
    state: Arc<Mutex<Status>>,
}

impl VoiceSource {
    fn open(path: &std::path::Path, state: Arc<Mutex<Status>>) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        if file.metadata().map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
            return Err("Встроенное прослушивание: файл больше 32 МиБ".into());
        }
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let format = symphonia::default::get_probe()
            .format(
                Hint::new().with_extension("ogg"),
                stream,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| e.to_string())?
            .format;
        let track = format
            .default_track()
            .ok_or("В голосовом нет звуковой дорожки")?;
        let params = track.codec_params.clone();
        if params.codec != CODEC_TYPE_OPUS {
            return Err("Голосовое должно быть в формате Ogg/Opus".into());
        }
        let channels = params
            .channels
            .map(|c| c.count())
            .filter(|c| matches!(c, 1 | 2))
            .ok_or("Некорректное число каналов")?;
        let rate = params
            .sample_rate
            .filter(|r| matches!(r, 8000 | 12000 | 16000 | 24000 | 48000))
            .ok_or("Некорректная частота голоса")?;
        let mut codecs = CodecRegistry::new();
        codecs.register_all::<symphonia_adapter_libopus::OpusDecoder>();
        let decoder = codecs
            .make(&params, &DecoderOptions::default())
            .map_err(|e| e.to_string())?;
        let mut source = Self {
            track: track.id,
            format,
            decoder,
            samples: Vec::new(),
            position: 0,
            channels: NonZeroU16::new(channels as u16).expect("validated channels"),
            rate: NonZeroU32::new(rate).expect("validated rate"),
            state,
        };
        if !source.next_packet()? {
            return Err("В голосовом нет звука".into());
        }
        Ok(source)
    }

    fn next_packet(&mut self) -> Result<bool, String> {
        for _ in 0..64 {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(symphonia::core::errors::Error::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false);
                }
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            if packet.data.len() > 64 * 1024 {
                return Err("Слишком большой пакет Opus".into());
            }
            let decoded = self.decoder.decode(&packet).map_err(|e| e.to_string())?;
            if decoded.capacity() > 5760 || decoded.spec().channels.count() > 2 {
                return Err("Слишком большой звуковой блок".into());
            }
            let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
            buffer.copy_interleaved_ref(decoded);
            self.samples.clear();
            self.samples.extend_from_slice(buffer.samples());
            self.position = 0;
            if !self.samples.is_empty() {
                return Ok(true);
            }
        }
        Err("Не найден следующий звуковой блок".into())
    }
}

impl Iterator for VoiceSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.position >= self.samples.len() {
            match self.next_packet() {
                Ok(true) => {}
                Ok(false) => return None,
                Err(error) => {
                    self.state.lock().unwrap_or_else(|e| e.into_inner()).error =
                        Some(format!("Не удалось прочитать голосовое: {error}"));
                    return None;
                }
            }
        }
        let value = self.samples[self.position];
        self.position += 1;
        Some(value)
    }
}

impl Source for VoiceSource {
    fn current_span_len(&self) -> Option<usize> {
        // Packet boundaries do not change the format or end the voice stream.
        None
    }
    fn channels(&self) -> NonZeroU16 {
        self.channels
    }
    fn sample_rate(&self) -> NonZeroU32 {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(sequence: u32, flags: u8, granule: u64, packet: &[u8]) -> Vec<u8> {
        assert!(packet.len() < 255);
        let mut bytes = b"OggS".to_vec();
        bytes.extend([0, flags]);
        bytes.extend(granule.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(sequence.to_le_bytes());
        bytes.extend([0u8; 4]);
        bytes.extend([1, packet.len() as u8]);
        bytes.extend(packet);
        let mut crc = 0u32;
        for &byte in &bytes {
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x80000000 != 0 {
                    (crc << 1) ^ 0x04c11db7
                } else {
                    crc << 1
                };
            }
        }
        bytes[22..26].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn synthetic_ogg_opus_decodes_without_opening_a_sound_device() {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 1, 0, 0]);
        head.extend(48000u32.to_le_bytes());
        head.extend([0, 0, 0]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend([0u8; 8]);
        let mut data = page(0, 2, 0, &head);
        data.extend(page(1, 0, 0, &tags));
        data.extend(page(2, 0, 960, &[0xf8, 0xff, 0xfe]));
        data.extend(page(3, 0, 1920, &[0xf8, 0xff, 0xfe]));
        data.extend(page(4, 4, 2880, &[0xf8, 0xff, 0xfe]));
        let path = std::env::temp_dir().join(format!(
            "ayulite-synthetic-voice-{}-{}.ogg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, data).unwrap();
        let state = Arc::new(Mutex::new(Status::default()));
        let source = VoiceSource::open(&path, Arc::clone(&state)).unwrap();
        assert_eq!(source.channels().get(), 1);
        assert_eq!(source.sample_rate().get(), 48000);
        let samples: Vec<_> = source.collect();
        assert_eq!(samples.len(), 2880);
        assert!(samples.iter().all(|n| n.is_finite() && n.abs() < 0.01));
        assert!(state.lock().unwrap().error.is_none());
        let source = VoiceSource::open(&path, Arc::clone(&state)).unwrap();
        let mixed = rodio::source::UniformSourceIterator::new(
            source,
            NonZeroU16::new(2).unwrap(),
            NonZeroU32::new(48000).unwrap(),
        );
        assert_eq!(
            mixed.count(),
            5760,
            "playback must continue across Opus packets"
        );
        std::fs::write(&path, b"not an audio file").unwrap();
        assert!(VoiceSource::open(&path, state).is_err());
        std::fs::remove_file(path).unwrap();
        let mut audio = Audio::default();
        assert!(
            audio
                .play(
                    &egui::Context::default(),
                    PathBuf::new(),
                    1,
                    "fixture".into(),
                    f32::NAN
                )
                .is_err()
        );
        assert!(audio.thread.is_none());
    }
}
