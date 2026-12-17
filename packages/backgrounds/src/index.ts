import { lighthouse, traceRoute } from "./asciiBackgrounds";
import { cloudprint } from "./cloudprint";
import { crabBeach } from "./crabBeach";
import { DIAL_STATIONS, demoSignal, dialSignal, type DialStationId } from "./dialSignal";
import { flowlineLibrary } from "./flowlineLibrary";
import { koiPond } from "./koiPond";
import { moonlitBamboo } from "./moonlitBamboo";
import { nightExpress, prepareNightExpress } from "./nightExpress";
import { orbitalEarth } from "./orbitalEarth";
import { dune, fireflies, warp } from "./primitives";
import type { Painter, Preset, Signal } from "./types";

export type { DialStationId, Painter, Preset, Signal };
export { DIAL_STATIONS, demoSignal };
export {
  cloudprint,
  crabBeach,
  dune,
  fireflies,
  flowlineLibrary,
  koiPond,
  lighthouse,
  moonlitBamboo,
  nightExpress,
  orbitalEarth,
  prepareNightExpress,
  traceRoute,
  warp,
};

export const PRESETS: Preset[] = [
  { id: "warp", name: "Warp", paint: warp },
  { id: "dial-signal", name: "Dial Live", paint: dialSignal, moving: true, reactive: true },
  { id: "dune", name: "Dune", paint: dune },
  { id: "fireflies", name: "Fireflies", paint: fireflies, moving: true },
  { id: "trace-route", name: "Trace Route", paint: traceRoute, moving: true },
  { id: "lighthouse", name: "Lighthouse", paint: lighthouse, moving: true },
  { id: "koi-pond", name: "Koi Pond", paint: koiPond, moving: true },
  { id: "moonlit-bamboo", name: "Moonlit Bamboo", paint: moonlitBamboo, moving: true, highDpi: true },
  { id: "crab-beach", name: "Crab Beach", paint: crabBeach, moving: true },
  { id: "cloudprint", name: "Cloudprint", paint: cloudprint, moving: true },
  { id: "orbital-earth", name: "Orbital Earth", paint: orbitalEarth, moving: true },
  { id: "night-express", name: "Night Express", paint: nightExpress, prepare: prepareNightExpress, moving: true },
  { id: "flowline-library", name: "Flowline Library", paint: flowlineLibrary, moving: true },
];
