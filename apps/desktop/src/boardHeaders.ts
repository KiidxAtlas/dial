// The printed headers of boards whose pins Dial draws in their real places. Data only:
// boardProfiles.ts adds what each pin can do from the chip.
//
// Columns read top to bottom with the USB port at the end named by `usb` and the components facing
// you. A token is what the board prints; `=n` gives the chip's GPIO when the print is not that
// number, and `-` is a gap. Orders were checked against measured pin positions (Wokwi's board and
// element definitions); the two ESP8266 boards against published pin tables and the Arduino core.
import type { PinKind } from './boardProfiles';

/** GPIO numbers for a board's usual buses. SPI is clock, data out, data in, select. */
export type EspBus = { i2c: [number, number]; spi: [number, number, number, number]; uart: [number, number]; analog: number[] };
export type Header = {
  id: string; name: string; summary: string;
  /** The profile id of the chip on it, which supplies its pin facts. */
  chip: string;
  usb: 'top' | 'bottom';
  left: string; right: string;
  note?: string;
  bus?: Partial<EspBus>;
  /** What this board adds to a GPIO, replacing the chip's general remark. */
  extra?: Record<number, { functions?: string[]; note?: string; kind?: PinKind }>;
  /** USB product names only this board uses. */
  usbName?: RegExp;
};

const XIAO = 'Hold it with the USB port at the top and the chip facing you. The board prints D0–D10 on the back; code usually uses the GPIO number.';

