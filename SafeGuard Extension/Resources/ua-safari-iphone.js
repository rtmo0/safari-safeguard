// Safe Guard privacy: this site is shown safari-iphone instead of Safari (chosen in
// the Safari popup). The request header is changed by a rule; this changes what
// the page reads. Generated with the list in privacy-core.js.
(() => {
  try {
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
    const define = (name, value) => {
      const descriptor = Object.getOwnPropertyDescriptor(Navigator.prototype, name);
      const getter = { get [name]() { return value; } };
      const fake = Object.getOwnPropertyDescriptor(getter, name).get;
      if (descriptor && descriptor.get) mask(fake, descriptor.get);
      Object.defineProperty(Navigator.prototype, name, { get: fake, configurable: true, enumerable: true });
    };
    define("userAgent", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1");
    define("appVersion", "5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1");
    define("platform", "iPhone");
    define("vendor", "Apple Computer, Inc.");
    define("maxTouchPoints", 5);
  } catch (_error) {}
})();
