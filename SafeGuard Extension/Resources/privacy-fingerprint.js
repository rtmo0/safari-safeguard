// Safe Guard privacy: a little noise in what canvas, WebGL and Web Audio read
// back, so the picture or sound a page draws cannot serve as a fingerprint of
// this Mac. The noise is new for every page load and the same within one, so a
// page that reads twice sees the same thing. The site's exceptions turn it off.
(() => {
  try {
    const seed = crypto.getRandomValues(new Uint32Array(1))[0];
    const mix = (index) => {
      let h = (seed ^ Math.imul(index + 1, 0x9e3779b1)) >>> 0;
      h ^= h >>> 16; h = Math.imul(h, 0x85ebca6b);
      h ^= h >>> 13; h = Math.imul(h, 0xc2b2ae35);
      h ^= h >>> 16;
      return h >>> 0;
    };
    const MAX_PIXELS = 16 * 1024 * 1024;

    // About one pixel in 32 changes its lowest bit in one colour.
    const noisePixels = (data) => {
      if (!data || data.length > MAX_PIXELS * 4) return;
      for (let i = 0; i + 3 < data.length; i += 4) {
        const h = mix(i >>> 2);
        if ((h & 31) !== 0 || data[i + 3] === 0) continue;
        const channel = i + ((h >>> 5) % 3);
        data[channel] ^= 1;
      }
    };

    // Replaced functions read as the browser's own: their source text, name and
    // length are the originals'.
    const nativeToString = Function.prototype.toString;
    const masks = new WeakMap();
    const toString = { toString() { return Reflect.apply(nativeToString, masks.has(this) ? masks.get(this) : this, []); } }.toString;
    masks.set(toString, nativeToString);
    Object.defineProperty(Function.prototype, "toString", { value: toString, writable: true, configurable: true, enumerable: false });
    const mask = (fake, real) => {
      masks.set(fake, real);
      try {
        Object.defineProperty(fake, "name", { value: real.name, configurable: true });
        Object.defineProperty(fake, "length", { value: real.length, configurable: true });
      } catch (_error) {}
      return fake;
    };

    const wrap = (proto, name, makeBody) => {
      if (!proto) return null;
      const descriptor = Object.getOwnPropertyDescriptor(proto, name);
      if (!descriptor || typeof descriptor.value !== "function") return null;
      const original = descriptor.value;
      const body = makeBody(original);
      const fake = { [name](...args) { return body(this, args); } }[name];
      Object.defineProperty(proto, name, Object.assign({}, descriptor, { value: mask(fake, original) }));
      return original;
    };

    // 2D canvas.
    const context2D = window.CanvasRenderingContext2D && CanvasRenderingContext2D.prototype;
    const getImageData = wrap(context2D, "getImageData", (original) => (self, args) => {
      const image = Reflect.apply(original, self, args);
      if (image && image.data) noisePixels(image.data);
      return image;
    });
    const offscreen2D = window.OffscreenCanvasRenderingContext2D && OffscreenCanvasRenderingContext2D.prototype;
    wrap(offscreen2D, "getImageData", (original) => (self, args) => {
      const image = Reflect.apply(original, self, args);
      if (image && image.data) noisePixels(image.data);
      return image;
    });

    // toDataURL and toBlob export a noisy copy; the page's canvas stays as drawn.
    const noisyCopy = (canvas) => {
      const width = canvas.width, height = canvas.height;
      if (!getImageData || !width || !height || width * height > MAX_PIXELS) return null;
      const copy = document.createElement("canvas");
      copy.width = width;
      copy.height = height;
      const context = copy.getContext("2d");
      if (!context) return null;
      context.drawImage(canvas, 0, 0);
      const image = Reflect.apply(getImageData, context, [0, 0, width, height]);
      noisePixels(image.data);
      context.putImageData(image, 0, 0);
      return copy;
    };
    const canvasProto = window.HTMLCanvasElement && HTMLCanvasElement.prototype;
    wrap(canvasProto, "toDataURL", (original) => (self, args) => {
      let copy = null;
      try { copy = noisyCopy(self); } catch (_error) {}
      return Reflect.apply(original, copy || self, args);
    });
    wrap(canvasProto, "toBlob", (original) => (self, args) => {
      let copy = null;
      try { copy = noisyCopy(self); } catch (_error) {}
      return Reflect.apply(original, copy || self, args);
    });

    // WebGL.
    for (const name of ["WebGLRenderingContext", "WebGL2RenderingContext"]) {
      const proto = window[name] && window[name].prototype;
      wrap(proto, "readPixels", (original) => (self, args) => {
        const result = Reflect.apply(original, self, args);
        const pixels = args[6];
        if (pixels instanceof Uint8Array || pixels instanceof Uint8ClampedArray) noisePixels(pixels);
        return result;
      });
    }

    // Web Audio: a rendered buffer is changed once, by less than the quietest sound.
    const noisedChannels = new WeakMap();
    const noiseSamples = (samples) => {
      for (let i = 0; i < samples.length; i += 1) {
        const h = mix(i);
        if ((h & 15) !== 0) continue;
        samples[i] += ((h >>> 4) / 268435456 - 0.5) * 2e-7;
      }
    };
    const audioProto = window.AudioBuffer && AudioBuffer.prototype;
    const getChannelData = wrap(audioProto, "getChannelData", (original) => (self, args) => {
      const samples = Reflect.apply(original, self, args);
      try {
        let done = noisedChannels.get(self);
        if (!done) { done = new Set(); noisedChannels.set(self, done); }
        const channel = Number(args[0]) || 0;
        if (!done.has(channel)) {
          done.add(channel);
          noiseSamples(samples);
        }
      } catch (_error) {}
      return samples;
    });
    wrap(audioProto, "copyFromChannel", (original) => (self, args) => {
      // Reading the channel first puts the same noise in the copy.
      try { if (getChannelData) self.getChannelData(Number(args[1]) || 0); } catch (_error) {}
      return Reflect.apply(original, self, args);
    });
    const analyserProto = window.AnalyserNode && AnalyserNode.prototype;
    wrap(analyserProto, "getFloatFrequencyData", (original) => (self, args) => {
      const result = Reflect.apply(original, self, args);
      const data = args[0];
      if (data instanceof Float32Array) {
        for (let i = 0; i < data.length; i += 1) data[i] += ((mix(i) & 1023) / 1024 - 0.5) * 1e-3;
      }
      return result;
    });

    // Text metrics: fonts are told apart by the width of a measured string.
    const hashText = (text) => {
      let h = 2166136261;
      for (let i = 0; i < text.length; i += 1) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
      return h >>> 0;
    };
    wrap(context2D, "measureText", (original) => (self, args) => {
      const metrics = Reflect.apply(original, self, args);
      try {
        const width = metrics.width;
        const noise = ((mix(hashText(String(args[0]) + "|" + self.font)) & 1023) / 1024 - 0.5) * 0.02;
        Object.defineProperty(metrics, "width", { value: width + noise, configurable: true, enumerable: true });
      } catch (_error) {}
      return metrics;
    });

    // The number of cores: every Mac says 8.
    const cores = Object.getOwnPropertyDescriptor(Navigator.prototype, "hardwareConcurrency");
    if (cores && cores.get) {
      const fake = Object.getOwnPropertyDescriptor({ get hardwareConcurrency() { return 8; } }, "hardwareConcurrency").get;
      Object.defineProperty(Navigator.prototype, "hardwareConcurrency", Object.assign({}, cores, { get: mask(fake, cores.get) }));
    }
  } catch (_error) {}
})();