export const ESP_HEADERS: Header[] = [
  { id: 'esp32-devkitc', name: 'ESP32-DevKitC V4', chip: 'esp32', usb: 'bottom', summary: 'Espressif’s own 38-pin ESP32 board.',
    left: '3V3 EN VP=36 VN=39 34 35 32 33 25 26 27 14 12 GND 13 D2=9 D3=10 CMD=11 5V',
    right: 'GND 23 22 TX=1 RX=3 21 GND 19 18 5 17 16 4 0 2 15 D1=8 D0=7 CLK=6' },
  { id: 'esp32-devkit-v1', name: 'ESP32 DevKit V1 (30 pins)', chip: 'esp32', usb: 'bottom', summary: 'The common 30-pin ESP32 board sold by DOIT and many others.',
    left: 'EN VP=36 VN=39 D34=34 D35=35 D32=32 D33=33 D25=25 D26=26 D27=27 D14=14 D12=12 D13=13 GND VIN',
    right: 'D23=23 D22=22 TX0=1 RX0=3 D21=21 D19=19 D18=18 D5=5 TX2=17 RX2=16 D4=4 D2=2 D15=15 GND 3V3',
    note: 'Count the pins: this one has 15 on each side. Published pinouts disagree on the order of VP and VN, so follow the printed names.' },
  { id: 'lolin32-lite', name: 'Wemos LOLIN32 Lite', chip: 'esp32', usb: 'bottom', summary: 'Slim ESP32 board with a battery connector and charger. It has no 5 V pin.',
    left: 'VP=36 VN=39 EN 34 35 32 33 25 26 27 14 12 GND', right: '3V3 22 19 23 18 5 17 16 4 0 2 15 13', bus: { i2c: [23, 19] } },
  { id: 'esp32s3-devkitc', name: 'ESP32-S3-DevKitC-1', chip: 'esp32s3', usb: 'bottom', summary: 'Espressif’s ESP32-S3 board with two USB ports: one for its serial adapter, one straight to the chip.',
    left: '3V3 3V3 RST 4 5 6 7 15 16 17 18 8 3 46 9 10 11 12 13 14 5V GND',
    right: 'GND TX=43 RX=44 1 2 42 41 40 39 38 37 36 35 0 45 48 47 21 20 19 GND GND' },
  { id: 'xiao-esp32s3', name: 'Seeed XIAO ESP32-S3', chip: 'esp32s3', usb: 'top', summary: 'Thumb-sized ESP32-S3 board with a battery charger.', usbName: /^xiao.?esp32.?s3/i, note: XIAO,
    left: 'D0=1 D1=2 D2=3 D3=4 D4=5 D5=6 D6=43', right: '5V GND 3V3 D10=9 D9=8 D8=7 D7=44',
    bus: { i2c: [5, 6], spi: [7, 9, 8, 4], uart: [2, 4] } },
  { id: 'nano-esp32', name: 'Arduino Nano ESP32', chip: 'esp32s3', usb: 'top', summary: 'ESP32-S3 in the Arduino Nano shape. Its pins are 3.3 V, unlike a classic Nano.', usbName: /^(?:arduino )?nano esp32$/i,
    left: 'D13=48 3V3 B0=46 A0=1 A1=2 A2=3 A3=4 A4=11 A5=12 A6=13 A7=14 VBUS B1=0 GND VIN*',
    right: 'D12=47 D11=38 D10=21 D9=18 D8=17 D7=10 D6=9 D5=8 D4=7 D3=6 D2=5 GND RST RX0=44 TX1=43',
    note: 'Arduino sketches use the printed names (D2, A0); other tools use the GPIO number.',
    bus: { i2c: [11, 12], spi: [48, 38, 47, 21], uart: [7, 8] }, extra: { 48: { functions: ['Onboard LED'] } } },
  { id: 'esp32s2-devkitm', name: 'ESP32-S2-DevKitM-1', chip: 'esp32s2', usb: 'bottom', summary: 'Espressif’s ESP32-S2 board: Wi-Fi and USB, no Bluetooth.',
    left: '3V3 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 5V GND', right: 'GND RST 46 45 RX=44 TX=43 42 41 40 39 38 37 36 35 34 33 26 21 20 19 18' },
  { id: 'esp32c3-devkitm', name: 'ESP32-C3-DevKitM-1', chip: 'esp32c3', usb: 'bottom', summary: 'Espressif’s ESP32-C3 board.',
    left: 'GND 3V3 3V3 2 3 GND RST GND 0 1 10 GND 5V 5V GND', right: 'GND TX=21 RX=20 GND 9 8 GND 7 6 5 4 GND 18 19 GND' },
  { id: 'esp32c3-supermini', name: 'ESP32-C3 SuperMini', chip: 'esp32c3', usb: 'top', summary: 'Very small, low-cost ESP32-C3 board from many makers.',
    left: '5 6 7 8 9 10 RX=20 TX=21', right: '5V GND 3V3 4 3 2 1 0', extra: { 8: { functions: ['Onboard LED'], note: 'On most copies a low level lights the blue LED.' } } },
  { id: 'xiao-esp32c3', name: 'Seeed XIAO ESP32-C3', chip: 'esp32c3', usb: 'top', summary: 'Thumb-sized ESP32-C3 board with a battery charger.', note: XIAO,
    left: 'D0=2 D1=3 D2=4 D3=5 D4=6 D5=7 D6=21', right: '5V GND 3V3 D10=10 D9=9 D8=8 D7=20',
    bus: { i2c: [6, 7], spi: [4, 10, 5, 3], uart: [4, 5], analog: [3, 4] }, extra: { 8: {} } },
  { id: 'esp32c6-devkitc', name: 'ESP32-C6-DevKitC-1', chip: 'esp32c6', usb: 'bottom', summary: 'Espressif’s ESP32-C6 board with two USB ports: one for its serial adapter, one straight to the chip.',
    left: '3V3 RST 4 5 6 7 0 1 8 10 11 2 3 5V GND NC', right: 'GND TX=16 RX=17 15 23 22 21 20 19 18 9 GND 13 12 GND NC' },
  { id: 'xiao-esp32c6', name: 'Seeed XIAO ESP32-C6', chip: 'esp32c6', usb: 'top', summary: 'Thumb-sized ESP32-C6 board with a battery charger.', note: XIAO,
    left: 'D0=0 D1=1 D2=2 D3=21 D4=22 D5=23 D6=16', right: '5V GND 3V3 D10=18 D9=20 D8=19 D7=17',
    bus: { i2c: [22, 23], spi: [19, 18, 20, 21], uart: [21, 2], analog: [0, 1] } },
  { id: 'esp32h2-devkitm', name: 'ESP32-H2-DevKitM-1', chip: 'esp32h2', usb: 'bottom', summary: 'Espressif’s ESP32-H2 board for Thread, Zigbee and Bluetooth.',
    left: '3V3 RST 0 1 2 3 13 14 4 5 NC VBAT GND 5V GND', right: 'GND TX=24 RX=23 10 11 25 12 8 22 GND 9 GND 27 26 GND',
    extra: { 13: { note: 'Shared with an optional 32 kHz crystal.' }, 14: { note: 'Shared with an optional 32 kHz crystal.' } } },
  { id: 'esp32h2-supermini', name: 'ESP32-H2 SuperMini', chip: 'esp32h2', usb: 'top', summary: 'Very small ESP32-H2 board from many makers.',
    left: 'TX=24 RX=23 0 1 2 3 4 5 8', right: '5V GND 3V3 14 13 12 11 10 9', extra: { 8: { functions: ['RGB LED'] } } },
];

