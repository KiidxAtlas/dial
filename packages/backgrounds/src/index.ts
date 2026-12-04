import { lighthouse, traceRoute } from "./asciiBackgrounds";
import { cloudprint } from "./cloudprint";
import { crabBeach } from "./crabBeach";
import { koiPond } from "./koiPond";
import { lanternWatch, prepareLanternWatch } from "./lanternWatch";
import { nightExpress, prepareNightExpress } from "./nightExpress";
import { orbitalEarth } from "./orbitalEarth";
import { dune, fireflies, warp } from "./primitives";
import type { Painter, Preset } from "./types";

export type { Painter, Preset };
export {
  cloudprint,
  crabBeach,
  dune,
  fireflies,
  koiPond,
  lanternWatch,
  lighthouse,
  nightExpress,
  orbitalEarth,
  prepareLanternWatch,
  prepareNightExpress,
  traceRoute,
  warp,
};

export const PRESETS: Preset[] = [
  { id: "warp", name: "Warp", paint: warp },
  { id: "dune", name: "Dune", paint: dune },
  { id: "fireflies", name: "Fireflies", paint: fireflies, moving: true },
  { id: "trace-route", name: "Trace Route", paint: traceRoute, moving: true },
  { id: "lighthouse", name: "Lighthouse", paint: lighthouse, moving: true },
  { id: "koi-pond", name: "Koi Pond", paint: koiPond, moving: true },
  { id: "crab-beach", name: "Crab Beach", paint: crabBeach, moving: true },
  { id: "cloudprint", name: "Cloudprint", paint: cloudprint, moving: true },
  { id: "orbital-earth", name: "Orbital Earth", paint: orbitalEarth, moving: true },
  { id: "lantern-watch", name: "Lantern Watch", paint: lanternWatch, prepare: prepareLanternWatch, moving: true },
  { id: "night-express", name: "Night Express", paint: nightExpress, prepare: prepareNightExpress, moving: true },
];
