// Safe Guard privacy: WebRTC may connect through relay (TURN) servers only, so a
// page cannot learn the computer's own or public IP address from it, which a
// proxy or VPN would otherwise not hide. Calls that need a direct connection
// work on the sites listed as exceptions.
(() => {
  try {
    const Original = window.RTCPeerConnection;
    if (typeof Original !== "function") return;
    const relayOnly = (config) => {
      const result = config && typeof config === "object" ? Object.assign({}, config) : {};
      result.iceTransportPolicy = "relay";
      return result;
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
    const Wrapped = mask({ RTCPeerConnection: function (...args) {
      if (!new.target) throw new TypeError("Constructor requires 'new' operator");
      const list = Array.from(args);
      list[0] = relayOnly(list[0]);
      return Reflect.construct(Original, list, new.target === Wrapped ? Original : new.target);
    } }.RTCPeerConnection, Original);
    const proto = Original.prototype;
    Object.defineProperty(Wrapped, "prototype", { value: proto, writable: false });
    Object.setPrototypeOf(Wrapped, Object.getPrototypeOf(Original));
    for (const key of Object.getOwnPropertyNames(Original)) {
      if (["prototype", "name", "length", "arguments", "caller"].includes(key)) continue;
      try { Object.defineProperty(Wrapped, key, Object.getOwnPropertyDescriptor(Original, key)); } catch (_error) {}
    }
    try { Object.defineProperty(proto, "constructor", { value: Wrapped, writable: true, configurable: true, enumerable: false }); } catch (_error) {}
    const setConfiguration = proto && proto.setConfiguration;
    if (typeof setConfiguration === "function") {
      const fake = { setConfiguration(...args) {
        const list = Array.from(args);
        list[0] = relayOnly(list[0]);
        return Reflect.apply(setConfiguration, this, list);
      } }.setConfiguration;
      Object.defineProperty(proto, "setConfiguration", {
        value: mask(fake, setConfiguration),
        writable: true,
        configurable: true,
        enumerable: false
      });
    }
    for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) {
      if (typeof window[name] !== "function") continue;
      Object.defineProperty(window, name, { value: Wrapped, writable: true, configurable: true, enumerable: false });
    }
  } catch (_error) {}
})();
