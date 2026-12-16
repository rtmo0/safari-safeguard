// Safe Guard privacy: the page sees the time zone, languages and location of the
// country chosen in the Safari popup, to match a proxy or VPN that exits there.
// identity-<id>.js runs just before this and leaves the values behind; this
// takes them and removes them, so the page never sees them.
(() => {
  const KEY = "__safeguardIdentity";
  const identity = window[KEY];
  try { delete window[KEY]; } catch (_error) { window[KEY] = undefined; }
  if (!identity || typeof identity.tz !== "string") return;
  try {
    const TZ = identity.tz;
    const LANGS = Object.freeze(identity.langs.slice());
    const LOCALE = LANGS[0];

    // Replaced functions read as the browser's own.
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
    const replaceMethod = (proto, name, make) => {
      const descriptor = proto && Object.getOwnPropertyDescriptor(proto, name);
      if (!descriptor || typeof descriptor.value !== "function") return null;
      const original = descriptor.value;
      const body = make(original);
      const fake = { [name](...args) { return body(this, args); } }[name];
      Object.defineProperty(proto, name, Object.assign({}, descriptor, { value: mask(fake, original) }));
      return original;
    };
    const replaceGetter = (proto, name, value) => {
      const descriptor = Object.getOwnPropertyDescriptor(proto, name);
      if (!descriptor || !descriptor.get) return;
      const fake = Object.getOwnPropertyDescriptor({ get [name]() { return value; } }, name).get;
      Object.defineProperty(proto, name, Object.assign({}, descriptor, { get: mask(fake, descriptor.get) }));
    };

    // Languages.
    replaceGetter(Navigator.prototype, "language", LOCALE);
    replaceGetter(Navigator.prototype, "languages", LANGS);

    // Intl: the country's locale and time zone unless the page names its own.
    const NativeDTF = Intl.DateTimeFormat;
    const withZone = (locales, options) => {
      const opts = options === undefined ? {} : Object(options);
      return [locales === undefined ? LOCALE : locales, opts.timeZone === undefined ? Object.assign({}, opts, { timeZone: TZ }) : opts];
    };
    const wrapConstructor = (Native, adapt) => {
      const Fake = mask({ [Native.name]: function (...args) {
        const list = adapt(args);
        return new.target ? Reflect.construct(Native, list, new.target === Fake ? Native : new.target) : Reflect.apply(Native, this, list);
      } }[Native.name], Native);
      Object.defineProperty(Fake, "prototype", { value: Native.prototype, writable: false });
      for (const key of Object.getOwnPropertyNames(Native)) {
        if (["prototype", "name", "length", "arguments", "caller"].includes(key)) continue;
        try { Object.defineProperty(Fake, key, Object.getOwnPropertyDescriptor(Native, key)); } catch (_error) {}
      }
      try { Object.defineProperty(Native.prototype, "constructor", { value: Fake, writable: true, configurable: true, enumerable: false }); } catch (_error) {}
      return Fake;
    };
    const FakeDTF = wrapConstructor(NativeDTF, (args) => withZone(args[0], args[1]));
    Object.defineProperty(Intl, "DateTimeFormat", { value: FakeDTF, writable: true, configurable: true, enumerable: false });
    for (const name of ["NumberFormat", "Collator", "PluralRules", "RelativeTimeFormat", "ListFormat", "DisplayNames", "Segmenter"]) {
      const Native = Intl[name];
      if (typeof Native !== "function") continue;
      const Fake = wrapConstructor(Native, (args) => [args[0] === undefined ? LOCALE : args[0], ...args.slice(1)]);
      Object.defineProperty(Intl, name, { value: Fake, writable: true, configurable: true, enumerable: false });
    }

    // Time zone arithmetic: minutes the zone is ahead of UTC at a moment.
    const partsFormat = new NativeDTF("en-US", {
      timeZone: TZ, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric",
      hour: "numeric", minute: "numeric", second: "numeric", era: "short",
    });
    const nameFormat = new NativeDTF("en-US", { timeZone: TZ, timeZoneName: "long" });
    const cache = new Map();
    const offsetAt = (time) => {
      const minute = Math.floor(time / 60000);
      if (cache.has(minute)) return cache.get(minute);
      const parts = {};
      for (const part of partsFormat.formatToParts(new Date(minute * 60000))) parts[part.type] = part.value;
      let year = Number(parts.year);
      if (parts.era === "BC" || parts.era === "B") year = 1 - year;
      const asUTC = Date.UTC(year, Number(parts.month) - 1, Number(parts.day), Number(parts.hour) % 24, Number(parts.minute), Number(parts.second));
      const offset = Math.round((asUTC - minute * 60000) / 60000);
      if (cache.size > 500) cache.clear();
      cache.set(minute, offset);
      return offset;
    };
    const proto = Date.prototype;
    const getTime = proto.getTime;
    const time = (date) => Reflect.apply(getTime, date, []);
    const shifted = (date) => {
      const t = time(date);
      return Number.isNaN(t) ? null : new Date(t + offsetAt(t) * 60000);
    };
    // A local wall time back to a moment, across offset changes.
    const fromLocal = (wall) => {
      let t = wall - offsetAt(wall) * 60000;
      t = wall - offsetAt(t) * 60000;
      return t;
    };

    replaceMethod(proto, "getTimezoneOffset", () => (self) => {
      const t = time(self);
      return Number.isNaN(t) ? NaN : -offsetAt(t);
    });
    const fields = { FullYear: "getUTCFullYear", Month: "getUTCMonth", Date: "getUTCDate", Day: "getUTCDay",
      Hours: "getUTCHours", Minutes: "getUTCMinutes", Seconds: "getUTCSeconds", Milliseconds: "getUTCMilliseconds" };
    for (const [field, utcGetter] of Object.entries(fields)) {
      const utc = proto[utcGetter];
      replaceMethod(proto, `get${field}`, () => (self) => {
        const local = shifted(self);
        return local ? Reflect.apply(utc, local, []) : NaN;
      });
      if (field === "Day") continue;
      const utcSetter = proto[`setUTC${field}`];
      const setTime = proto.setTime;
      replaceMethod(proto, `set${field}`, () => (self, args) => {
        const local = shifted(self);
        if (!local) return NaN;
        Reflect.apply(utcSetter, local, args);
        return Reflect.apply(setTime, self, [fromLocal(time(local))]);
      });
    }
    const pad = (value, size = 2) => String(value).padStart(size, "0");
    const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const datePart = (local) => {
      const year = local.getUTCFullYear();
      const yearText = year < 0 ? `-${pad(-year, 6)}` : pad(year, 4);
      return `${DAYS[local.getUTCDay()]} ${MONTHS[local.getUTCMonth()]} ${pad(local.getUTCDate())} ${yearText}`;
    };
    const timePart = (self, local) => {
      const offset = offsetAt(time(self));
      const sign = offset >= 0 ? "+" : "-";
      const zoneName = (nameFormat.formatToParts(self).find((part) => part.type === "timeZoneName") || {}).value || TZ;
      return `${pad(local.getUTCHours())}:${pad(local.getUTCMinutes())}:${pad(local.getUTCSeconds())} GMT${sign}${pad(Math.floor(Math.abs(offset) / 60))}${pad(Math.abs(offset) % 60)} (${zoneName})`;
    };
    replaceMethod(proto, "toString", () => (self) => {
      const local = shifted(self);
      return local ? `${datePart(local)} ${timePart(self, local)}` : "Invalid Date";
    });
    replaceMethod(proto, "toDateString", () => (self) => {
      const local = shifted(self);
      return local ? datePart(local) : "Invalid Date";
    });
    replaceMethod(proto, "toTimeString", () => (self) => {
      const local = shifted(self);
      return local ? timePart(self, local) : "Invalid Date";
    });
    for (const name of ["toLocaleString", "toLocaleDateString", "toLocaleTimeString"]) {
      replaceMethod(proto, name, (original) => (self, args) => Reflect.apply(original, self, withZone(args[0], args[1])));
    }
    // A date written as local time ("2026-12-16T10:00", or year, month, day)
    // means local time in the chosen zone.
    const NativeDate = Date;
    const FakeDate = mask({ Date: function (...args) {
      if (!new.target) return new FakeDate().toString();
      let value;
      if (args.length >= 2) {
        const wall = NativeDate.UTC(...args.map(Number));
        value = Number.isNaN(wall) ? NaN : fromLocal(wall);
      } else if (args.length === 1 && typeof args[0] === "string" && /^\d{4}-\d{2}-\d{2}T[\d:.]+$/.test(args[0].trim())) {
        const wall = NativeDate.parse(args[0].trim() + "Z");
        value = Number.isNaN(wall) ? NaN : fromLocal(wall);
      }
      const list = value === undefined ? args : [value];
      return Reflect.construct(NativeDate, list, new.target === FakeDate ? NativeDate : new.target);
    } }.Date, NativeDate);
    Object.defineProperty(FakeDate, "prototype", { value: proto, writable: false });
    for (const key of Object.getOwnPropertyNames(NativeDate)) {
      if (["prototype", "name", "length", "arguments", "caller"].includes(key)) continue;
      try { Object.defineProperty(FakeDate, key, Object.getOwnPropertyDescriptor(NativeDate, key)); } catch (_error) {}
    }
    Object.defineProperty(proto, "constructor", { value: FakeDate, writable: true, configurable: true, enumerable: false });
    Object.defineProperty(window, "Date", { value: FakeDate, writable: true, configurable: true, enumerable: false });

    // Location: the city's, a kilometre wide, without asking.
    const geolocation = window.Geolocation && Geolocation.prototype;
    const position = () => {
      const values = {
        latitude: identity.lat, longitude: identity.lon, accuracy: 1000, altitude: null,
        altitudeAccuracy: null, heading: null, speed: null,
      };
      const own = (object) => Object.fromEntries(Object.entries(object).map(([key, value]) => [key, { value, enumerable: true }]));
      const coords = Object.create(window.GeolocationCoordinates ? GeolocationCoordinates.prototype : Object.prototype, own(values));
      return Object.create(window.GeolocationPosition ? GeolocationPosition.prototype : Object.prototype,
        own({ coords, timestamp: NativeDate.now() }));
    };
    let watchID = 0;
    replaceMethod(geolocation, "getCurrentPosition", () => (self, args) => {
      if (typeof args[0] === "function") setTimeout(() => args[0](position()), 120);
    });
    replaceMethod(geolocation, "watchPosition", () => (self, args) => {
      if (typeof args[0] === "function") setTimeout(() => args[0](position()), 120);
      watchID += 1;
      return watchID;
    });
    replaceMethod(geolocation, "clearWatch", () => () => undefined);
  } catch (_error) {}
})();
