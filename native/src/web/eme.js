    // --- Encrypted Media Extensions -------------------------------------------
    // Pages ask whether protected video can play, and get the keys for it. Windows answers with
    // PlayReady. A session asks PlayReady for a license request, hands it to the page, and gives
    // PlayReady the license that comes back.
    if (!worker) {
        const drmSecret = {};
        const drmInsides = new WeakMap();
        const drmOf = (object) => drmInsides.get(object) ?? refuse();
        const notSupported = (message) => new DOMException(message, "NotSupportedError");

        class MediaKeySystemAccess {
            constructor(secret, keySystem, configuration) {
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
                drmInsides.set(this, { keySystem, configuration });
            }
            get keySystem() { return drmOf(this).keySystem; }
            getConfiguration() {
                const { configuration } = drmOf(this);
                return structuredClone(configuration);
            }
            async createMediaKeys() {
                const { keySystem } = drmOf(this);
                const module = film.drmModule(keySystem);
                if (!module) throw notSupported("Windows couldn't start PlayReady");
                return new MediaKeys(drmSecret, keySystem, module);
            }
        }

        class MediaKeys {
            constructor(secret, keySystem, module) {
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
                drmInsides.set(this, { keySystem, module, sessions: new Set() });
            }
            createSession(sessionType = "temporary") {
                sessionType = String(sessionType);
                if (sessionType !== "temporary") {
                    throw new TypeError("Crust only makes temporary sessions for now");
                }
                const native = film.drmSession(drmOf(this).module);
                if (!native) throw notSupported("Windows couldn't start a PlayReady session");
                const session = new MediaKeySession(drmSecret, sessionType, native);
                drmOf(this).sessions.add(session);
                return session;
            }
            async setServerCertificate() {
                return false;
            }
        }

        class MediaKeyMessageEvent extends Event {
            #messageType;
            #message;
            constructor(type, init = {}) {
                super(type, init);
                this.#messageType = init.messageType;
                this.#message = init.message;
            }
            get messageType() { return this.#messageType; }
            get message() { return this.#message; }
        }

        class MediaEncryptedEvent extends Event {
            #initDataType;
            #initData;
            constructor(type, init = {}) {
                super(type, init);
                this.#initDataType = init.initDataType ?? "";
                this.#initData = init.initData ?? null;
            }
            get initDataType() { return this.#initDataType; }
            get initData() { return this.#initData; }
        }

        const bytesOf = (value, name) => {
            if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
            if (value instanceof ArrayBuffer) return new Uint8Array(value);
            throw new TypeError(name + " has to be bytes");
        };

        class MediaKeySession extends EventTarget {
            constructor(secret, sessionType, native) {
                super();
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
                drmInsides.set(this, {
                    sessionType, native, closed: Promise.withResolvers(), isClosed: false,
                    generated: false, usable: false, statuses: new MediaKeyStatusMap(drmSecret),
                    watching: null, calls: Promise.resolve(),
                });
            }
            get sessionId() {
                const inside = drmOf(this);
                return inside.native ? film.drmSessionId(inside.native) : "";
            }
            get expiration() {
                const inside = drmOf(this);
                if (!inside.native) return NaN;
                const seconds = film.drmExpiration(inside.native);
                // PlayReady says when in seconds since 1970, or 0 if it doesn't expire.
                return seconds > 0 ? seconds * 1000 : NaN;
            }
            get closed() { return drmOf(this).closed.promise; }
            get keyStatuses() { return drmOf(this).statuses; }
            // Calls run one after another, as the specification asks.
            queue(work) {
                const inside = drmOf(this);
                const result = inside.calls.then(work);
                inside.calls = result.catch(() => {});
                return result;
            }
            // Tells the page what PlayReady said. True if there was a license message.
            deliver() {
                const inside = drmOf(this);
                let asked = false;
                for (const [what, kind, bytes, url] of film.drmNotices(inside.native)) {
                    if (what === "message") {
                        asked = true;
                        const message = bytes.slice(0);
                        later(() => this.dispatchEvent(new MediaKeyMessageEvent("message", { messageType: kind, message })));
                    } else {
                        const statuses = film.drmStatuses(inside.native);
                        inside.statuses = new MediaKeyStatusMap(drmSecret, statuses);
                        inside.usable = statuses.some(([, status]) => status === "usable");
                        later(() => this.dispatchEvent(new Event("keystatuseschange")));
                    }
                }
                return asked;
            }
            watch() {
                const inside = drmOf(this);
                if (inside.watching !== null || inside.isClosed) return;
                inside.watching = setInterval(() => {
                    this.deliver();
                    if (inside.isClosed) {
                        clearInterval(inside.watching);
                        inside.watching = null;
                    }
                }, 100);
            }
            // PlayReady sometimes answers just after the call returns.
            async settle(asked) {
                for (let tries = 0; tries < 50 && !asked; tries++) {
                    await new Promise((resolve) => setTimeout(resolve, 20));
                    asked = this.deliver();
                }
                this.watch();
            }
            generateRequest(initDataType, initData) {
                initDataType = String(initDataType);
                const data = bytesOf(initData, "The init data").slice();
                return this.queue(async () => {
                    const inside = drmOf(this);
                    if (inside.isClosed) throw new DOMException("The session is closed", "InvalidStateError");
                    if (inside.generated) throw new DOMException("This session already asked for a license", "InvalidStateError");
                    if (!data.byteLength) throw new TypeError("The init data is empty");
                    if (initDataType !== "cenc" && initDataType !== "keyids") {
                        throw notSupported("PlayReady doesn't use init data of this type");
                    }
                    inside.generated = true;
                    try {
                        film.drmGenerate(inside.native, initDataType, data);
                    } catch (error) {
                        inside.generated = false;
                        throw notSupported(error.message);
                    }
                    await this.settle(this.deliver());
                });
            }
            async load() { return false; }
            update(response) {
                const data = bytesOf(response, "The license").slice();
                return this.queue(async () => {
                    const inside = drmOf(this);
                    if (inside.isClosed) throw new DOMException("The session is closed", "InvalidStateError");
                    if (!inside.generated) throw new DOMException("This session hasn't asked for a license", "InvalidStateError");
                    if (!data.byteLength) throw new TypeError("The license is empty");
                    try {
                        film.drmUpdate(inside.native, data);
                    } catch (error) {
                        throw notSupported(error.message);
                    }
                    for (let tries = 0; tries < 50 && !inside.usable; tries++) {
                        this.deliver();
                        if (inside.usable) break;
                        await new Promise((resolve) => setTimeout(resolve, 20));
                    }
                    this.deliver();
                    this.watch();
                });
            }
            close() {
                return this.queue(async () => {
                    const inside = drmOf(this);
                    if (inside.isClosed) return;
                    film.drmClose(inside.native);
                    inside.isClosed = true;
                    inside.closed.resolve();
                });
            }
            remove() {
                return this.queue(async () => {
                    const inside = drmOf(this);
                    if (inside.isClosed) throw new DOMException("The session is closed", "InvalidStateError");
                    try {
                        film.drmRemove(inside.native);
                    } catch (error) {
                        throw notSupported(error.message);
                    }
                    this.deliver();
                });
            }
        }

        class MediaKeyStatusMap {
            #entries;
            constructor(secret, entries = []) {
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
                this.#entries = entries.map(([id, status]) => [new Uint8Array(id), status]);
            }
            get size() { return this.#entries.length; }
            #find(keyId) {
                const key = bytesOf(keyId, "The key id");
                return this.#entries.find(([id]) => id.length === key.length && id.every((byte, at) => byte === key[at]));
            }
            has(keyId) { return this.#find(keyId) !== undefined; }
            get(keyId) { return this.#find(keyId)?.[1]; }
            forEach(callback, thisArg) {
                for (const [id, status] of this.#entries) callback.call(thisArg, status, id.slice().buffer, this);
            }
            *entries() {
                for (const [id, status] of this.#entries) yield [id.slice().buffer, status];
            }
            *keys() {
                for (const [id] of this.#entries) yield id.slice().buffer;
            }
            *values() {
                for (const [, status] of this.#entries) yield status;
            }
            [Symbol.iterator]() { return this.entries(); }
        }

        const capabilityOk = (capability, keySystem) => {
            if (!capability || typeof capability.contentType !== "string" || !capability.contentType) return false;
            if (capability.robustness && !/^(|150|2000|3000)$/.test(String(capability.robustness))) return false;
            return film.drmSupported(keySystem, capability.contentType);
        };

        const supportedConfiguration = (keySystem, candidate) => {
            if (!candidate || typeof candidate !== "object") throw new TypeError("A configuration is an object");
            const askedInit = candidate.initDataTypes === undefined ? [] : [...candidate.initDataTypes].map(String);
            if (candidate.initDataTypes !== undefined && !askedInit.length) return null;
            // Unknown init data types are left out. A configuration is refused only when none of them is supported.
            const initDataTypes = askedInit.filter((kind) => kind === "cenc" || kind === "keyids");
            if (askedInit.length && !initDataTypes.length) return null;
            const video = candidate.videoCapabilities === undefined ? undefined : [...candidate.videoCapabilities];
            const audio = candidate.audioCapabilities === undefined ? undefined : [...candidate.audioCapabilities];
            if (video && !video.length && audio && !audio.length) return null;
            if (!video?.length && !audio?.length) return null;
            const videoOk = (video ?? []).filter((capability) => capabilityOk(capability, keySystem));
            const audioOk = (audio ?? []).filter((capability) => capabilityOk(capability, keySystem));
            if (video?.length && !videoOk.length) return null;
            if (audio?.length && !audioOk.length) return null;
            if (candidate.persistentState === "required") return null;
            if (candidate.distinctiveIdentifier === "required" && false) return null;
            const configuration = {
                label: candidate.label === undefined ? "" : String(candidate.label),
                initDataTypes: initDataTypes.length ? initDataTypes : ["cenc"],
                distinctiveIdentifier: "optional",
                persistentState: "optional",
                sessionTypes: ["temporary"],
            };
            if (video) configuration.videoCapabilities = videoOk.map((capability) => ({ ...capability }));
            if (audio) configuration.audioCapabilities = audioOk.map((capability) => ({ ...capability }));
            return configuration;
        };

        const requestMediaKeySystemAccess = async (keySystem, configurations) => {
            keySystem = String(keySystem);
            if (!keySystem) throw new TypeError("It needs a key system");
            if (!configurations || typeof configurations[Symbol.iterator] !== "function") {
                throw new TypeError("It needs a list of configurations");
            }
            const list = [...configurations];
            if (!list.length) throw new TypeError("It needs at least one configuration");
            if (!film.drmSupported(keySystem, "")) {
                throw notSupported("Windows has no " + keySystem);
            }
            for (const candidate of list) {
                const configuration = supportedConfiguration(keySystem, candidate);
                if (configuration) return new MediaKeySystemAccess(drmSecret, keySystem, configuration);
            }
            throw notSupported("None of these configurations is supported");
        };

        // A video or sound remembers the keys a page gives it. Decrypting with them isn't done yet.
        const attachedKeys = new WeakMap();
        Object.defineProperty(elementProto, "mediaKeys", {
            configurable: true,
            get() { return isMedia(this) ? (attachedKeys.get(this) ?? null) : undefined; },
        });
        Object.defineProperty(elementProto, "setMediaKeys", {
            configurable: true,
            writable: true,
            value: function setMediaKeys(mediaKeys) {
                if (!isMedia(this)) return Promise.reject(new TypeError("Only videos and sounds have keys"));
                if (mediaKeys !== null && !(mediaKeys instanceof MediaKeys)) {
                    return Promise.reject(new TypeError("setMediaKeys needs MediaKeys or null"));
                }
                if (mediaKeys === null) attachedKeys.delete(this);
                else attachedKeys.set(this, mediaKeys);
                return Promise.resolve();
            },
        });
        if (!("onencrypted" in elementProto)) {
            Object.defineProperty(elementProto, "onencrypted", { value: null, writable: true, configurable: true });
        }

        // Pieces of protected video carry "pssh" boxes with the init data that licenses are asked for.
        const PSSH = [0x70, 0x73, 0x73, 0x68];
        const toldInitData = new WeakMap();
        const psshBoxes = (bytes) => {
            const boxes = [];
            for (let at = 4; at + 4 <= bytes.length; at++) {
                if (bytes[at] !== PSSH[0] || bytes[at + 1] !== PSSH[1] || bytes[at + 2] !== PSSH[2] || bytes[at + 3] !== PSSH[3]) continue;
                const start = at - 4;
                const size = ((bytes[start] << 24) | (bytes[start + 1] << 16) | (bytes[start + 2] << 8) | bytes[start + 3]) >>> 0;
                if (size < 32 || start + size > bytes.length) continue;
                boxes.push(bytes.slice(start, start + size));
                at = start + size - 1;
            }
            return boxes;
        };
        const noteInitData = (element, bytes) => {
            if (!element || !bytes?.byteLength) return;
            let told = toldInitData.get(element);
            if (!told) toldInitData.set(element, (told = new Set()));
            for (const box of psshBoxes(bytes)) {
                const key = box.join(",");
                if (told.has(key)) continue;
                told.add(key);
                const initData = box.buffer.slice(box.byteOffset, box.byteOffset + box.byteLength);
                later(() => element.dispatchEvent(new MediaEncryptedEvent("encrypted", { initDataType: "cenc", initData })));
            }
        };
        if (typeof SourceBuffer === "function") {
            const append = SourceBuffer.prototype.appendBuffer;
            SourceBuffer.prototype.appendBuffer = function appendBuffer(data) {
                const result = append.call(this, data);
                try {
                    const element = within(within(this).source).element;
                    noteInitData(element, pieceOf(data));
                } catch {}
                return result;
            };
        }
        for (const kind of [MediaKeySystemAccess, MediaKeys, MediaKeySession, MediaKeyStatusMap, MediaKeyMessageEvent, MediaEncryptedEvent]) {
            Object.defineProperty(kind.prototype, Symbol.toStringTag, { value: kind.name, configurable: true });
            add(kind.name, kind);
        }
        Object.defineProperty(navigator, "requestMediaKeySystemAccess", {
            value: requestMediaKeySystemAccess, writable: true, configurable: true, enumerable: true,
        });
    }
