// node --test tools/web-perf/perfline.test.mjs   (the perf line's parser against the format
// `summary_line` writes; see perf.rs's the_copied_line_is_one_line_with_every_part)
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parsePerfLine, range } from './perfline.mjs';

const LINE = [
  'flint perf · float · t=812s',
  'Chrome 156 · NVIDIA GeForce RTX 4070 Laptop GPU',
  '2560x1440 DPR 2',
  'scene 1920x1080 scale 0.75',
  'frame p50 16.7 p90 16.7 p99 17.0 max 18.2 ms (600 frames/10s)',
  'pace 30 fps, 1 in 4 of 120 Hz (auto)',
  'cpu 4.00 ms: update 1.00/1.0, render 3.00/3.0',
  'worst scripts: hud 2.00/2.0',
  'gpu 3.95 ms: Scene 3.10, Style mask 0.02, ASCII 0.11, SSAO 0.72',
  '212 draws 1.2M tris',
  'webgpu/frame submit 1.0 pass 14.0 bindgroup 2.0 write 12.5 (4.0 KB) buffer 0.0',
  'audio 3/1200 late mix 2.50 ms',
].join(' | ');

test('every part of the line is read', () => {
  const p = parsePerfLine(LINE);
  assert.equal(p.game, 'float');
  assert.equal(p.t, 812);
  assert.equal(p.browser, 'Chrome 156');
  assert.equal(p.adapter, 'NVIDIA GeForce RTX 4070 Laptop GPU');
  assert.deepEqual(p.canvas, [2560, 1440]);
  assert.equal(p.dpr, 2);
  assert.deepEqual(p.scene, [1920, 1080]);
  assert.equal(p.scale, 0.75);
  assert.deepEqual(p.frame, { p50: 16.7, p90: 16.7, p99: 17, max: 18.2, frames: 600, secs: 10 });
  assert.equal(p.cpu, 4);
  assert.equal(p.gpu.frame, 3.95);
  assert.deepEqual(p.gpu.passes, { Scene: 3.1, 'Style mask': 0.02, ASCII: 0.11, SSAO: 0.72 });
  assert.equal(p.draws, 212);
  assert.equal(p.tris, '1.2M');
  assert.deepEqual(p.webgpu, { submits: 1, passes: 14, bindGroups: 2, writes: 12.5, writeKB: 4, buffers: 0 });
});

// copied from a page on 2026-11-12 (Chrome 157, ascii_entities at DPR 1)
const REAL =
  'flint perf · ascii_entities · t=25s | Chrome 157 · nvidia lovelace | 1920x1080 DPR 1 | scene 1920x1080 scale 1 | ' +
  'frame p50 16.7 p90 16.7 p99 16.8 max 16.8 ms (599 frames/10s) | cpu 0.95 ms: input 0.04/0.2, scripts 0.03/0.2, ' +
  'physics 0.02/0.1, script ui 0.00/0.1, anim/fx 0.06/0.2, sync 0.14/0.3, render 0.52/0.9, hud 0.14/0.6, present 0.00/0.1 | ' +
  'worst scripts: [hot reload] 0.00/0.1, [load, on_init] 0.00/0.1, [events] 0.00/0.1, [expression] 0.00/0.1 | ' +
  'gpu 4.91 ms: Grass 0.05, Shadows 0.98, Scene 1.62, Style mask 0.04, SSAO 1.68, Bloom 0.09, Composite 0.05, ASCII 0.41, UI 0.00 | ' +
  '13 draws 663.1K tris | webgpu/frame submit 1.0 pass 26.0 bindgroup 0.0 write 23.0 (34.6 KB) buffer 0.0 | ' +
  'audio 0/579 late mix 0.37 ms | voices 0/0 tracks 0/0 one-shots 0 unheard 0 stolen';

test('a line a page wrote is read', () => {
  const p = parsePerfLine(REAL);
  assert.equal(p.adapter, 'nvidia lovelace');
  assert.deepEqual(p.canvas, [1920, 1080]);
  assert.equal(p.gpu.passes['Style mask'], 0.04);
  assert.equal(p.gpu.passes.ASCII, 0.41);
  assert.equal(Object.keys(p.gpu.passes).length, 9);
  assert.equal(p.webgpu.passes, 26);
  assert.equal(p.webgpu.bindGroups, 0);
  assert.equal(p.tris, '663.1K');
});

test('the GPU part says how it was timed (#380)', () => {
  const idle = parsePerfLine(
    'present fifo | gpu 4.91 ms under vsync at idle clocks (31% busy, reads high; FLINT_VSYNC=0 for pass costs): Scene 1.62, Style mask 0.04',
  );
  assert.equal(idle.present, 'fifo');
  assert.deepEqual(idle.gpu, { frame: 4.91, passes: { Scene: 1.62, 'Style mask': 0.04 }, vsync: true, idleClocks: 0.31 });
  assert.deepEqual(parsePerfLine('gpu 15.00 ms no vsync: Scene 15.00').gpu, { frame: 15, passes: { Scene: 15 }, vsync: false });
  assert.deepEqual(parsePerfLine('gpu 3.90 ms under vsync: SSAO 0.80').gpu, { frame: 3.9, passes: { SSAO: 0.8 }, vsync: true });
});

