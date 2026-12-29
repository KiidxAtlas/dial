// Parts people wire to a board, and how each goes on a given board. A part names what each lead
// needs (I²C data, a free pin, 5 V); the board's own profile decides which pin that is.
import type { LinkWire, Pin, Profile, Recipe, Wire } from './boardProfiles';

/** `v`: the board's own logic voltage. `out` is driven by the board, `in` by the part. */
export type Role = 'v' | '3v' | '5v' | 'gnd' | 'sda' | 'scl' | 'sck' | 'mosi' | 'miso' | 'cs' | 'tx' | 'rx' | 'analog' | 'out' | 'in' | 'io';
export type Part = {
  id: string; name: string; group: string;
  /** `[printed name, what it needs, anything in between]`. */
  leads: [name: string, role: Role, via?: string][];
  /** `3.3`: signals above 3.3 V damage it. `5`: it answers at 5 V. Otherwise it follows its supply. */
  signals?: 3.3 | 5;
  /** Needs a chip with a flexible I²S peripheral. */
  i2s?: boolean;
  notes: string[];
  goal: string;
};

const I2C: Part['leads'] = [['GND', 'gnd'], ['VCC', '3v'], ['SCL', 'scl'], ['SDA', 'sda']];
const i2c = (id: string, name: string, group: string, address: string, goal: string, ...notes: string[]): Part =>
  ({ id, name, group, leads: I2C, signals: 3.3, goal, notes: [`Its I²C address is usually ${address}.`, ...notes] });

