import init, * as gmvmPkg from "./pkg/gmvm.js?v=27.1.1";
const { WebVm, vfs_clear, vfs_write, vfs_read } = gmvmPkg;
const vfs_drain_save_events = () => (typeof gmvmPkg.vfs_drain_save_events === "function" ? gmvmPkg.vfs_drain_save_events() : "[]");

let canvas = document.getElementById("screen");
const dropzone = document.getElementById("dropzone");
const stage = document.getElementById("stage");
const fileInput = document.getElementById("file-input");
const dirInput = document.getElementById("dir-input");
const zipInput = document.getElementById("zip-input");
const rendererSelect = document.getElementById("renderer-select");
const statsEl = document.getElementById("stats");
const titleEl = document.getElementById("game-title");
const iconEl = document.getElementById("game-icon");
const faviconEl = document.getElementById("favicon");
const errorBanner = document.getElementById("error-banner");
const logDrawer = document.getElementById("log-drawer");

const btnPause = document.getElementById("btn-pause");
const btnMute = document.getElementById("btn-mute");
const btnTouch = document.getElementById("btn-touch");
const btnExportSaves = document.getElementById("btn-export-saves");
const importSavesInput = document.getElementById("import-saves-input");
const btnLogs = document.getElementById("btn-logs");
const btnFs = document.getElementById("btn-fs");
const touchControls = document.getElementById("touch-controls");
const touchJoystick = document.getElementById("touch-joystick");
const joystickKnob = document.getElementById("joystick-knob");

let wasm = null;
let vm = null;
let paused = false;
let muted = false;
let rafId = 0;
let lastTime = 0;
let lastTickTime = 0;
let accumulator = 0;
let fpsFrames = 0;
let fpsTimer = 0;
let currentFps = 0;

// Active presenter ("webgpu" | "webgl" | "canvas")
let presenter = null;
let activeBackend = "canvas";

// Web Audio state
let audioCtx = null;
let nextAudioTime = 0;


// ============================================================================
// Persistent Shared Save Storage (IndexedDB)
// All chapters of the same game (e.g. DELTARUNE Ch1-Ch4) share __gmvm_saves/DELTARUNE/
// ============================================================================
const SAVE_DB_NAME = "gmvm_shared_saves_v1";
const SAVE_STORE_NAME = "files";
let saveDbPromise = null;
let saveSyncChain = Promise.resolve();

function openSaveDb() {
  if (saveDbPromise) return saveDbPromise;
  if (typeof indexedDB === "undefined") {
    return Promise.resolve(null);
  }
  saveDbPromise = new Promise((resolve) => {
    try {
      const req = indexedDB.open(SAVE_DB_NAME, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(SAVE_STORE_NAME)) {
          db.createObjectStore(SAVE_STORE_NAME, { keyPath: "path" });
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => {
        appendLog(`[saves] IndexedDB open error: ${req.error}`);
        resolve(null);
      };
    } catch (err) {
      appendLog(`[saves] IndexedDB unavailable: ${err}`);
      resolve(null);
    }
  });
  return saveDbPromise;
}

async function idbGetAllSaves() {
  const db = await openSaveDb();
  if (!db) return [];
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(SAVE_STORE_NAME, "readonly");
      const req = tx.objectStore(SAVE_STORE_NAME).getAll();
      req.onsuccess = () => resolve(req.result || []);
      req.onerror = () => resolve([]);
    } catch {
      resolve([]);
    }
  });
}

async function hydrateSavesFromIndexedDB() {
  const records = await idbGetAllSaves();
  let count = 0;
  for (const rec of records) {
    if (!rec || typeof rec.path !== "string" || !rec.data) continue;
    const bytes = rec.data instanceof Uint8Array ? rec.data : new Uint8Array(rec.data);
    vfs_write(rec.path, bytes);
    count++;
  }
  if (count > 0) {
    appendLog(`[saves] Завантажено ${count} файл(ів) збережень з IndexedDB.`);
  }
}

function syncSavesToIndexedDB() {
  let raw = "[]";
  try {
    raw = vfs_drain_save_events();
  } catch {
    return;
  }
  if (!raw || raw === "[]") return;
  let events;
  try {
    events = JSON.parse(raw);
  } catch {
    return;
  }
  if (!Array.isArray(events) || events.length === 0) return;

  const ops = [];
  for (const ev of events) {
    if (!ev || typeof ev.path !== "string") continue;
    if (ev.op === "delete") {
      ops.push({ path: ev.path, op: "delete" });
    } else {
      const bytes = vfs_read(ev.path);
      if (bytes) {
        ops.push({ path: ev.path, op: "write", data: new Uint8Array(bytes) });
      }
    }
  }
  if (!ops.length) return;

  saveSyncChain = saveSyncChain.then(async () => {
    const db = await openSaveDb();
    if (!db) return;
    await new Promise((resolve) => {
      try {
        const tx = db.transaction(SAVE_STORE_NAME, "readwrite");
        const store = tx.objectStore(SAVE_STORE_NAME);
        const now = Date.now();
        for (const item of ops) {
          if (item.op === "delete") {
            store.delete(item.path);
          } else {
            store.put({ path: item.path, data: item.data, updatedAt: now });
          }
        }
        tx.oncomplete = () => resolve();
        tx.onerror = () => resolve();
        tx.onabort = () => resolve();
      } catch {
        resolve();
      }
    });
  });
}