export const ESP8266_HEADERS: Header[] = [
  { id: 'nodemcu', name: 'NodeMCU (ESP8266)', chip: 'esp8266', usb: 'bottom', summary: 'The classic breadboard-friendly ESP8266 Wi-Fi board (V2, 30 pins).',
    left: 'A0 NC NC SD3=10 SD2=9 SD1=8 CMD=11 SD0=7 CLK=6 GND 3V3 EN RST GND VIN',
    right: 'D0=16 D1=5 D2=4 D3=0 D4=2 3V3 GND D5=14 D6=12 D7=13 D8=15 RX=3 TX=1 GND 3V3',
    note: 'The wider V3 copies print VU and G in place of the two pins marked NC.' },
  { id: 'd1mini', name: 'Wemos D1 mini (ESP8266)', chip: 'esp8266', usb: 'bottom', summary: 'Tiny ESP8266 Wi-Fi board with stackable shields.',
    left: 'RST A0 D0=16 D5=14 D6=12 D7=13 D8=15 3V3', right: 'TX=1 RX=3 D1=5 D2=4 D3=0 D4=2 GND 5V' },
];

export const RP2040_HEADERS: Header[] = [
  { id: 'xiao-rp2040', name: 'Seeed XIAO RP2040', chip: 'rp2040', usb: 'top', summary: 'Thumb-sized RP2040 board with an RGB LED.', note: XIAO, usbName: /^(?:seeed(?:uino)? )?xiao rp2040$/i,
    left: 'D0=26 D1=27 D2=28 D3=29 D4=6 D5=7 D6=0', right: '5V GND 3V3 D10=3 D9=4 D8=2 D7=1' },
];

/** Pins 22 to 53 of a Mega sit in a double row at the far end, which these columns cannot show. */
export const AVR_HEADERS: Header[] = [
  { id: 'uno', name: 'Arduino Uno', chip: 'atmega328p', usb: 'top', summary: 'ATmega328P board: simple, sturdy 5 V I/O, programmed with the Arduino IDE or PlatformIO.',
    left: '- - - NC IOREF RESET 3V3 5V GND GND VIN* - A0 A1 A2 A3 A4 A5', right: 'SCL SDA AREF GND D13 D12 D11 D10 D9 D8 D7 D6 D5 D4 D3 D2 D1 D0' },
  { id: 'nano', name: 'Arduino Nano', chip: 'atmega328p', usb: 'top', summary: 'The Uno’s ATmega328P in a breadboard-sized board, with two more analog inputs.',
    left: 'D13 3V3 AREF A0 A1 A2 A3 A4 A5 A6 A7 5V RESET GND VIN*', right: 'D12 D11 D10 D9 D8 D7 D6 D5 D4 D3 D2 GND RESET D0 D1' },
  { id: 'mega2560', name: 'Arduino Mega 2560', chip: 'atmega2560', usb: 'top', summary: 'ATmega2560 with extra pins for projects that outgrow an Uno.',
    left: '- - - - NC IOREF RESET 3V3 5V GND GND VIN* A0 A1 A2 A3 A4 A5 A6 A7 A8 A9 A10 A11 A12 A13 A14 A15',
    right: 'SCL SDA AREF GND D13 D12 D11 D10 D9 D8 D7 D6 D5 D4 D3 D2 D1 D0 D14 D15 D16 D17 D18 D19 D20 D21' },
];

export const STM32_HEADERS: Header[] = [
  { id: 'blackpill', name: 'STM32 Black Pill (F401/F411)', chip: 'stm32f4', usb: 'bottom', summary: 'Fast, low-cost STM32F4 board with USB-C.',
    left: 'VBAT PC13 PC14 PC15 RST PA0 PA1 PA2 PA3 PA4 PA5 PA6 PA7 PB0 PB1 PB2 PB10 3V3 GND 5V',
    right: '3V3 GND 5V PB9 PB8 PB7 PB6 PB5 PB4 PB3 PA15 PA12 PA11 PA10 PA9 PA8 PB15 PB14 PB13 PB12' },
  { id: 'bluepill', name: 'STM32 Blue Pill (F103)', chip: 'stm32f1', usb: 'top', summary: 'The classic low-cost STM32F103 board.',
    left: 'PB12 PB13 PB14 PB15 PA8 PA9 PA10 PA11 PA12 PA15 PB3 PB4 PB5 PB6 PB7 PB8 PB9 5V GND 3V3',
    right: 'GND GND 3V3 RST PB11 PB10 PB1 PB0 PA7 PA6 PA5 PA4 PA3 PA2 PA1 PA0 PC15 PC14 PC13 VBAT' },
];