export const PARTS: Part[] = [
  i2c('ssd1306', 'OLED 0.96″ (SSD1306)', 'Displays', '0x3C', 'show live text on the SSD1306 128×64 I2C OLED', 'Some modules swap GND and VCC, so read the printed names.'),
  i2c('sh1106', 'OLED 1.3″ (SH1106)', 'Displays', '0x3C', 'show live text on the SH1106 128×64 I2C OLED', 'It looks like an SSD1306 but needs an SH1106 driver; the wrong one leaves a stripe of noise at the edge.'),
  { id: 'lcd1602', name: 'Character LCD 16×2 or 20×4 (I²C)', group: 'Displays', signals: 5, leads: [['GND', 'gnd'], ['VCC', '5v'], ['SDA', 'sda'], ['SCL', 'scl']],
    goal: 'show two lines of text on the I2C character LCD', notes: ['Its I²C address is usually 0x27 or 0x3F.', 'Blank screen? Turn the small contrast screw on the back.'] },
  { id: 'st7789', name: 'Colour TFT (ST7789)', group: 'Displays', signals: 3.3, leads: [['GND', 'gnd'], ['VCC', '3v'], ['SCL', 'sck'], ['SDA', 'mosi'], ['RES', 'out'], ['DC', 'out'], ['CS', 'cs'], ['BLK', '3v']],
    goal: 'draw a test pattern and text on the ST7789 SPI display', notes: ['SCL and SDA on this display are SPI clock and data, not I²C.', 'Modules without a CS pin need SPI mode 3.'] },
  { id: 'ili9341', name: 'Colour TFT 2.4–3.2″ (ILI9341)', group: 'Displays', signals: 3.3, leads: [['VCC', '3v'], ['GND', 'gnd'], ['CS', 'cs'], ['RESET', 'out'], ['DC', 'out'], ['MOSI', 'mosi'], ['SCK', 'sck'], ['LED', '3v'], ['MISO', 'miso']],
    goal: 'draw a test pattern and text on the ILI9341 SPI display', notes: ['Touch and SD card pins are separate and can stay unconnected.'] },
  { id: 'epaper', name: 'E-paper display (SPI)', group: 'Displays', signals: 3.3, leads: [['VCC', '3v'], ['GND', 'gnd'], ['DIN', 'mosi'], ['CLK', 'sck'], ['CS', 'cs'], ['DC', 'out'], ['RST', 'out'], ['BUSY', 'in']],
    goal: 'show text on the SPI e-paper display, then put it to sleep', notes: ['The driver depends on the exact model printed on the back.', 'A full refresh takes a few seconds; the picture stays without power.'] },
  { id: 'max7219', name: 'LED matrix or digits (MAX7219)', group: 'Displays', leads: [['VCC', '5v'], ['GND', 'gnd'], ['DIN', 'mosi'], ['CS', 'cs'], ['CLK', 'sck']],
    goal: 'scroll text on the MAX7219 LED matrix', notes: ['At 5 V it officially wants more than 3.3 V on its inputs. Short wires usually work with a 3.3 V board; a level shifter makes it dependable.'] },
  { id: 'tm1637', name: '4-digit display (TM1637)', group: 'Displays', leads: [['CLK', 'out'], ['DIO', 'io'], ['VCC', 'v'], ['GND', 'gnd']], goal: 'count seconds on the TM1637 4-digit display', notes: ['It has its own two-wire protocol, not I²C.'] },
  { id: 'ws2812', name: 'Addressable LEDs (WS2812, NeoPixel)', group: 'Displays', leads: [['GND', 'gnd'], ['5V', '5v'], ['DIN', 'out', '330 Ω resistor']],
    goal: 'run a slow rainbow on 8 WS2812 LEDs at low brightness', notes: ['Each LED can draw 60 mA at full white. Power more than about 8 from a separate 5 V supply, with the grounds joined.', 'Connect to the end marked DIN; the arrows point away from it.'] },

  i2c('bme280', 'Temperature, humidity, pressure (BME280)', 'Sensors', '0x76 or 0x77', 'read temperature, humidity and pressure from the BME280 and print them as name=value', 'A BMP280 looks the same but has no humidity.'),
  { id: 'dht22', name: 'Temperature and humidity (DHT22, DHT11)', group: 'Sensors', leads: [['VCC', 'v'], ['DATA', 'io', '10 kΩ pull-up to VCC'], ['GND', 'gnd']],
    goal: 'read temperature and humidity from the DHT22 every 2 seconds and print them as name=value', notes: ['Modules on a small board already have the pull-up resistor.', 'Read it at most every 2 seconds.'] },
  { id: 'ds18b20', name: 'Waterproof temperature probe (DS18B20)', group: 'Sensors', leads: [['GND', 'gnd'], ['DATA', 'io', '4.7 kΩ pull-up to VDD'], ['VDD', 'v']],
    goal: 'read every DS18B20 on the 1-Wire bus and print each as temp=value', notes: ['Several probes can share the same data wire.'] },
  i2c('scd4x', 'CO₂ (SCD40, SCD41)', 'Sensors', '0x62', 'read CO2, temperature and humidity from the SCD41 and print them as name=value', 'The first reading takes about 5 seconds.'),
  i2c('mpu6050', 'Motion: accelerometer and gyro (MPU6050)', 'Sensors', '0x68', 'read acceleration and rotation from the MPU6050 and print them as name=value', 'INT, XDA, XCL and AD0 can stay unconnected.'),
  i2c('bh1750', 'Light level (BH1750)', 'Sensors', '0x23', 'read light in lux from the BH1750 and print it as lux=value'),
  i2c('vl53l0x', 'Laser distance (VL53L0X)', 'Sensors', '0x29', 'read distance from the VL53L0X and print it as mm=value', 'Peel off the protective film first.'),
  { id: 'hcsr04', name: 'Ultrasonic distance (HC-SR04)', group: 'Sensors', signals: 5, leads: [['VCC', '5v'], ['TRIG', 'out'], ['ECHO', 'in'], ['GND', 'gnd']],
    goal: 'measure distance with the HC-SR04 and print it as cm=value', notes: ['It measures about 2 to 400 cm, best on hard flat surfaces.'] },
  { id: 'pir', name: 'Movement (PIR, HC-SR501)', group: 'Sensors', leads: [['VCC', '5v'], ['OUT', 'in'], ['GND', 'gnd']],
    goal: 'print motion=1 or motion=0 when the PIR sensor output changes', notes: ['Its output is 3.3 V even though it runs on 5 V.', 'Give it a minute to settle after power-up.', 'The pin order differs between makers; look under the dome.'] },
  { id: 'soil', name: 'Soil moisture (capacitive)', group: 'Sensors', leads: [['GND', 'gnd'], ['VCC', 'v'], ['AOUT', 'analog']], goal: 'read the soil moisture sensor and print it as moisture=value', notes: ['Note the readings in dry air and in water, then scale between them.', 'Keep the electronics above the line out of the water.'] },
  { id: 'ldr', name: 'Light (photoresistor)', group: 'Sensors', leads: [['Leg 1', 'v'], ['Leg 2', 'analog'], ['10 kΩ', 'gnd']], goal: 'read the photoresistor and print it as light=value', notes: ['Join one end of the 10 kΩ resistor to leg 2, at the analog pin. Its other end goes to GND.', 'Either leg of the photoresistor can be leg 1.'] },
  i2c('ina219', 'Current and power (INA219)', 'Sensors', '0x40', 'read voltage, current and power from the INA219 and print them as name=value', 'The measured circuit goes through VIN+ and VIN−, and shares ground with the board.'),
  i2c('ads1115', 'Precise analog inputs (ADS1115)', 'Sensors', '0x48', 'read all four ADS1115 channels and print them as a0= to a3=', 'Useful when a board has too few analog pins. Inputs must stay below its supply voltage.'),
  { id: 'hx711', name: 'Weight (HX711 load cell)', group: 'Sensors', leads: [['GND', 'gnd'], ['DT', 'in'], ['SCK', 'out'], ['VCC', 'v']], goal: 'read the HX711 load cell, tare it at start and print the weight as raw=value', notes: ['Load cell colours are usually red E+, black E−, white A−, green A+.'] },
  i2c('max30102', 'Heart rate (MAX30102)', 'Sensors', '0x57', 'read the MAX30102 and print the infrared level and estimated pulse', 'Not a medical device.'),

  { id: 'encoder', name: 'Rotary knob (KY-040)', group: 'Controls', leads: [['CLK', 'in'], ['DT', 'in'], ['SW', 'in'], ['+', 'v'], ['GND', 'gnd']], goal: 'count the rotary encoder steps and button presses and print them as position=value', notes: ['The push button needs the pin’s pull-up.'] },
  { id: 'joystick', name: 'Joystick', group: 'Controls', leads: [['GND', 'gnd'], ['+5V', 'v'], ['VRx', 'analog'], ['VRy', 'analog'], ['SW', 'in']], goal: 'read the joystick and print x=, y= and button=', notes: ['Its +5V pin only sets the output range, so it goes to the board’s own logic voltage.', 'The push button needs the pin’s pull-up.'] },
  { id: 'ir', name: 'Infrared remote receiver', group: 'Controls', leads: [['OUT', 'in'], ['GND', 'gnd'], ['VCC', 'v']], goal: 'decode infrared remote buttons and print each code', notes: ['Pin order differs between receivers; check its datasheet.'] },
  { id: 'rc522', name: 'RFID card reader (RC522)', group: 'Controls', signals: 3.3, leads: [['SDA', 'cs'], ['SCK', 'sck'], ['MOSI', 'mosi'], ['MISO', 'miso'], ['GND', 'gnd'], ['RST', 'out'], ['3.3V', '3v']],
    goal: 'print the ID of each card held to the RC522', notes: ['SDA here is the SPI select line. IRQ can stay unconnected.', 'Never power it from 5 V.'] },

  { id: 'servo', name: 'Servo (SG90)', group: 'Motors and power', leads: [['Brown', 'gnd'], ['Red', '5v'], ['Orange', 'out']], goal: 'sweep the servo slowly between 0 and 180 degrees', notes: ['Some servos use black, red and white instead: ground, power, signal.', 'One small servo can run from USB. More, or larger ones, need their own 5 V supply with the grounds joined.'] },
  { id: 'stepper', name: 'Stepper motor (28BYJ-48, ULN2003)', group: 'Motors and power', leads: [['IN1', 'out'], ['IN2', 'out'], ['IN3', 'out'], ['IN4', 'out'], ['−', 'gnd'], ['+', '5v']], goal: 'turn the 28BYJ-48 stepper one revolution each way', notes: ['Turn the coils off when it stops, or it gets warm.'] },
  { id: 'relay', name: 'Relay module', group: 'Motors and power', leads: [['VCC', '5v'], ['GND', 'gnd'], ['IN', 'out']], goal: 'switch the relay on for one second every five seconds', notes: ['Many modules switch on with a low level, and some do not switch off fully from a 3.3 V pin.', 'Do not switch mains voltage unless you are qualified to: it can kill.'] },
  { id: 'buzzer', name: 'Buzzer', group: 'Sound', leads: [['+', 'out', '100 Ω resistor'], ['−', 'gnd']], goal: 'play a short two-note chime on the buzzer', notes: ['A passive buzzer needs a tone; an active one beeps by itself when the pin is high.'] },
  { id: 'inmp441', name: 'I²S microphone (INMP441)', group: 'Sound', signals: 3.3, i2s: true, leads: [['VDD', '3v'], ['GND', 'gnd'], ['L/R', 'gnd'], ['SCK', 'out'], ['WS', 'out'], ['SD', 'in']], goal: 'read the INMP441 I2S microphone and print the sound level as level=value', notes: ['L/R to ground puts the sound on the left channel.'] },
  { id: 'max98357', name: 'I²S speaker amplifier (MAX98357A)', group: 'Sound', i2s: true, leads: [['LRC', 'out'], ['BCLK', 'out'], ['DIN', 'out'], ['GND', 'gnd'], ['VIN', '5v']], goal: 'play a quiet 440 Hz tone through the MAX98357A I2S amplifier', notes: ['Connect the speaker only to its two speaker terminals, never to ground.'] },

  { id: 'microsd', name: 'microSD card (3.3 V module)', group: 'Storage and radio', signals: 3.3, leads: [['3V3', '3v'], ['CS', 'cs'], ['MOSI', 'mosi'], ['CLK', 'sck'], ['MISO', 'miso'], ['GND', 'gnd']], goal: 'mount the microSD card, write a small test file and read it back', notes: ['Format the card as FAT32.', 'Modules with their own regulator and level shifter want 5 V instead: check the printed supply.'] },
  i2c('ds3231', 'Real-time clock (DS3231)', 'Storage and radio', '0x68', 'set the DS3231 from the build time once, then print the date and time every second', 'Do not fit a non-rechargeable cell to modules that have a charging circuit.'),
  { id: 'gps', name: 'GPS (NEO-6M and similar)', group: 'Storage and radio', signals: 3.3, leads: [['VCC', '3v'], ['RX', 'tx'], ['TX', 'rx'], ['GND', 'gnd']], goal: 'read NMEA from the GPS at 9600 baud and print latitude, longitude and satellites', notes: ['The first fix can take several minutes with a clear view of the sky.', 'It talks at 9600 baud by default.'] },
  { id: 'nrf24', name: '2.4 GHz radio (nRF24L01)', group: 'Storage and radio', signals: 3.3, leads: [['GND', 'gnd'], ['VCC', '3v'], ['CE', 'out'], ['CSN', 'cs'], ['SCK', 'sck'], ['MOSI', 'mosi'], ['MISO', 'miso']], goal: 'check that the nRF24L01 answers over SPI and print its settings', notes: ['Never power it from 5 V.', 'A 10 µF capacitor across VCC and GND cures most dropouts.'] },
  { id: 'lora', name: 'LoRa radio (RFM95, SX1276)', group: 'Storage and radio', signals: 3.3, leads: [['3.3V', '3v'], ['GND', 'gnd'], ['SCK', 'sck'], ['MISO', 'miso'], ['MOSI', 'mosi'], ['NSS', 'cs'], ['RESET', 'out'], ['DIO0', 'in']], goal: 'check that the LoRa radio answers over SPI and print its version register', notes: ['Attach the antenna before transmitting, or the radio can be damaged.', 'Use the frequency allowed where you live.'] },
];

