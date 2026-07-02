//! Протокол HLK-LD2416 (см. PROTOCOL.md).
//! Раскладка подтверждена реверсом живого потока + декомпиляцией HLKRadarTool.

pub const DATA_HEAD: [u8; 4] = [0xF4, 0xF3, 0xF2, 0xF1];
pub const DATA_TAIL: [u8; 4] = [0xF8, 0xF7, 0xF6, 0xF5];
pub const CFG_HEAD: [u8; 4] = [0xFD, 0xFC, 0xFB, 0xFA];
pub const CFG_TAIL: [u8; 4] = [0x04, 0x03, 0x02, 0x01];

/// Самый длинный реальный payload — 101 байт (отчёт); больше = мусорная длина.
const MAX_PAYLOAD: usize = 512;

/// Ширина одной дальностной зоны (gate), м. Допущение: 16 зон — фиксированные
/// аппаратные бины, покрывающие весь диапазон maxDistance (10.5 м / 16), а не
/// доля от настроенного максимума. Не подтверждено на живом датчике: проверить,
/// поставив маленькую maxDistance и глядя, уедет ли бар от неподвижной цели.
pub const GATE_M: f32 = 10.5 / 16.0;

/// Разобранный отчётный кадр данных (payload = 101 байт).
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub presence: bool,     // hasBodyState == 1
    pub distance_cm: u16,   // дистанция цели, см (÷100 = м)
    pub light: u16,         // фотодатчик; 0xFFFF = нет
    pub sport_power: [f32; 16], // энергия движения по 16 gate
    #[allow(dead_code)] // часть полной раскладки протокола (пороги, конфиг)
    pub sport_trigger: [f32; 16],
    pub static_power: [f32; 16], // энергия статики по 16 gate
}

impl Report {
    pub fn distance_m(&self) -> f32 {
        self.distance_cm as f32 / 100.0
    }
    pub fn has_light_sensor(&self) -> bool {
        self.light != 0xFFFF
    }
}

fn u16le(p: &[u8], o: usize) -> u16 {
    p[o] as u16 | (p[o + 1] as u16) << 8
}

fn gates(p: &[u8], off: usize) -> [f32; 16] {
    let mut a = [0.0f32; 16];
    for (i, v) in a.iter_mut().enumerate() {
        *v = u16le(p, off + 2 * i) as f32 / 10.0;
    }
    a
}

/// Разбор payload отчётного кадра. `None`, если длина не 101.
pub fn parse_report(p: &[u8]) -> Option<Report> {
    if p.len() != 101 {
        return None;
    }
    Some(Report {
        presence: p[0] == 1,
        distance_cm: u16le(p, 1),
        light: u16le(p, 3),
        sport_power: gates(p, 5),
        sport_trigger: gates(p, 37),
        static_power: gates(p, 69),
    })
}

/// Извлечь все полные кадры из буфера. Возвращает (тип, payload) и число
/// потреблённых байт. Кадры с несовпавшим хвостом пропускаются посдвигом.
pub enum Frame {
    Data(Vec<u8>),
    Config(Vec<u8>),
}