function bytesToBase64(bytes) {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

function base64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function exportSavesBackup() {
  syncSavesToIndexedDB();
  await saveSyncChain;
  const records = await idbGetAllSaves();
  if (!records.length) {
    showError("У IndexedDB ще немає збережень для експорту.");
    return;
  }
  const files = {};
  for (const rec of records) {
    const bytes = rec.data instanceof Uint8Array ? rec.data : new Uint8Array(rec.data);
    files[rec.path] = bytesToBase64(bytes);
  }
  const payload = JSON.stringify({ version: 1, exportedAt: new Date().toISOString(), files }, null, 2);
  const blob = new Blob([payload], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `gmvm-saves-${new Date().toISOString().slice(0, 10)}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  appendLog(`[saves] Експортовано ${records.length} файл(ів) збережень.`);
}

async function importSavesFiles(fileList) {
  const files = Array.from(fileList || []);
  if (!files.length) return;
  const db = await openSaveDb();
  if (!db) {
    showError("IndexedDB недоступна в цьому браузері.");
    return;
  }
  const activeSaveDir = (vm && typeof vm.save_dir === "function" && vm.save_dir()) || "__gmvm_saves/DELTARUNE";
  const toStore = [];

  for (const file of files) {
    if (file.name.toLowerCase().endsWith(".json")) {
      try {
        const parsed = JSON.parse(await file.text());
        if (parsed && parsed.files && typeof parsed.files === "object") {
          for (const [k, b64] of Object.entries(parsed.files)) {
            const path = k.startsWith("__gmvm_saves/") ? k : `${activeSaveDir}/${k.replace(/^\/+/, "")}`;
            toStore.push({ path, data: base64ToBytes(String(b64)) });
          }
          continue;
        }
      } catch {
        // Fall through and treat as a raw save file
      }
    }
    const bytes = new Uint8Array(await file.arrayBuffer());
    toStore.push({ path: `${activeSaveDir}/${file.name}`, data: bytes });
  }

  await new Promise((resolve) => {
    const tx = db.transaction(SAVE_STORE_NAME, "readwrite");
    const store = tx.objectStore(SAVE_STORE_NAME);
    const now = Date.now();
    for (const item of toStore) {
      store.put({ path: item.path, data: item.data, updatedAt: now });
      if (wasm) {
        vfs_write(item.path, item.data);
      }
    }
    tx.oncomplete = () => resolve();
    tx.onerror = () => resolve();
  });

  clearError();
  statsEl.textContent = `Імпортовано сейвів: ${toStore.length}`;
  appendLog(`[saves] Імпортовано ${toStore.length} файл(ів) у ${activeSaveDir}.`);
}

// HTML5 video decoder bridge (for GameMaker video_open / video_draw)
let videoEl = null;
let videoUrl = null;
let videoCanvas = null;
let videoCtx = null;

function destroyWebVideo() {
  if (videoEl) {
    videoEl.pause();
    videoEl.removeAttribute("src");
    videoEl.load();
    videoEl = null;
  }
  if (videoUrl) {
    URL.revokeObjectURL(videoUrl);
    videoUrl = null;
  }
  videoCanvas = null;
  videoCtx = null;
}

function syncWebVideo() {
  if (!vm) return;
  let cmd;
  while ((cmd = vm.poll_video_command()) !== undefined && cmd !== null) {
    if (cmd.startsWith("open:")) {
      destroyWebVideo();
      const vfsPath = cmd.slice(5);
      const bytes = vfs_read(vfsPath);
      if (!bytes || !bytes.length) {
        vm.push_video_ended();
        continue;
      }
      const blob = new Blob([bytes], { type: "video/mp4" });
      videoUrl = URL.createObjectURL(blob);
      videoEl = document.createElement("video");
      videoEl.muted = true;
      videoEl.playsInline = true;
      videoEl.preload = "auto";
      videoEl.src = videoUrl;
      videoEl.addEventListener("loadedmetadata", () => {
        if (!vm || !videoEl) return;
        const w = videoEl.videoWidth || 1280;
        const h = videoEl.videoHeight || 720;
        const dur = Number.isFinite(videoEl.duration) ? videoEl.duration * 1000 : 0;
        videoCanvas = document.createElement("canvas");
        videoCanvas.width = w;
        videoCanvas.height = h;
        videoCtx = videoCanvas.getContext("2d", { willReadFrequently: true });
        vm.push_video_meta(w, h, dur);
        videoEl.play().catch(() => {});
      });
      videoEl.addEventListener("ended", () => {
        if (vm && videoEl && !videoEl.loop) {
          vm.push_video_ended();
        }
      });
      videoEl.addEventListener("error", () => {
        if (vm) vm.push_video_ended();
      });
      videoEl.load();
    } else if (cmd === "close") {
      destroyWebVideo();
    } else if (cmd === "pause") {
      videoEl?.pause();
    } else if (cmd === "resume") {
      videoEl?.play().catch(() => {});
    } else if (cmd.startsWith("loop:")) {
      if (videoEl) videoEl.loop = cmd.slice(5) === "1";
    } else if (cmd.startsWith("seek:")) {
      const ms = parseFloat(cmd.slice(5));
      if (videoEl && Number.isFinite(ms)) videoEl.currentTime = Math.max(0, ms / 1000);
    }
  }
  if (videoEl && videoCtx && videoCanvas && videoEl.readyState >= 2) {
    const w = videoCanvas.width;
    const h = videoCanvas.height;
    if (w > 0 && h > 0) {
      videoCtx.drawImage(videoEl, 0, 0, w, h);
      const img = videoCtx.getImageData(0, 0, w, h);
      vm.push_video_frame(w, h, (videoEl.currentTime || 0) * 1000, img.data);
    }
  }
}

function showError(msg) {
  errorBanner.textContent = msg;
  errorBanner.style.display = "block";
}

function clearError() {
  errorBanner.textContent = "";
  errorBanner.style.display = "none";
}

function appendLog(text) {
  if (!text) return;
  logDrawer.textContent += (logDrawer.textContent ? "\n" : "") + text;
  logDrawer.scrollTop = logDrawer.scrollHeight;
}

function recreateCanvas() {
  const fresh = document.createElement("canvas");
  fresh.id = "screen";
  fresh.tabIndex = 0;
  fresh.width = canvas.width || 640;
  fresh.height = canvas.height || 480;
  canvas.replaceWith(fresh);
  canvas = fresh;
  attachCanvasListeners(canvas);
}

async function createWebGpuPresenter(targetCanvas) {
  if (!navigator.gpu) throw new Error("WebGPU не підтримується цим браузером");
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("WebGPU адаптер недоступний");
  const device = await adapter.requestDevice();
  const context = targetCanvas.getContext("webgpu");
  if (!context) throw new Error("Не вдалося отримати webgpu контекст");
  const format = navigator.gpu.getPreferredCanvasFormat();
  context.configure({ device, format, alphaMode: "opaque" });

  const shader = device.createShaderModule({
    code: `
      struct Out {
        @builtin(position) pos: vec4<f32>,
        @location(0) uv: vec2<f32>,
      };
      @vertex
      fn vs(@builtin(vertex_index) idx: u32) -> Out {
        var pos = array<vec2<f32>, 3>(
          vec2<f32>(-1.0, -3.0),
          vec2<f32>(-1.0, 1.0),
          vec2<f32>(3.0, 1.0)
        );
        var uv = array<vec2<f32>, 3>(
          vec2<f32>(0.0, 2.0),
          vec2<f32>(0.0, 0.0),
          vec2<f32>(2.0, 0.0)
        );
        var o: Out;
        o.pos = vec4<f32>(pos[idx], 0.0, 1.0);
        o.uv = uv[idx];
        return o;
      }
      @group(0) @binding(0) var samp: sampler;
      @group(0) @binding(1) var tex: texture_2d<f32>;
      @fragment
      fn fs(in: Out) -> @location(0) vec4<f32> {
        return textureSample(tex, samp, in.uv);
      }
    `,
  });

  const sampler = device.createSampler({
    magFilter: "nearest",
    minFilter: "nearest",
  });

  const bgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.FRAGMENT, sampler: {} },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: {} },
    ],
  });

  const pipeline = device.createRenderPipeline({
    layout: device.createPipelineLayout({ bindGroupLayouts: [bgl] }),
    vertex: { module: shader, entryPoint: "vs" },
    fragment: { module: shader, entryPoint: "fs", targets: [{ format }] },
    primitive: { topology: "triangle-list" },
  });

  let tex = null;
  let bindGroup = null;
  let texW = 0;
  let texH = 0;

  return {
    name: "webgpu",
    present(pixels, w, h) {
      if (targetCanvas.width !== w || targetCanvas.height !== h) {
        targetCanvas.width = w;
        targetCanvas.height = h;
      }
      if (!tex || texW !== w || texH !== h) {
        tex?.destroy();
        tex = device.createTexture({
          size: [w, h, 1],
          format: "rgba8unorm",
          usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
        });
        bindGroup = device.createBindGroup({
          layout: bgl,
          entries: [
            { binding: 0, resource: sampler },
            { binding: 1, resource: tex.createView() },
          ],
        });
        texW = w;
        texH = h;
      }
      device.queue.writeTexture(
        { texture: tex },
        pixels,
        { bytesPerRow: w * 4, rowsPerImage: h },
        [w, h, 1]
      );
      const encoder = device.createCommandEncoder();
      const pass = encoder.beginRenderPass({
        colorAttachments: [
          {
            view: context.getCurrentTexture().createView(),
            loadOp: "clear",
            storeOp: "store",
            clearValue: { r: 0, g: 0, b: 0, a: 1 },
          },
        ],
      });
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, bindGroup);
      pass.draw(3);
      pass.end();
      device.queue.submit([encoder.finish()]);
    },
    destroy() {
      tex?.destroy();
    },
  };
}

function createWebGlPresenter(targetCanvas) {
  const gl =
    targetCanvas.getContext("webgl2", { alpha: false, antialias: false }) ||
    targetCanvas.getContext("webgl", { alpha: false, antialias: false });
  if (!gl) throw new Error("WebGL недоступний");

  const vsSrc = `
    attribute vec2 a_pos;
    varying vec2 v_uv;
    void main() {
      gl_Position = vec4(a_pos, 0.0, 1.0);
      v_uv = vec2((a_pos.x + 1.0) * 0.5, (1.0 - a_pos.y) * 0.5);
    }
  `;
  const fsSrc = `
    precision mediump float;
    varying vec2 v_uv;
    uniform sampler2D u_tex;
    void main() {
      gl_FragColor = texture2D(u_tex, v_uv);
    }
  `;

  function compile(type, src) {
    const sh = gl.createShader(type);
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(sh) || "Shader compile error");
    }
    return sh;
  }

  const prog = gl.createProgram();
  gl.attachShader(prog, compile(gl.VERTEX_SHADER, vsSrc));
  gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, fsSrc));
  gl.linkProgram(prog);
  gl.useProgram(prog);

  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
    gl.STATIC_DRAW
  );
  const loc = gl.getAttribLocation(prog, "a_pos");
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

  const tex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  let texW = 0;
  let texH = 0;

  return {
    name: "webgl",
    present(pixels, w, h) {
      if (targetCanvas.width !== w || targetCanvas.height !== h) {
        targetCanvas.width = w;
        targetCanvas.height = h;
      }
      gl.viewport(0, 0, w, h);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      if (texW !== w || texH !== h) {
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
        texW = w;
        texH = h;
      } else {
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      }
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    },
    destroy() {
      gl.deleteTexture(tex);
      gl.deleteBuffer(buf);
      gl.deleteProgram(prog);
    },
  };
}

function createCanvasPresenter(targetCanvas) {
  const ctx = targetCanvas.getContext("2d", { alpha: false });
  if (!ctx) throw new Error("Canvas 2D недоступний");
  let imageData = null;
  return {
    name: "canvas",
    present(pixels, w, h) {
      if (targetCanvas.width !== w || targetCanvas.height !== h || !imageData) {
        targetCanvas.width = w;
        targetCanvas.height = h;
        imageData = ctx.createImageData(w, h);
      }
      imageData.data.set(pixels);
      ctx.putImageData(imageData, 0, 0);
    },
    destroy() {
      imageData = null;
    },
  };
}

async function initRenderer(preferred, allowFallback = true) {
  presenter?.destroy?.();
  presenter = null;

  const order = allowFallback
    ? [preferred, "webgpu", "webgl", "canvas"].filter((v, i, a) => a.indexOf(v) === i)
    : [preferred];

  let lastErr = null;
  for (const kind of order) {
    recreateCanvas();
    try {
      if (kind === "webgpu") {
        presenter = await createWebGpuPresenter(canvas);
      } else if (kind === "webgl") {
        presenter = createWebGlPresenter(canvas);
      } else {
        presenter = createCanvasPresenter(canvas);
      }
      activeBackend = kind;
      rendererSelect.value = kind;
      if (vm) renderFrame();
      return;
    } catch (err) {
      lastErr = err;
    }
  }
  if (lastErr) {
    showError(`Не вдалося увімкнути ${preferred}: ${lastErr}`);
  }
}

function ensureAudio(sampleRate) {
  if (muted) return null;
  if (!audioCtx) {
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtx) return null;
    audioCtx = new AudioCtx({ sampleRate });
    nextAudioTime = audioCtx.currentTime;
  }
  if (audioCtx.state === "suspended") {
    audioCtx.resume().catch(() => {});
  }
  return audioCtx;
}

function queueAudio() {
  if (!vm || !wasm || muted) return;
  const len = vm.audio_len();
  if (len < 2) return;
  const ptr = vm.audio_ptr();
  if (!ptr) return;

  const sampleRate = vm.sample_rate() || 44100;
  const actx = ensureAudio(sampleRate);
  if (!actx) return;

  const interleaved = new Float32Array(wasm.memory.buffer, ptr, len);
  const frames = len >> 1;
  const buffer = actx.createBuffer(2, frames, sampleRate);
  const left = buffer.getChannelData(0);
  const right = buffer.getChannelData(1);
  for (let i = 0; i < frames; i++) {
    left[i] = interleaved[i * 2];
    right[i] = interleaved[i * 2 + 1];
  }

  const now = actx.currentTime;
  if (nextAudioTime < now || nextAudioTime > now + 0.25) {
    nextAudioTime = now + 0.02;
  }
  const src = actx.createBufferSource();
  src.buffer = buffer;
  src.connect(actx.destination);
  src.start(nextAudioTime);
  nextAudioTime += buffer.duration;
}

let lastCaption = "";

function applyGameIcon() {
  if (!vm || !wasm) return;
  const w = vm.icon_width();
  const h = vm.icon_height();
  const ptr = vm.icon_ptr();
  const len = vm.icon_len();
  if (!w || !h || !ptr || len < w * h * 4) return;
  const rgba = new Uint8ClampedArray(wasm.memory.buffer, ptr, w * h * 4);
  const off = document.createElement("canvas");
  off.width = w;
  off.height = h;
  const octx = off.getContext("2d");
  if (!octx) return;
  octx.putImageData(new ImageData(new Uint8ClampedArray(rgba), w, h), 0, 0);
  const url = off.toDataURL("image/png");
  if (faviconEl) faviconEl.href = url;
  if (iconEl) {
    iconEl.src = url;
    iconEl.classList.add("visible");
  }
}

function renderFrame() {
  if (!vm || !wasm || !presenter) return;
  const w = vm.width();
  const h = vm.height();
  const len = vm.frame_len();
  const ptr = vm.frame_ptr();
  if (!w || !h || !ptr || len < w * h * 4) return;
  const pixels = new Uint8Array(wasm.memory.buffer, ptr, w * h * 4);
  presenter.present(pixels, w, h);
}

function stopLoop() {
  if (rafId) {
    cancelAnimationFrame(rafId);
    rafId = 0;
  }
  destroyWebVideo();
}

function loop(now) {
  rafId = requestAnimationFrame(loop);
  if (!vm || paused) {
    lastTime = now;
    lastTickTime = now;
    return;
  }

  const dt = Math.min((now - lastTime) / 1000, 0.1);
  lastTime = now;
  const targetFps = Math.max(vm.frame_rate() || 30, 1);
  const step = 1 / targetFps;
  accumulator += dt;

  let stepped = false;
  let maxSteps = 2;
  while (accumulator >= step && maxSteps-- > 0) {
    const tickNow = performance.now();
    const deltaUs = lastTickTime > 0 ? Math.max(0, (tickNow - lastTickTime) * 1000) : step * 1_000_000;
    lastTickTime = tickNow;
    try {
      syncWebVideo();
      vm.set_delta_time_us(deltaUs);
      vm.tick();
      syncWebVideo();
      syncSavesToIndexedDB();
    } catch (err) {
      paused = true;
      btnPause.textContent = "Продовжити";
      showError(`Помилка VM: ${err}`);
      return;
    }
    queueAudio();
    const logs = vm.drain_logs();
    if (logs) appendLog(logs);
    accumulator -= step;
    stepped = true;

    if (vm.ended()) {
      paused = true;
      statsEl.textContent = "Гру завершено";
      break;
    }
  }
  if (accumulator > step) {
    accumulator = step;
  }

  if (stepped) {
    renderFrame();
    fpsFrames++;
    const cap = vm.caption();
    if (cap && cap !== lastCaption) {
      lastCaption = cap;
      titleEl.textContent = cap;
      document.title = `${cap} — gmvm-rs`;
      applyGameIcon();
    }
  }

  fpsTimer += dt;
  if (fpsTimer >= 0.5) {
    currentFps = Math.round(fpsFrames / fpsTimer);
    fpsFrames = 0;
    fpsTimer = 0;
    statsEl.textContent = `${canvas.width}×${canvas.height} · ${currentFps}/${Math.round(targetFps)} FPS (${activeBackend.toUpperCase()})`;
  }
}

async function startVmUi(label) {
  if (!presenter) {
    await initRenderer("webgpu", true);
  }
  // Ensure desktop-class display dimensions so portrait mobile doesn't distort game scaling
  const dispW = Math.max(Math.round((window.screen.width || 1280) * (window.devicePixelRatio || 1)), 1280);
  const dispH = Math.max(Math.round((window.screen.height || 720) * (window.devicePixelRatio || 1)), 720);
  vm.set_display_size(dispW, dispH);

  const cap = vm.caption();
  lastCaption = cap || label;
  titleEl.textContent = lastCaption;
  document.title = cap ? `${cap} — gmvm-rs` : "gmvm-rs 27.1.1 (stable release) Web Player";
  applyGameIcon();

  const logs = vm.drain_logs();
  if (logs) appendLog(logs);

  dropzone.classList.add("hidden");
  paused = false;
  btnPause.disabled = false;
  btnPause.textContent = "Пауза";
  btnMute.disabled = false;
  btnFs.disabled = false;

  renderFrame();
  canvas.focus();

  lastTime = performance.now();
  lastTickTime = lastTime;
  accumulator = 0;
  fpsFrames = 0;
  fpsTimer = 0;
  rafId = requestAnimationFrame(loop);
}

async function ensureWasm() {
  if (!wasm) {
    wasm = await init();
  }
}

async function loadGameFile(file) {
  clearError();
  stopLoop();
  if (vm) {
    vm.free();
    vm = null;
  }

  statsEl.textContent = `Завантаження ${file.name}…`;
  try {
    await ensureWasm();
    servedBundleMounted = false;
    vfs_clear();
    await hydrateSavesFromIndexedDB();
    const bytes = new Uint8Array(await file.arrayBuffer());
    vfs_write(file.name, bytes);
    vm = WebVm.from_vfs(file.name);
    syncSavesToIndexedDB();
    await startVmUi(file.name);
  } catch (err) {
    showError(`Не вдалося запустити ${file.name}: ${err}`);
    statsEl.textContent = "Помилка запуску";
  }
}

function pickEntryArchive(relPaths) {
  const priority = ["data.win", "game.ios", "data.ios", "game.unx", "game.droid"];
  const archives = relPaths.filter((p) => {
    const l = p.toLowerCase();
    return l.endsWith(".win") || l.endsWith(".ios") || l.endsWith(".unx") || l.endsWith(".droid");
  });
  if (!archives.length) return null;

  archives.sort((a, b) => {
    const da = a.split("/").length;
    const db = b.split("/").length;
    if (da !== db) return da - db;
    const ba = a.split("/").pop().toLowerCase();
    const bb = b.split("/").pop().toLowerCase();
    const pa = priority.indexOf(ba);
    const pb = priority.indexOf(bb);
    const ra = pa === -1 ? 99 : pa;
    const rb = pb === -1 ? 99 : pb;
    if (ra !== rb) return ra - rb;
    return a.localeCompare(b);
  });
  return archives[0];
}

function stripCommonRoot(entries) {
  const splitPaths = entries.map((e) => e.path.replace(/^\/+/, "").split("/").filter(Boolean));
  let stripPrefix = false;
  if (splitPaths.length && splitPaths.every((parts) => parts.length > 1)) {
    const first = splitPaths[0][0];
    if (splitPaths.every((parts) => parts[0] === first)) {
      stripPrefix = true;
    }
  }
  return entries.map((e, i) => ({
    ...e,
    relPath: (stripPrefix ? splitPaths[i].slice(1) : splitPaths[i]).join("/"),
  }));
}

async function mountAndStartEntries(entries, readerFn) {
  clearError();
  stopLoop();
  if (vm) {
    vm.free();
    vm = null;
  }

  if (!entries.length) return;
  const normalized = stripCommonRoot(entries);
  const entryArchive = pickEntryArchive(normalized.map((e) => e.relPath));
  if (!entryArchive) {
    showError("Не знайдено data.win, game.ios, game.unx або game.droid у вибраних файлах.");
    statsEl.textContent = "Не знайдено файл гри";
    return;
  }

  try {
    await ensureWasm();
    vfs_clear();
    await hydrateSavesFromIndexedDB();
    for (let i = 0; i < normalized.length; i++) {
      const item = normalized[i];
      if (!item.relPath) continue;
      if (i % 10 === 0 || i + 1 === normalized.length) {
        statsEl.textContent = `Завантаження файлів: ${i + 1}/${normalized.length}…`;
      }
      const bytes = await readerFn(item);
      vfs_write(item.relPath, bytes);
    }
    statsEl.textContent = `Запуск ${entryArchive}…`;
    vm = WebVm.from_vfs(entryArchive);
    syncSavesToIndexedDB();
    await startVmUi(entryArchive);
  } catch (err) {
    showError(`Не вдалося запустити (${entryArchive}): ${err}`);
    statsEl.textContent = "Помилка запуску";
  }
}

async function loadGameFolder(entries) {
  await mountAndStartEntries(entries, async (item) => new Uint8Array(await item.file.arrayBuffer()));
}

async function unpackZipAndRun(file) {
  statsEl.textContent = `Читання ${file.name}…`;
  try {
    const buf = await file.arrayBuffer();
    const view = new DataView(buf);
    const bytes = new Uint8Array(buf);
    const dec = new TextDecoder("utf-8");

    let eocd = -1;
    for (let i = bytes.length - 22; i >= Math.max(0, bytes.length - 65558); i--) {
      if (view.getUint32(i, true) === 0x06054b50) {
        eocd = i;
        break;
      }
    }
    if (eocd === -1) {
      throw new Error("Некоректний ZIP-архів (EOCD не знайдено)");
    }

    const totalEntries = view.getUint16(eocd + 10, true);
    let cdOffset = view.getUint32(eocd + 16, true);
    const zipEntries = [];

    for (let idx = 0; idx < totalEntries; idx++) {
      if (view.getUint32(cdOffset, true) !== 0x02014b50) break;
      const method = view.getUint16(cdOffset + 10, true);
      const compSize = view.getUint32(cdOffset + 20, true);
      const nameLen = view.getUint16(cdOffset + 28, true);
      const extraLen = view.getUint16(cdOffset + 30, true);
      const commentLen = view.getUint16(cdOffset + 32, true);
      const localOffset = view.getUint32(cdOffset + 42, true);
      const name = dec.decode(bytes.subarray(cdOffset + 46, cdOffset + 46 + nameLen));
      cdOffset += 46 + nameLen + extraLen + commentLen;

      if (!name.endsWith("/")) {
        zipEntries.push({ path: name, method, compSize, localOffset });
      }
    }

    await mountAndStartEntries(zipEntries, async (item) => {
      const lfh = item.localOffset;
      if (view.getUint32(lfh, true) !== 0x04034b50) {
        throw new Error(`Пошкоджений заголовок для ${item.path}`);
      }
      const lNameLen = view.getUint16(lfh + 26, true);
      const lExtraLen = view.getUint16(lfh + 28, true);
      const dataStart = lfh + 30 + lNameLen + lExtraLen;
      const compSlice = bytes.subarray(dataStart, dataStart + item.compSize);

      if (item.method === 0) {
        return compSlice;
      }
      if (item.method === 8) {
        if (typeof DecompressionStream === "undefined") {
          throw new Error("Браузер не підтримує DecompressionStream(deflate-raw)");
        }
        const stream = new Blob([compSlice]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
        const out = await new Response(stream).arrayBuffer();
        return new Uint8Array(out);
      }
      throw new Error(`Непідтримуваний метод стиснення (${item.method}) для ${item.path}`);
    });
  } catch (err) {
    showError(`Помилка ZIP: ${err}`);
    statsEl.textContent = "Помилка ZIP";
  }
}

async function collectDroppedEntries(dataTransfer) {
  const items = Array.from(dataTransfer.items || []);
  const results = [];

  async function walkEntry(entry, prefix) {
    if (entry.isFile) {
      const file = await new Promise((resolve, reject) => entry.file(resolve, reject));
      results.push({ path: prefix ? `${prefix}/${entry.name}` : entry.name, file });
    } else if (entry.isDirectory) {
      const reader = entry.createReader();
      const dirPath = prefix ? `${prefix}/${entry.name}` : entry.name;
      while (true) {
        const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
        if (!batch.length) break;
        for (const child of batch) {
          await walkEntry(child, dirPath);
        }
      }
    }
  }

  if (items.length && typeof items[0].webkitGetAsEntry === "function") {
    let hasDir = false;
    const roots = [];
    for (const item of items) {
      const entry = item.webkitGetAsEntry();
      if (entry) {
        if (entry.isDirectory) hasDir = true;
        roots.push(entry);
      }
    }
    if (hasDir || roots.length > 1) {
      for (const entry of roots) {
        await walkEntry(entry, "");
      }
      return { isFolder: true, entries: results };
    }
  }

  const files = Array.from(dataTransfer.files || []);
  if (files.length === 1) {
    return { isFolder: false, file: files[0] };
  }
  return {
    isFolder: true,
    entries: files.map((f) => ({ path: f.webkitRelativePath || f.name, file: f })),
  };
}

const CYRILLIC_TO_VK = {
  "й": 81, "ц": 87, "у": 69, "к": 82, "е": 84, "н": 89, "г": 85, "ш": 73, "щ": 79, "з": 80,
  "ф": 65, "і": 83, "ы": 83, "в": 68, "а": 70, "п": 71, "р": 72, "о": 74, "л": 75, "д": 76,
  "я": 90, "ч": 88, "с": 67, "м": 86, "и": 66, "т": 78, "ь": 77,
};

function mapKeyCode(e) {
  const code = e.code || "";
  if (code === "ArrowLeft") return 37;
  if (code === "ArrowUp") return 38;
  if (code === "ArrowRight") return 39;
  if (code === "ArrowDown") return 40;
  if (code === "Enter" || code === "NumpadEnter") return 13;
  if (code === "ShiftLeft" || code === "ShiftRight") return 16;
  if (code === "ControlLeft" || code === "ControlRight") return 17;
  if (code === "AltLeft" || code === "AltRight") return 18;
  if (code === "Escape") return 27;
  if (code === "Space") return 32;
  if (code === "Backspace") return 8;
  if (code === "Tab") return 9;
  if (code === "Insert") return 45;
  if (code === "Delete") return 46;
  if (code === "Home") return 36;
  if (code === "End") return 35;
  if (code === "PageUp") return 33;
  if (code === "PageDown") return 34;
  if (code === "Backquote") return 192;
  if (code === "Minus") return 189;
  if (code === "Equal") return 187;
  if (code === "BracketLeft") return 219;
  if (code === "BracketRight") return 221;
  if (code === "Backslash") return 220;
  if (code === "Semicolon") return 186;
  if (code === "Quote") return 222;
  if (code === "Comma") return 188;
  if (code === "Period") return 190;
  if (code === "Slash") return 191;
  if (code.startsWith("Key") && code.length === 4) {
    return code.charCodeAt(3);
  }
  if (code.startsWith("Digit") && code.length === 6) {
    return code.charCodeAt(5);
  }
  if (code.startsWith("Numpad") && code.length === 7) {
    const d = code.charCodeAt(6) - 48;
    if (d >= 0 && d <= 9) return 96 + d;
  }
  if (code.startsWith("F") && code.length <= 3) {
    const n = parseInt(code.slice(1), 10);
    if (n >= 1 && n <= 12) return 111 + n;
  }
  const key = e.key || "";
  if (key.length === 1) {
    const lower = key.toLowerCase();
    if (CYRILLIC_TO_VK[lower]) return CYRILLIC_TO_VK[lower];
    const ch = lower.toUpperCase().charCodeAt(0);
    if ((ch >= 65 && ch <= 90) || (ch >= 48 && ch <= 57)) return ch;
  }
  if (key === "ArrowLeft") return 37;
  if (key === "ArrowUp") return 38;
  if (key === "ArrowRight") return 39;
  if (key === "ArrowDown") return 40;
  if (key === "Enter") return 13;
  if (key === "Shift") return 16;
  if (key === "Control") return 17;
  if (key === "Alt") return 18;
  if (key === "Escape") return 27;
  if (key === " ") return 32;
  if (key === "Backspace") return 8;
  if (key === "Tab") return 9;
  return e.keyCode || 0;
}

window.addEventListener("keydown", (e) => {
  if (!vm) return;
  if (document.activeElement && document.activeElement.tagName === "SELECT") return;
  const vk = mapKeyCode(e);
  if (!vk) return;
  if ([37, 38, 39, 40, 32, 8, 9].includes(vk)) {
    e.preventDefault();
  }
  if (!e.repeat) {
    vm.key(vk, true);
  }
  if (audioCtx && audioCtx.state === "suspended") {
    audioCtx.resume().catch(() => {});
  }
});

window.addEventListener("keyup", (e) => {
  if (!vm) return;
  const vk = mapKeyCode(e);
  if (!vk) return;
  vm.key(vk, false);
});

window.addEventListener("blur", () => {
  resetJoystick();
  if (vm) vm.clear_input();
});

document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    resetJoystick();
    syncSavesToIndexedDB();
    if (vm) vm.clear_input();
  }
});

window.addEventListener("pagehide", () => {
  syncSavesToIndexedDB();
});

function canvasCoords(e, target) {
  const rect = target.getBoundingClientRect();
  if (!rect.width || !rect.height) return [0, 0];
  const x = ((e.clientX - rect.left) * target.width) / rect.width;
  const y = ((e.clientY - rect.top) * target.height) / rect.height;
  return [x, y];
}

function attachCanvasListeners(target) {
  target.addEventListener("mousemove", (e) => {
    if (!vm) return;
    const [x, y] = canvasCoords(e, target);
    vm.mouse_move(x, y);
  });

  target.addEventListener("mousedown", (e) => {
    if (!vm) return;
    target.focus();
    const [x, y] = canvasCoords(e, target);
    vm.mouse_move(x, y);
    const btn = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 3 : 0;
    if (btn) vm.mouse_button(btn, true);
  });

  target.addEventListener("wheel", (e) => {
    if (!vm) return;
    e.preventDefault();
    vm.mouse_wheel(e.deltaY < 0 ? 1 : -1);
  }, { passive: false });

  target.addEventListener("contextmenu", (e) => e.preventDefault());
}

attachCanvasListeners(canvas);

window.addEventListener("mouseup", (e) => {
  if (!vm) return;
  const btn = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 3 : 0;
  if (btn) vm.mouse_button(btn, false);
});

rendererSelect.addEventListener("change", () => {
  clearError();
  rendererSelect.blur();
  initRenderer(rendererSelect.value, false);
  canvas.focus();
});

// Initialize default renderer (WebGPU with automatic WebGL/Canvas fallback)
initRenderer("webgpu", true);

// File, ZIP, Folder inputs + drag-and-drop
fileInput.addEventListener("change", (e) => {
  const files = Array.from(e.target.files || []);
  if (files.length === 1) {
    if (files[0].name.toLowerCase().endsWith(".zip")) {
      unpackZipAndRun(files[0]);
    } else {
      loadGameFile(files[0]);
    }
  } else if (files.length > 1) {
    loadGameFolder(files.map((f) => ({ path: f.webkitRelativePath || f.name, file: f })));
  }
  fileInput.value = "";
});

zipInput.addEventListener("change", (e) => {
  const file = e.target.files?.[0];
  if (file) unpackZipAndRun(file);
  zipInput.value = "";
});

dirInput.addEventListener("change", (e) => {
  const files = Array.from(e.target.files || []);
  if (files.length) {
    loadGameFolder(files.map((f) => ({ path: f.webkitRelativePath || f.name, file: f })));
  }
  dirInput.value = "";
});

for (const ev of ["dragenter", "dragover"]) {
  stage.addEventListener(ev, (e) => {
    e.preventDefault();
    dropzone.classList.add("dragover");
  });
}
for (const ev of ["dragleave", "drop"]) {
  stage.addEventListener(ev, (e) => {
    e.preventDefault();
    dropzone.classList.remove("dragover");
  });
}
stage.addEventListener("drop", async (e) => {
  if (!e.dataTransfer) return;
  const dropped = await collectDroppedEntries(e.dataTransfer);
  if (dropped.isFolder) {
    await loadGameFolder(dropped.entries);
  } else if (dropped.file) {
    if (dropped.file.name.toLowerCase().endsWith(".zip")) {
      await unpackZipAndRun(dropped.file);
    } else {
      await loadGameFile(dropped.file);
    }
  }
});

// Toolbar buttons
btnPause.addEventListener("click", () => {
  if (!vm) return;
  paused = !paused;
  btnPause.textContent = paused ? "Продовжити" : "Пауза";
  if (!paused) {
    lastTime = performance.now();
    canvas.focus();
  }
});

btnMute.addEventListener("click", () => {
  muted = !muted;
  btnMute.textContent = muted ? "Звук: Вимк" : "Звук: Увімк";
  if (muted && audioCtx) {
    audioCtx.suspend().catch(() => {});
  } else if (!muted && audioCtx) {
    audioCtx.resume().catch(() => {});
  }
  btnMute.blur();
  canvas.focus();
});

btnTouch.addEventListener("click", () => {
  touchControls.classList.toggle("visible");
  btnTouch.blur();
  canvas.focus();
});

btnLogs.addEventListener("click", () => {
  logDrawer.classList.toggle("open");
  btnLogs.blur();
  canvas.focus();
});

btnFs.addEventListener("click", () => {
  if (!document.fullscreenElement) {
    stage.requestFullscreen?.().catch(() => {});
  } else {
    document.exitFullscreen?.().catch(() => {});
  }
  btnFs.blur();
  canvas.focus();
});

if (window.matchMedia?.("(pointer: coarse)").matches) {
  touchControls.classList.add("visible");
}

if (btnExportSaves) {
  btnExportSaves.addEventListener("click", () => {
    exportSavesBackup().catch((err) => showError(`Помилка експорту: ${err}`));
    btnExportSaves.blur();
    canvas.focus();
  });
}

if (importSavesInput) {
  importSavesInput.addEventListener("change", (e) => {
    importSavesFiles(e.target.files).catch((err) => showError(`Помилка імпорту: ${err}`));
    importSavesInput.value = "";
  });
}

// Virtual 8-way touch joystick (replaces discrete D-pad buttons)
let joyPointerId = null;
const joyState = { left: false, right: false, up: false, down: false };
const JOY_VK = { left: 37, up: 38, right: 39, down: 40 };
const joyDirEls = touchJoystick
  ? {
      up: touchJoystick.querySelector('[data-dir="up"]'),
      down: touchJoystick.querySelector('[data-dir="down"]'),
      left: touchJoystick.querySelector('[data-dir="left"]'),
      right: touchJoystick.querySelector('[data-dir="right"]'),
    }
  : {};

function applyJoystickDirs(left, right, up, down) {
  const next = { left, right, up, down };
  for (const dir of ["left", "right", "up", "down"]) {
    if (joyState[dir] !== next[dir]) {
      joyState[dir] = next[dir];
      if (vm) vm.key(JOY_VK[dir], next[dir]);
      joyDirEls[dir]?.classList.toggle("on", next[dir]);
    }
  }
}

function resetJoystick() {
  joyPointerId = null;
  if (touchJoystick) touchJoystick.classList.remove("active");
  if (joystickKnob) joystickKnob.style.transform = "translate3d(0, 0, 0)";
  applyJoystickDirs(false, false, false, false);
}

function updateJoystickFromPoint(clientX, clientY) {
  if (!touchJoystick || !joystickKnob) return;
  const rect = touchJoystick.getBoundingClientRect();
  const cx = rect.left + rect.width * 0.5;
  const cy = rect.top + rect.height * 0.5;
  const maxRadius = Math.max(24, rect.width * 0.5 - 28);
  const deadzone = Math.max(10, maxRadius * 0.24);

  const dx = clientX - cx;
  const dy = clientY - cy;
  const dist = Math.hypot(dx, dy);

  const clamped = Math.min(dist, maxRadius);
  const kx = dist > 0.001 ? (dx / dist) * clamped : 0;
  const ky = dist > 0.001 ? (dy / dist) * clamped : 0;
  joystickKnob.style.transform = `translate3d(${kx.toFixed(1)}px, ${ky.toFixed(1)}px, 0)`;

  if (dist < deadzone) {
    applyJoystickDirs(false, false, false, false);
    return;
  }
  const nx = dx / dist;
  const ny = dy / dist;
  // 8-way sectors (cos(67.5 deg) ≈ 0.3827 gives smooth cardinal + diagonal control)
  const threshold = 0.3827;
  applyJoystickDirs(nx < -threshold, nx > threshold, ny < -threshold, ny > threshold);
}

if (touchJoystick) {
  touchJoystick.addEventListener("pointerdown", (e) => {
    if (joyPointerId !== null) return;
    e.preventDefault();
    joyPointerId = e.pointerId;
    touchJoystick.setPointerCapture?.(e.pointerId);
    touchJoystick.classList.add("active");
    updateJoystickFromPoint(e.clientX, e.clientY);
    if (audioCtx && audioCtx.state === "suspended") {
      audioCtx.resume().catch(() => {});
    }
  });

  touchJoystick.addEventListener("pointermove", (e) => {
    if (e.pointerId !== joyPointerId) return;
    e.preventDefault();
    updateJoystickFromPoint(e.clientX, e.clientY);
  });

  const endJoy = (e) => {
    if (e.pointerId !== joyPointerId) return;
    e.preventDefault();
    if (touchJoystick.hasPointerCapture?.(e.pointerId)) {
      touchJoystick.releasePointerCapture(e.pointerId);
    }
    resetJoystick();
  };
  touchJoystick.addEventListener("pointerup", endJoy);
  touchJoystick.addEventListener("pointercancel", endJoy);
}

for (const btn of document.querySelectorAll(".tbtn")) {
  const vk = parseInt(btn.dataset.vk, 10);
  const down = (e) => {
    e.preventDefault();
    btn.setPointerCapture?.(e.pointerId);
    btn.classList.add("active");
    if (vm) vm.key(vk, true);
    if (audioCtx && audioCtx.state === "suspended") {
      audioCtx.resume().catch(() => {});
    }
  };
  const up = (e) => {
    e.preventDefault();
    if (btn.hasPointerCapture?.(e.pointerId)) {
      btn.releasePointerCapture(e.pointerId);
    }
    btn.classList.remove("active");
    if (vm) vm.key(vk, false);
  };
  btn.addEventListener("pointerdown", down);
  btn.addEventListener("pointerup", up);
  btn.addEventListener("pointercancel", up);
}


// ============================================================================
// Built-in `gmvm serve` Auto-Loader & Instant Chapter Switcher (Shared Full VFS)
// ============================================================================
const serverGameSelect = document.getElementById("server-game-select");
let servedGamesList = [];
let servedBundleFiles = [];
let servedBundleMounted = false;

async function startFromMountedVfs(entryArchive, label) {
  clearError();
  stopLoop();
  if (vm) {
    vm.free();
    vm = null;
  }
  try {
    await ensureWasm();
    statsEl.textContent = `Запуск ${label || entryArchive}…`;
    vm = WebVm.from_vfs(entryArchive);
    syncSavesToIndexedDB();
    await startVmUi(entryArchive);
  } catch (err) {
    showError(`Не вдалося запустити (${entryArchive}): ${err}`);
    statsEl.textContent = "Помилка запуску";
  }
}

async function mountServedBundleOnce() {
  if (servedBundleMounted) return;
  clearError();
  stopLoop();
  if (vm) {
    vm.free();
    vm = null;
  }
  await ensureWasm();
  vfs_clear();
  await hydrateSavesFromIndexedDB();

  const total = servedBundleFiles.length;
  let done = 0;
  let nextIdx = 0;
  const concurrency = Math.min(8, Math.max(1, total));

  async function worker() {
    while (nextIdx < total) {
      const idx = nextIdx++;
      const item = servedBundleFiles[idx];
      const resp = await fetch(item.url);
      if (!resp.ok) throw new Error(`HTTP ${resp.status} for ${item.path}`);
      const bytes = new Uint8Array(await resp.arrayBuffer());
      vfs_write(item.path, bytes);
      done++;
      if (done % 8 === 0 || done === total) {
        statsEl.textContent = `Завантаження файлів: ${done}/${total}…`;
      }
    }
  }

  await Promise.all(Array.from({ length: concurrency }, () => worker()));
  servedBundleMounted = true;
}

async function loadServedGameById(id) {
  const game = servedGamesList.find((g) => String(g.id) === String(id));
  if (!game) return;
  if (audioCtx && audioCtx.state === "suspended") {
    audioCtx.resume().catch(() => {});
  }
  try {
    if (servedBundleFiles.length > 0) {
      await mountServedBundleOnce();
      await startFromMountedVfs(game.entry || game.archive || "data.win", game.name);
      return;
    }
    // Fallback for legacy per-game files format
    if (Array.isArray(game.files) && game.files.length) {
      statsEl.textContent = `Завантаження ${game.name}…`;
      const entries = game.files.map((f) => ({ path: f.path, url: f.url }));
      await mountAndStartEntries(entries, async (item) => {
        const resp = await fetch(item.url);
        if (!resp.ok) throw new Error(`HTTP ${resp.status} for ${item.path}`);
        return new Uint8Array(await resp.arrayBuffer());
      });
    }
  } catch (err) {
    showError(`Помилка завантаження ${game.name}: ${err}`);
    statsEl.textContent = "Помилка завантаження";
  }
}

async function initServedGames() {
  try {
    const resp = await fetch("/api/games", { cache: "no-store" });
    if (!resp.ok) return;
    const data = await resp.json();
    if (!data || !Array.isArray(data.games) || data.games.length === 0) return;
    servedGamesList = data.games;
    servedBundleFiles = Array.isArray(data.bundleFiles) ? data.bundleFiles : [];
    servedBundleMounted = false;
    if (serverGameSelect) {
      serverGameSelect.innerHTML = "";
      for (const g of servedGamesList) {
        const opt = document.createElement("option");
        opt.value = g.id;
        opt.textContent = g.name;
        serverGameSelect.appendChild(opt);
      }
      serverGameSelect.style.display = "inline-block";
      serverGameSelect.addEventListener("change", () => {
        loadServedGameById(serverGameSelect.value);
      });
    }
    await loadServedGameById(servedGamesList[0].id);
  } catch {
    // Running on a plain static server without `gmvm serve` API — ignore silently.
  }
}

initServedGames();
