// Safe Guard privacy: sites cannot ask to send notifications. To them the
// answer is already "no", so the request never pops up. The site's exception
// in the Safari popup lets it ask again.
(() => {
  try {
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
    if (typeof window.Notification === "function") {
      const permission = Object.getOwnPropertyDescriptor(Notification, "permission");
      if (permission && permission.get) {
        const fake = Object.getOwnPropertyDescriptor({ get permission() { return "denied"; } }, "permission").get;
        Object.defineProperty(Notification, "permission", Object.assign({}, permission, { get: mask(fake, permission.get) }));
      } else if (permission && "value" in permission) {
        // WebKit keeps it as a plain value.
        Object.defineProperty(Notification, "permission", Object.assign({}, permission, { value: "denied" }));
      }
      const request = Notification.requestPermission;
      if (typeof request === "function") {
        const fake = { requestPermission(callback) {
          if (typeof callback === "function") setTimeout(() => callback("denied"), 0);
          return Promise.resolve("denied");
        } }.requestPermission;
        Object.defineProperty(Notification, "requestPermission", { value: mask(fake, request), writable: true, configurable: true, enumerable: true });
      }
    }
    const push = window.PushManager && PushManager.prototype;
    if (push && typeof push.subscribe === "function") {
      const subscribe = push.subscribe;
      const fake = { subscribe() { return Promise.reject(new DOMException("Permission denied", "NotAllowedError")); } }.subscribe;
      Object.defineProperty(push, "subscribe", { value: mask(fake, subscribe), writable: true, configurable: true, enumerable: true });
    }
    const permissions = window.Permissions && Permissions.prototype;
    if (permissions && typeof permissions.query === "function") {
      const query = permissions.query;
      const fake = { query(descriptor) {
        const name = descriptor && descriptor.name;
        if (name === "notifications" || name === "push") {
          return Reflect.apply(query, this, [descriptor]).then((status) => {
            try { Object.defineProperty(status, "state", { value: "denied", configurable: true }); } catch (_error) {}
            return status;
          });
        }
        return Reflect.apply(query, this, [descriptor]);
      } }.query;
      Object.defineProperty(permissions, "query", { value: mask(fake, query), writable: true, configurable: true, enumerable: true });
    }
  } catch (_error) {}
})();