pub fn drain_frames(buf: &mut Vec<u8>) -> Vec<Frame> {
    let mut out = Vec::new();
    loop {
        // ближайший из двух заголовков
        let data_i = find(buf, &DATA_HEAD);
        let cfg_i = find(buf, &CFG_HEAD);
        let (start, is_data) = match (data_i, cfg_i) {
            (None, None) => {
                // заголовков нет — оставить хвост (возможное начало заголовка)
                if buf.len() > 3 {
                    buf.drain(..buf.len() - 3);
                }
                break;
            }
            (Some(d), None) => (d, true),
            (None, Some(c)) => (c, false),
            (Some(d), Some(c)) => {
                if d <= c {
                    (d, true)
                } else {
                    (c, false)
                }
            }
        };
        if start > 0 {
            buf.drain(..start);
        }
        if buf.len() < 6 {
            break; // ждём длину
        }
        let len = buf[4] as usize | (buf[5] as usize) << 8;
        if len > MAX_PAYLOAD {
            buf.drain(..1); // мусорная длина — не ждать её вечно, сдвиг на 1
            continue;
        }
        let total = 6 + len + 4;
        if buf.len() < total {
            break; // ждём остаток кадра
        }
        let tail = if is_data { DATA_TAIL } else { CFG_TAIL };
        if buf[total - 4..total] != tail {
            buf.drain(..1); // рассинхрон — сдвиг на 1
            continue;
        }
        let payload = buf[6..6 + len].to_vec();
        buf.drain(..total);
        out.push(if is_data {
            Frame::Data(payload)
        } else {
            Frame::Config(payload)
        });
    }
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---- Построение команд (кадр FD FC FB FA | len | cmd+data | 04 03 02 01) ----

fn build_config_frame(cmd: [u8; 2], data: &[u8]) -> Vec<u8> {
    let len = (2 + data.len()) as u16;
    let mut f = Vec::with_capacity(10 + data.len());
    f.extend_from_slice(&CFG_HEAD);
    f.extend_from_slice(&len.to_le_bytes());
    f.extend_from_slice(&cmd);
    f.extend_from_slice(data);
    f.extend_from_slice(&CFG_TAIL);
    f
}

pub fn cmd_read_version() -> Vec<u8> {
    build_config_frame([0x00, 0x00], &[])
}
pub fn cmd_read_serial() -> Vec<u8> {
    build_config_frame([0x11, 0x00], &[])
}
#[allow(dead_code)] // командный набор для полноты (band/baud не выведен в GUI)
pub fn cmd_query_band() -> Vec<u8> {
    build_config_frame([0xD3, 0x00], &[])
}
pub fn cmd_query_params() -> Vec<u8> {
    build_config_frame([0xA4, 0x00], &[])
}

/// Параметры датчика для команды установки (A5:00).
#[derive(Clone, Debug)]
pub struct SensorParams {
    pub max_distance_m: f32,   // 0.7..10.5 (хранится ×10)
    pub delay_time_s: u16,     // 0..65535
    pub sport_modulus: u16,    // чувствительность движения (60/70/80/100)
    pub wall_mount: bool,      // true=настенный(1), false=потолочный(0)
    pub static_doors: [f32; 16], // пороги чувствительности статики по gate, уровень (×10)
}

pub fn cmd_set_params(pr: &SensorParams) -> Vec<u8> {
    let mut d = Vec::with_capacity(40);
    let push = |d: &mut Vec<u8>, v: u16| d.extend_from_slice(&v.to_le_bytes());
    push(&mut d, (pr.max_distance_m * 10.0).round() as u16);
    push(&mut d, pr.delay_time_s);
    push(&mut d, pr.sport_modulus);
    push(&mut d, if pr.wall_mount { 1 } else { 0 });
    for g in pr.static_doors.iter() {
        push(&mut d, (g * 10.0).round() as u16);
    }
    build_config_frame([0xA5, 0x00], &d)
}

// ---- Разбор ответов на команды (config-кадр FD FC FB FA ...) ----
// payload = [reply_cmd(2)] [ack/status(2)] [data...]

#[derive(Clone, Debug)]
pub enum ConfigReply {
    Version(String),
    Serial(String),
    Params(SensorParams),
    Ack { which: &'static str, ok: bool },
    Other,
}

fn ascii_printable(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|&&b| (0x20..0x7f).contains(&b))
        .map(|&b| b as char)
        .collect()
}

/// Строковые ответы (версия, серийник): payload = [cmd(2)][status(2)][len(2)][ASCII…].
/// Подтверждено живым датчиком: версия «v1.0.4» (len=6), серийник «FFFFFFFF» (len=8).
fn ascii_field(p: &[u8]) -> String {
    let len = if p.len() >= 6 { u16le(p, 4) as usize } else { 0 };
    ascii_printable(p.get(6..6 + len).unwrap_or(&[]))
}

fn parse_params_reply(p: &[u8]) -> Option<SensorParams> {
    // payload = reply_cmd(2) + status(2) + [maxDist,delay,sport,install](8) + 16×door(32) = 44
    if p.len() < 44 {
        return None;
    }
    let mut doors = [0.0f32; 16];
    for (i, d) in doors.iter_mut().enumerate() {
        *d = u16le(p, 12 + 2 * i) as f32 / 10.0;
    }
    Some(SensorParams {
        max_distance_m: u16le(p, 4) as f32 / 10.0,
        delay_time_s: u16le(p, 6),
        sport_modulus: u16le(p, 8),
        wall_mount: u16le(p, 10) == 1,
        static_doors: doors,
    })
}

pub fn parse_config(p: &[u8]) -> ConfigReply {
    if p.len() < 2 {
        return ConfigReply::Other;
    }
    let ack_ok = |p: &[u8]| p.len() >= 4 && p[2] == 0 && p[3] == 0;
    match [p[0], p[1]] {
        [0x00, 0x01] => ConfigReply::Version(ascii_field(p)),
        [0x11, 0x01] => ConfigReply::Serial(ascii_field(p)),
        [0xA4, 0x01] => parse_params_reply(p).map(ConfigReply::Params).unwrap_or(ConfigReply::Other),
        [0xA5, 0x01] => ConfigReply::Ack { which: "set_params", ok: ack_ok(p) },
        [0xA1, 0x01] => ConfigReply::Ack { which: "set_band", ok: ack_ok(p) },
        _ => ConfigReply::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_real_payload() {
        // реальный кадр (первый из dump_5v.bin): presence=1, dist=0x0034=52см
        let mut p = vec![0x01u8, 0x34, 0x00, 0xff, 0xff];
        p.extend(std::iter::repeat_n(0u8, 96)); // добить до 101
        let r = parse_report(&p).unwrap();
        assert!(r.presence);
        assert_eq!(r.distance_cm, 52);
        assert!((r.distance_m() - 0.52).abs() < 1e-6);
        assert_eq!(r.light, 0xFFFF);
        assert!(!r.has_light_sensor());
    }

    #[test]
    fn parse_rejects_wrong_len() {
        assert!(parse_report(&[0u8; 100]).is_none());
    }

    #[test]
    fn set_params_frame_len() {
        let pr = SensorParams {
            max_distance_m: 6.0,
            delay_time_s: 5,
            sport_modulus: 80,
            wall_mount: true,
            static_doors: [0.0; 16],
        };
        let f = cmd_set_params(&pr);
        // FD FC FB FA | 2A 00 | A5 00 | ...42... | 04 03 02 01  => 10+40
        assert_eq!(f[0..4], CFG_HEAD);
        assert_eq!(f[4], 0x2A);
        assert_eq!(f[5], 0x00);
        assert_eq!(f[6..8], [0xA5, 0x00]);
        assert_eq!(f[f.len() - 4..], CFG_TAIL);
        assert_eq!(f.len(), 52);
    }

    #[test]
    fn read_version_frame() {
        assert_eq!(
            cmd_read_version(),
            vec![0xFD, 0xFC, 0xFB, 0xFA, 0x02, 0x00, 0x00, 0x00, 0x04, 0x03, 0x02, 0x01]
        );
    }

    #[test]
    fn drain_resyncs_on_bogus_len() {
        // заголовок с мусорной длиной 0xFFFF, следом валидный кадр
        let mut buf = Vec::new();
        buf.extend_from_slice(&DATA_HEAD);
        buf.extend_from_slice(&[0xFF, 0xFF]);
        buf.extend_from_slice(&DATA_HEAD);
        buf.extend_from_slice(&[0x65, 0x00]);
        buf.extend(std::iter::repeat_n(0u8, 101));
        buf.extend_from_slice(&DATA_TAIL);
        let frames = drain_frames(&mut buf);
        assert_eq!(frames.len(), 1);
        assert!(matches!(&frames[0], Frame::Data(p) if p.len() == 101));
    }

    #[test]
    fn parse_version_reply() {
        // реальный ответ живого датчика: reply(00 01) + status(00 00) + len(06 00) + "v1.0.4"
        let mut p = vec![0x00u8, 0x01, 0x00, 0x00, 0x06, 0x00];
        p.extend_from_slice(b"v1.0.4");
        match parse_config(&p) {
            ConfigReply::Version(v) => assert_eq!(v, "v1.0.4"),
            other => panic!("не Version: {other:?}"),
        }
    }

    #[test]
    fn parse_serial_reply() {
        // реальный ответ живого датчика: reply(11 01) + status(00 00) + len(08 00) + "FFFFFFFF"
        let mut p = vec![0x11u8, 0x01, 0x00, 0x00, 0x08, 0x00];
        p.extend_from_slice(b"FFFFFFFF");
        match parse_config(&p) {
            ConfigReply::Serial(s) => assert_eq!(s, "FFFFFFFF"),
            other => panic!("не Serial: {other:?}"),
        }
    }

    #[test]
    fn ascii_field_clamps_bogus_len() {
        // len больше фактических данных — не паникуем, отдаём пусто
        let p = [0x11u8, 0x01, 0x00, 0x00, 0xFF, 0x00, b'A'];
        assert!(matches!(parse_config(&p), ConfigReply::Serial(s) if s.is_empty()));
    }

    #[test]
    fn drain_one_data_frame() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&DATA_HEAD);
        buf.extend_from_slice(&[0x65, 0x00]); // len 101
        buf.extend(std::iter::repeat_n(0u8, 101));
        buf.extend_from_slice(&DATA_TAIL);
        let frames = drain_frames(&mut buf);
        assert_eq!(frames.len(), 1);
        assert!(matches!(&frames[0], Frame::Data(p) if p.len() == 101));
        assert!(buf.is_empty());
    }
}
