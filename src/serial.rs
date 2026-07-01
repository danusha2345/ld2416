//! Фоновый поток работы с UART: читает кадры LD2416 и шлёт события в GUI,
//! принимает команды на отправку датчику.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use crate::protocol::{self, ConfigReply, Frame, Report};

pub enum Event {
    Opened,
    Report(Report),
    Config(ConfigReply),
    Error(String),
    Closed,
}

/// Дескриптор открытого порта: канал событий + отправка команд + флаг остановки.
pub struct Link {
    pub events: Receiver<Event>,
    cmd_tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Link {
    pub fn send(&self, frame: Vec<u8>) {
        let _ = self.cmd_tx.send(frame);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // дождаться потока (≤ таймаут чтения), иначе порт остаётся занят
        // и мгновенный реконнект даёт «device busy»
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

pub fn open(port: &str, baud: u32) -> Link {
    let (ev_tx, ev_rx) = channel::<Event>();
    let (cmd_tx, cmd_rx) = channel::<Vec<u8>>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let port = port.to_string();

    let thread = std::thread::spawn(move || {
        let mut sp = match serialport::new(&port, baud)
            .timeout(Duration::from_millis(100))
            .open()
        {
            Ok(p) => p,
            Err(e) => {
                let _ = ev_tx.send(Event::Error(format!("не открыть {port}: {e}")));
                let _ = ev_tx.send(Event::Closed);
                return;
            }
        };
        let _ = ev_tx.send(Event::Opened);

        let mut buf: Vec<u8> = Vec::with_capacity(4096);
        let mut tmp = [0u8; 512];
        while !stop_thread.load(Ordering::Relaxed) {
            // отправить накопившиеся команды
            while let Ok(frame) = cmd_rx.try_recv() {
                if let Err(e) = sp.write_all(&frame) {
                    let _ = ev_tx.send(Event::Error(format!("запись: {e}")));
                }
            }
            // прочитать доступное
            match sp.read(&mut tmp) {
                Ok(0) => {}
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.len() > 8192 {
                        let cut = buf.len() - 4096;
                        buf.drain(..cut);
                    }
                    for frame in protocol::drain_frames(&mut buf) {
                        match frame {
                            Frame::Data(p) => {
                                if let Some(r) = protocol::parse_report(&p) {
                                    if ev_tx.send(Event::Report(r)).is_err() {
                                        return;
                                    }
                                }
                            }
                            Frame::Config(p) => {
                                let _ = ev_tx.send(Event::Config(protocol::parse_config(&p)));
                            }
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    let _ = ev_tx.send(Event::Error(format!("чтение: {e}")));
                    break;
                }
            }
        }
        let _ = ev_tx.send(Event::Closed);
    });

    Link {
        events: ev_rx,
        cmd_tx,
        stop,
        thread: Some(thread),
    }
}

/// Список доступных последовательных портов (для выпадающего списка).
pub fn list_ports() -> Vec<String> {
    serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .unwrap_or_default()
}
