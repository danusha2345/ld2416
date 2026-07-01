#!/usr/bin/env python3
"""
LD2416 sniffer — снимает сырой UART-поток радара HLK-LD2416 и декодирует
кадры протокола HLK (data-report F4F3F2F1 / ACK FDFCFBFA).

Задача инструмента — реверс вживую: показать, ЧТО реально шлёт датчик.
Декод полей — best-effort по аналогии с семейством LD2410/LD2412;
если LD2416 отличается, сырой hex всё равно виден.

Питание: по даташиту VCC = 5 В, но проверенный экземпляр стабильно работает
от 3.3 В, а на 5 В сильно греется — питаем 3.3 В. Логика UART 3.3 В, 115200 8N1.
Пины: 1=RX  2=VCC  3=OUT  4=GND  5=TX.
Для приёма нужен только: TX датчика(5) -> RX адаптера, GND общий.

Usage:
    python ld2416.py                       # /dev/ttyUSB0, 115200, декод кадров
    python ld2416.py --port /dev/ttyUSB1
    python ld2416.py --raw                 # чистый hexdump без разбора кадров
    python ld2416.py --baud 256000         # если 115200 даёт мусор — перебрать
"""
import argparse
import sys
import time

import serial

# Заголовки/окончания кадров семейства HLK (порядок байт — как в потоке)
DATA_HEAD = b"\xf4\xf3\xf2\xf1"
DATA_TAIL = b"\xf8\xf7\xf6\xf5"
ACK_HEAD = b"\xfd\xfc\xfb\xfa"
ACK_TAIL = b"\x04\x03\x02\x01"

SPARK = "▁▂▃▄▅▆▇█"


def hexs(b: bytes) -> str:
    return " ".join(f"{x:02x}" for x in b)


def sparkline(vals) -> str:
    lo, hi = min(vals), max(vals)
    span = (hi - lo) or 1
    return "".join(SPARK[min(7, int((v - lo) * 8 / span))] for v in vals)


def decode_data_payload(p: bytes) -> str:
    """Разбор data-кадра LD2416. Раскладка подтверждена декомпиляцией
    официального HLKRadarTool (DataAnalysisHelper.startDataAnalysis2416):
      [0]        hasBodyState   — присутствие (1 = есть человек)
      [1..2]     targetDistance — дистанция цели, uint16 LE, СМ (÷100 = м)
      [3..4]     photosensitive — датчик света, uint16 LE (0xFFFF = нет)
      [5..36]    16×uint16 LE   — sportPower   (энергия движения, ÷10)
      [37..68]   16×uint16 LE   — sportTrigger (пороги движения, конфиг)
      [69..100]  16×uint16 LE   — staticPower  (энергия статики, ÷10)
    Возвращает строку или '' если раскладка не узнана."""
    if len(p) == 101:
        def u16(o):
            return p[o] | (p[o + 1] << 8)

        def gates(off):
            return [u16(off + 2 * i) / 10.0 for i in range(16)]

        presence = "ЦЕЛЬ" if p[0] == 1 else "нет "
        dist_m = u16(1) / 100.0
        photo = u16(3)
        light = "—" if photo == 0xFFFF else str(photo)
        sport = gates(5)
        static = gates(69)
        return (f"{presence} дист={dist_m:5.2f}м свет={light:>5}  "
                f"движ[{sparkline(sport)}] стат[{sparkline(static)}]")
    return ""  # неизвестная раскладка — покажем сырой hex выше


def find_frame(buf: bytearray):
    """Ищет ближайший валидный кадр в buf.
    Возвращает (kind, payload, consumed) или (None, None, drop_before)."""
    best = None  # (start_index, kind, head, tail)
    for head, tail, kind in ((DATA_HEAD, DATA_TAIL, "DATA"),
                             (ACK_HEAD, ACK_TAIL, "ACK")):
        i = buf.find(head)
        if i != -1 and (best is None or i < best[0]):
            best = (i, kind, head, tail)

    if best is None:
        # заголовков нет — можно смело выбросить всё, кроме хвоста
        # (последние 3 байта могут быть началом заголовка)
        return None, None, max(0, len(buf) - 3)

    start, kind, head, tail = best
    body = buf[start + 4:]
    if len(body) < 2:
        return None, None, start  # ждём длину
    length = body[0] | (body[1] << 8)
    if length > 512:
        # мусорная длина (заголовок в шуме) — иначе вечно ждали бы «остаток
        # кадра» и буфер рос бы без предела; сдвиг на 1 за заголовок
        return None, None, start + 1
    need = 2 + length + 4  # len(2) + payload + tail(4)
    if len(body) < need:
        return None, None, start  # ждём остаток кадра
    payload = bytes(body[2:2 + length])
    frame_tail = bytes(body[2 + length:2 + length + 4])
    if frame_tail != tail:
        # длина/выравнивание не сошлись — сдвигаемся на 1 за заголовок
        return None, None, start + 1
    return kind, payload, start + need


def main():
    ap = argparse.ArgumentParser(description="LD2416 UART sniffer/decoder")
    ap.add_argument("--port", default="/dev/ttyUSB0")
    ap.add_argument("--baud", type=int, default=115200)
    ap.add_argument("--raw", action="store_true",
                    help="сырой hexdump без разбора кадров")
    args = ap.parse_args()

    try:
        ser = serial.Serial(args.port, args.baud, timeout=0.2)
    except serial.SerialException as e:
        sys.exit(f"[!] не открыть {args.port}: {e}")

    print(f"[i] {args.port} @ {args.baud} 8N1 — Ctrl-C для выхода")
    if args.raw:
        print("[i] RAW hexdump")

    buf = bytearray()
    last_data = time.time()
    silent_warned = False

    try:
        while True:
            chunk = ser.read(256)
            if chunk:
                last_data = time.time()
                silent_warned = False
                buf += chunk
                if args.raw:
                    print(hexs(chunk))
                    if len(buf) > 4096:
                        del buf[:-16]
                    continue
                # разбор кадров
                while True:
                    kind, payload, consumed = find_frame(buf)
                    if kind is None:
                        del buf[:consumed]
                        break
                    ts = time.strftime("%H:%M:%S")
                    if kind == "DATA":
                        info = decode_data_payload(payload)
                        if info:
                            print(f"{ts} DATA  {info}", flush=True)
                        else:
                            print(f"{ts} DATA  [{len(payload)}B] {hexs(payload)}",
                                  flush=True)
                    else:
                        print(f"{ts} ACK   [{len(payload)}B] {hexs(payload)}",
                              flush=True)
                    del buf[:consumed]
            else:
                # тишина: помочь продиагностировать подключение
                if not silent_warned and time.time() - last_data > 3:
                    print("[!] 3с тишины — проверь: питание (наш экземпляр — "
                          "3.3В, НЕ 5В), крест TX датчика(5)->RX адаптера, "
                          "GND общий, baud (--baud 256000?)")
                    silent_warned = True
    except KeyboardInterrupt:
        print("\n[i] выход")
    finally:
        ser.close()


if __name__ == "__main__":
    main()
