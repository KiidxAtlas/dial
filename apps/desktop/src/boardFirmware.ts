// Profiles identify families, not necessarily the exact build target. Always let the user pick.
const targets = [
  ['esp32', 'ESP32 Dev Module', 'esp32dev', 'espressif32'],
  ['esp32c3', 'ESP32-C3 DevKitM-1', 'esp32-c3-devkitm-1', 'espressif32'],
  ['esp32s3', 'ESP32-S3 DevKitC-1', 'esp32-s3-devkitc-1', 'espressif32'],
  ['uno', 'Arduino Uno R3', 'uno', 'atmelavr'],
  ['nano', 'Arduino Nano (ATmega328P, new bootloader)', 'nanoatmega328new', 'atmelavr'],
  ['mega2560', 'Arduino Mega 2560', 'megaatmega2560', 'atmelavr'],
  ['leonardo', 'Arduino Leonardo', 'leonardo', 'atmelavr'],
  ['nodemcu', 'NodeMCU ESP8266', 'nodemcuv2', 'espressif8266'],
  ['d1mini', 'Wemos D1 mini', 'd1_mini', 'espressif8266'],
  ['pico', 'Raspberry Pi Pico', 'pico', 'raspberrypi'],
];

const hello = `#include <Arduino.h>

void setup() {
  Serial.begin(115200);
}

void loop() {
  Serial.print("uptime_ms=");
  Serial.println(millis());
  delay(1000);
}
`;

export const starters = [
  ...targets.map(([profile, name, board, platform]) => ({
    profile, name: `${name} · PlatformIO`,
    needs: 'Requires PlatformIO Core. Build can download packages. Monitor at 115200 baud.',
    files: [
      { path: 'src/main.cpp', content: hello },
      { path: 'platformio.ini', content: `[env:${board}]\nplatform = ${platform}\nboard = ${board}\nframework = arduino\nmonitor_speed = 115200\n` },
    ],
  })),
  ...['main.py', 'code.py'].map(path => ({
    profile: '', name: path === 'main.py' ? 'MicroPython' : 'CircuitPython',
    needs: 'Requires Python firmware already on the board. Connect to try the script in RAM first.',
    files: [{ path, content: 'import time\n\nfor i in range(5):\n    print("count=", i)\n    time.sleep(0.2)\n' }],
  })),
];

// Only navigate to a known project source, never a path supplied by the build log.
export function firstDiagnostic(log: string, sources: string[]) {
  for (const line of log.split('\n')) {
    const match = /^(.+?):(\d+)(?::\d+)?:\s*(?:fatal )?error\b/.exec(line);
    if (!match) continue;
    const file = match[1].replaceAll('\\', '/').replace(/^\.\//, '');
    const path = sources.find(p => p === file);
    if (path && Number(match[2]) > 0) return { path, line: Number(match[2]) };
  }
}