const ABOUT: Record<Role, string> = {
  v: 'Power', '3v': '3.3 V power', '5v': '5 V power', gnd: 'Ground', sda: 'I²C data', scl: 'I²C clock', sck: 'SPI clock', mosi: 'SPI data to the part', miso: 'SPI data from the part', cs: 'SPI select',
  tx: 'Serial to the part', rx: 'Serial from the part', analog: 'Analog signal', out: 'Signal to the part', in: 'Signal from the part', io: 'Signal both ways',
};
/** Leads the part drives, so its voltage reaches the board's pin. */
const FROM_PART: ReadonlySet<Role> = new Set(['miso', 'rx', 'analog', 'in']);
const BOTH_WAYS: ReadonlySet<Role> = new Set(['sda', 'scl', 'io']);
const SUPPLY: ReadonlySet<Role> = new Set(['v', '3v', '5v', 'gnd']);
const BUS: Partial<Record<Role, ['i2c' | 'spi' | 'uart', number]>> = { sda: ['i2c', 0], scl: ['i2c', 1], sck: ['spi', 0], mosi: ['spi', 1], miso: ['spi', 2], cs: ['spi', 3], tx: ['uart', 0], rx: ['uart', 1] };

/** How to wire `part` to `board`, or null when the board lacks a pin it needs. */
export function wirePart(board: Profile, part: Part): Recipe | null {
  const bus = board.bus;
  if (!bus || part.i2s && !/^esp32/.test(board.chip ?? board.id)) return null;
  const five = board.logic.startsWith('5 V');
  const supply = { v: five ? bus.v5 : bus.v3, '3v': bus.v3, '5v': bus.v5, gnd: bus.gnd };
  const fixed = part.leads.map(([, role]) => { const at = BUS[role]; return at && bus[at[0]]?.[at[1]]; });
  const taken = new Set(fixed.filter(Boolean));
  // Leave analog inputs for last: most boards have few.
  const isAnalog = (p: Pin) => p.functions.some(f => f.startsWith('Analog in'));
  const free = bus.only ? [] : board.pins.filter(p => p.kind === 'io' && !taken.has(p.id) && p.functions.some(f => f.startsWith('Digital in/out')) && !p.functions.includes('Input only')).sort((a, b) => Number(isAnalog(a)) - Number(isAnalog(b)));
  const analog = [...(bus.analog ?? [])].filter(id => !taken.has(id));
  const reserve = new Set(analog.slice(0, part.leads.filter(l => l[1] === 'analog').length));
  const wires: Wire[] = [];
  const claim = () => { const at = free.findIndex(p => !reserve.has(p.id)); return at < 0 ? undefined : free.splice(at, 1)[0].id; };
  let shifts = false, divides = false;
  for (const [i, [name, role, between]] of part.leads.entries()) {
    const pin = SUPPLY.has(role) ? supply[role as 'v'] : BUS[role] ? fixed[i] : role === 'analog' ? analog.shift() : claim();
    if (!pin) return null;
    let via = between;
    if (!SUPPLY.has(role)) {
      const high = five && part.signals === 3.3 && !FROM_PART.has(role), low = !five && part.signals === 5;
      if (high || low && BOTH_WAYS.has(role)) { via = 'level shifter'; shifts = true; }
      else if (low && FROM_PART.has(role)) { via = '1 kΩ and 2 kΩ divider'; divides = true; }
    }
    wires.push({ part: name, pin, ...(via ? { via } : {}) });
  }
  return {
    id: part.id, title: part.name, parts: `${part.name}${shifts ? ', level shifter' : ''}${divides ? ', 1 kΩ and 2 kΩ resistors' : ''}, jumper wires`, wires, goal: part.goal,
    steps: [
      ...(shifts ? [five ? 'This part takes 3.3 V signals and this board sends 5 V. The level shifter protects the part.' : 'This part answers at 5 V and this board’s pins take 3.3 V. The level shifter protects the board.'] : []),
      ...(divides ? ['This part answers at 5 V, which can damage the board. Put 1 kΩ between it and the pin, and 2 kΩ from the pin to GND.'] : []),
      ...part.notes,
    ],
  };
}