test('the hitches part counts the window and the run, and names the worst (#1079)', () => {
  const p = parsePerfLine(
    'frame p50 16.7 p90 16.7 p99 17.0 max 151.2 ms (600 frames/10s) | hitches 1 in 10s (3 in run), worst 151.2 ms: script stall.rhai:on_update 150.1 ms | cpu 0.92 ms: input 0.01/0.1',
  );
  assert.deepEqual(p.hitches, { window: 1, secs: 10, run: 3, worst: { ms: 151.2, cause: 'script stall.rhai:on_update 150.1 ms' } });
  assert.equal(p.cpu, 0.92);
  assert.deepEqual(parsePerfLine('hitches 0 in 10s (0 in run)').hitches, { window: 0, secs: 10, run: 0 });
});

test('the mean frame says when it reads as the GPU\'s (#1318)', () => {
  const p = parsePerfLine(
    'frame p50 33.3 p90 33.4 p99 41.7 max 50.0 ms (340 frames/10s) | ' +
      'mean 29.41 ms a frame, GPU-bound (guess: unpaced, player 2.10 ms, refresh 8.33 ms) | cpu 2.30 ms: input 0.10/0.4',
  );
  assert.deepEqual(p.throughput, { ms: 29.41, gpuBound: true, guess: { player: 2.1, refresh: 8.33 } });
  assert.equal(p.frame.frames, 340);
  assert.equal(p.cpu, 2.3);
  assert.deepEqual(parsePerfLine('mean 12.00 ms a frame, GPU-bound (guess: unpaced, player 1.00 ms, no vsync)').throughput, {
    ms: 12,
    gpuBound: true,
    guess: { player: 1, refresh: null },
  });
  // CPU-bound, paced or holding the refresh: the mean alone
  assert.deepEqual(parsePerfLine('mean 16.67 ms a frame').throughput, { ms: 16.67, gpuBound: false });
  assert.equal(parsePerfLine(REAL).throughput, undefined, 'a line from before #1318 has none');
});

test('a line without GPU timing says so', () => {
  assert.deepEqual(parsePerfLine('flint perf · x · t=3s | gpu off').gpu, { frame: null, passes: {}, note: 'gpu off' });
  assert.deepEqual(parsePerfLine(undefined), {});
});

test('a range is one number when the reads agree', () => {
  assert.equal(range([0.09, 0.12, 0.1]), '0.09--0.12');
  assert.equal(range([0.02, 0.021]), '0.02');
  assert.equal(range([undefined, 3], 1), '3.0');
  assert.equal(range([]), '');
});

test("the renderer's own GPU count and memory are read (#1091)", () => {
  const p = parsePerfLine([
    'flint perf · fixtures · t=20s',
    'webgpu/frame submit 1.0 pass 14.0 bindgroup 0.0 write 17.0 (27.4 KB) buffer 0.0',
    'gpu/frame create 0.5 (buffer 0.0 bindgroup 0.5 texture 0.0 pipeline 0.0) in 2 frames write 15.0 (4.0 KB)',
    'gpu mem textures 84.0 MB (scene 40.0 style 8.0 shadow 16.0 model 20.0 glyph 0.0) buffers 10.0 MB (geometry 7.0 storage 1.0 uniform 2.0 staging 0.0 other 0.0) meshes 3.0 MB device 12.0/96.0 MB',
  ].join(' | '));
  assert.deepEqual(p.created, { objects: 0.5, buffers: 0, bindGroups: 0.5, textures: 0, pipelines: 0, framesCreating: 2, writes: 15, writeKB: 4 });
  assert.deepEqual(p.memory, {
    texturesMB: 84, sceneMB: 40, styleMB: 8, shadowMB: 16, modelMB: 20, glyphMB: 0,
    buffersMB: 10, geometryMB: 7, storageMB: 1, uniformMB: 2, stagingMB: 0, otherMB: 0,
    meshesMB: 3, deviceBuffersMB: 12, deviceTexturesMB: 96,
  });
  assert.equal(p.gpu, undefined, "'gpu mem' is not the GPU time part");
  // The web has no device memory to say, and still its buffers (#1403)
  const web = parsePerfLine('gpu mem textures 1.0 MB (scene 1.0 style 0.0 shadow 0.0 model 0.0 glyph 0.0) buffers 2.5 MB (geometry 2.0 storage 0.0 uniform 0.5 staging 0.0 other 0.0) meshes 0.5 MB');
  assert.equal(web.memory.deviceTexturesMB, undefined);
  assert.equal(web.memory.buffersMB, 2.5);
  // A line from before #1403 has no buffers
  const old = parsePerfLine('gpu mem textures 1.0 MB (scene 1.0 style 0.0 shadow 0.0 model 0.0 glyph 0.0) meshes 0.5 MB');
  assert.equal(old.memory.meshesMB, 0.5);
  assert.equal(old.memory.buffersMB, undefined);
});

test('the knobs part names what the frames skipped and repeated (#1412)', () => {
  const knobbed = parsePerfLine(
    'scene 1920x1080 scale 1 | knobs: skipping Style edges, Bloom; repeating Scene x8, Style mask x2 | ' +
      'frame p50 33.4 p90 33.5 p99 34.0 max 35.1 ms (300 frames/10s)',
  );
  assert.deepEqual(knobbed.knobs, {
    said: 'skipping Style edges, Bloom; repeating Scene x8, Style mask x2',
    skip: ['Style edges', 'Bloom'],
    repeat: { Scene: 8, 'Style mask': 2 },
  });
  assert.equal(knobbed.frame.p50, 33.4);
  assert.deepEqual(parsePerfLine('knobs: repeating SSAO x4').knobs, { said: 'repeating SSAO x4', skip: [], repeat: { SSAO: 4 } });
  // A line with no knobs part has none: its frames are the game's own
  assert.equal(parsePerfLine(LINE).knobs, undefined);
  assert.equal(parsePerfLine(REAL).knobs, undefined);
});
