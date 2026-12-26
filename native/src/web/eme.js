    // --- Encrypted Media Extensions -------------------------------------------
    // Pages ask whether protected video can play, and get the keys for it. Windows answers with
    // PlayReady. License requests aren't made yet, so a session says so instead of pretending.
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
                const session = new MediaKeySession(drmSecret, sessionType);
                drmOf(this).sessions.add(session);
                return session;
            }
            async setServerCertificate() {
                return false;
            }
        }

        class MediaKeySession extends EventTarget {
            constructor(secret, sessionType) {
                super();
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
                drmInsides.set(this, { sessionType, closed: Promise.withResolvers() });
            }
            get sessionId() { return ""; }
            get expiration() { return NaN; }
            get closed() { return drmOf(this).closed.promise; }
            get keyStatuses() { return new MediaKeyStatusMap(drmSecret); }
            async generateRequest() {
                throw notSupported("Crust can't ask PlayReady for a license yet");
            }
            async load() { return false; }
            async update() {
                throw notSupported("Crust can't use a license yet");
            }
            async close() { drmOf(this).closed.resolve(); }
            async remove() {
                throw notSupported("Crust can't remove a license yet");
            }
        }

        class MediaKeyStatusMap {
            constructor(secret) {
                if (secret !== drmSecret) throw new TypeError("Illegal constructor");
            }
            get size() { return 0; }
            has() { return false; }
            get() { return undefined; }
            forEach() {}
            *entries() {}
            *keys() {}
            *values() {}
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
        for (const kind of [MediaKeySystemAccess, MediaKeys, MediaKeySession, MediaKeyStatusMap]) {
            Object.defineProperty(kind.prototype, Symbol.toStringTag, { value: kind.name, configurable: true });
            add(kind.name, kind);
        }
        Object.defineProperty(navigator, "requestMediaKeySystemAccess", {
            value: requestMediaKeySystemAccess, writable: true, configurable: true, enumerable: true,
        });
    }