/** The parts `board` has pins for, by group. */
export function partGroups(board: Profile): [group: string, parts: Part[]][] {
  const groups = new Map<string, Part[]>();
  for (const part of PARTS) if (wirePart(board, part)) groups.set(part.group, [...groups.get(part.group) ?? [], part]);
  return [...groups];
}

/** The part as something to draw beside a board: its leads are its pins. */
export function partProfile(part: Part, board: Profile): Profile {
  const shared = 'Modules differ in pin order. Match the printed name.';
  return {
    id: `part-${part.id}`, name: part.name.replace(/ \(.*/, ''), summary: '', logic: part.signals === 5 ? '5 V' : part.signals === 3.3 ? '3.3 V' : board.logic, baud: 9600, ending: 'lf', layout: 'row',
    pinNote: shared, abilities: [], commands: [], tips: [], recipes: [],
    pins: part.leads.map(([name, role]): Pin => ({ id: name, label: name, kind: role === 'gnd' ? 'ground' : SUPPLY.has(role) ? 'power' : 'io', functions: [ABOUT[role]], note: shared })),
  };
}
/** The wires of `recipe` as drawn between the two. */
export function partWires(part: Part, recipe: Recipe): LinkWire[] {
  return recipe.wires.map((w, i) => {
    const role = part.leads[i][1];
    return { from: w.pin, to: w.part, kind: role === 'gnd' ? 'ground' : SUPPLY.has(role) ? 'power' : 'data', note: ABOUT[role], via: w.via };
  });
}
