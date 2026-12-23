import assert from 'node:assert/strict';
import test from 'node:test';
import { fitToDrawing, roundedRoute, spaceArrows } from './diagram.ts';

test('compact flowchart arrows are spaced without changing labels or splitting longer operators', () => {
  for (const [line, expected] of [
    ['A-->B-->C', 'A --> B --> C'],
    ['A-.yes.->B', 'A -. yes .-> B'],
    ['A["x-->y"]-->|go-->now|B<-->C', 'A["x-->y"] -->|go-->now|B <--> C'],
    ['A----->B', 'A----->B'],
  ]) assert.equal(spaceArrows(`graph TD\n${line}`), `graph TD\n${expected}`);
});

test('routes round their corners, ease across small sidesteps and keep both ends', () => {
  assert.equal(roundedRoute('0,0 0,50'), 'M0 0L0 50');
  assert.equal(roundedRoute('0,0 0,50 50,50'), 'M0 0L0 42Q0 50 8 50L50 50');
  assert.match(roundedRoute('0,0 0,50 10,50 10,100'), /^M0 0L0 34C.* 10 66L10 100$/);
  // A real sidestep keeps its corners; a doubled point is not a corner.
  assert.equal(roundedRoute('0,0 0,50 60,50 60,100').match(/Q/g).length, 2);
  assert.equal(roundedRoute('0,0 0,50 0.1,50 0.1,100').includes('NaN'), false);
});

test('the canvas is cropped to the drawing, never enlarged, and left alone when unmeasurable', () => {
  const svg = body => `<svg viewBox="0 0 200 100" width="200" height="100">${body}</svg>`;
  const edge = '<polyline class="edge" points="30,20 80,60" />';
  assert.match(fitToDrawing(svg(edge), 10), /viewBox="20 10 70 60" width="70" height="60"/);
  assert.match(fitToDrawing(svg(edge), 500), /viewBox="0 0 200 100"/);
  assert.equal(fitToDrawing(svg(`${edge}<path d="M0 0"/>`), 10), svg(`${edge}<path d="M0 0"/>`));
  assert.equal(fitToDrawing(svg('<rect x="50" y="5" width="9" height="9"/>'), 1), svg('<rect x="50" y="5" width="9" height="9"/>'));
});
