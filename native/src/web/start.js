    // Browser features the script engine doesn't have yet. These files run before a
    // page's own scripts. Most features are only added where they're missing, so
    // they step aside as the engine grows.
    const { saved, web, agent, nativeEvent, worker, site, album, fpBlock = true, fpSeed = 0, allowCookies = true, deliverToken = "" } = globalThis.__crust;
    // Workers take this away from their scripts, but the code here still needs it.
    const { document } = globalThis;
    const tools = globalThis.__crust_tools;
    const send = globalThis.__blitz_send_message;
    const bridge = globalThis.__blitz_fetch_sync;
    for (const name of ["__crust", "__crust_tools", "__blitz_send_message", "__blitz_fetch_sync"]) delete globalThis[name];

    const add = (name, value) => Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
    const missing = (name) => typeof globalThis[name] === "undefined";
    const later = (task) => setTimeout(task, 0);
    /** Adds getters, setters and functions to a prototype, where it has none. */
    const extend = (proto, members) => {
        for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(members))) {
            if (!(name in proto)) Object.defineProperty(proto, name, { ...member, enumerable: false });
        }
    };

    const documentProto = worker ? null : Object.getPrototypeOf(document);
    const nodeProto = worker ? null : Object.getPrototypeOf(documentProto);
    const elementProto = worker ? null : Object.getPrototypeOf(document.documentElement ?? document.createElement("html"));
    // The engine has one prototype for all elements. `kinds.js` gives each kind its own.
    const characterProto = worker ? null : Object.getPrototypeOf(document.createTextNode(""));
    const htmlProto = worker ? null : Object.create(elementProto);
    const svgProto = worker ? null : Object.create(elementProto);
    const fragmentProto = worker ? null : Object.create(nodeProto);
    /** Those that can have children. */
    const parentProtos = [nodeProto, elementProto, documentProto, fragmentProto];
    if (!worker) {
        for (const name of ["children", "childElementCount", "firstElementChild", "lastElementChild", "append", "prepend", "replaceChildren", "querySelector", "querySelectorAll"]) {
            Object.defineProperty(fragmentProto, name, Object.getOwnPropertyDescriptor(elementProto, name));
        }
    }

    // --- Talking to Crust ----------------------------------------------------
    const tell = (wish, fields) => send(JSON.stringify({ do: wish, ...fields }));
    /** Asks something that can't wait. Answers are text. */
    const ask = (question, value) =>
        bridge(`crust-bridge:${question}${value === undefined ? "" : `?v=${encodeURIComponent(value)}`}`)[2];
    let requests = 0;
    const answers = new Map();
    /** Asks something that takes a while. `answer` returns true if there's more to come. */
    const request = (wish, fields, answer) => {
        const id = ++requests;
        answers.set(id, answer);
        tell(wish, { id, ...fields });
        return id;
    };
    let arrived = () => {};
    /** `media.js` hears from its players. */
    let heardFilm = () => {};
    Object.defineProperty(globalThis, "__crust_deliver", {
        writable: false,
        configurable: false,
        value(token, message, bytes) {
            if (!deliverToken || token !== deliverToken || !message || typeof message !== "object") return;
            if (message.arrived !== undefined) return arrived(message);
            if (message.media !== undefined) return heardFilm(message);
            if (message.layout !== undefined) return lookAround();
            if (message.compactVideo !== undefined && !worker) return compactFilms(message.compactVideo);
            if (message.shown !== undefined) return changeShown(message.shown);
            if (message.resized !== undefined) {
                globalThis.dispatchEvent(new Event("resize"));
                return visualViewport.dispatchEvent(new Event("resize"));
            }
            if (message.full !== undefined) return changeFull(message.full, message.refused);
            if (message.keep !== undefined) return keepBlob(message.keep, message.name);
            const more = answers.get(message.id)?.(message, bytes);
            if (!more) answers.delete(message.id);
        },
    });

    // --- Time and chance -----------------------------------------------------
    const began = Date.now();
    const marks = [];
    const mark = (entryType, name, startTime, duration, detail = null) => {
        const entry = { name, entryType, startTime, duration, detail };
        marks.push(entry);
        return entry;
    };
    const timeOf = (point, other) => (typeof point === "number" ? point : marks.findLast((entry) => entry.name === point)?.startTime ?? other);
    if (missing("performance")) add("performance", {
        timeOrigin: began,
        timing: { navigationStart: began, fetchStart: began, responseStart: began, domLoading: began },
        navigation: { type: 0, redirectCount: 0 },
        now: () => { const t = Date.now() - began; return fpBlock ? Math.floor(t / 2) * 2 : t; },
        mark: (name, options) => mark("mark", String(name), options?.startTime ?? performance.now(), 0, options?.detail),
        measure(name, from, to) {
            const options = typeof from === "object" && from ? from : { start: from, end: to };
            const start = timeOf(options.start, 0);
            return mark("measure", String(name), start, timeOf(options.end, performance.now()) - start, options.detail);
        },
        clearMarks: (name) => { for (let at = marks.length; at--;) if (name === undefined || marks[at].name === name) marks.splice(at, 1); },
        clearMeasures: (name) => performance.clearMarks(name),
        clearResourceTimings() {},
        getEntries: () => [...marks],
        getEntriesByType: (type) => marks.filter((entry) => entry.entryType === type),
        getEntriesByName: (name) => marks.filter((entry) => entry.name === name),
    });
    if (missing("PerformanceObserver")) add("PerformanceObserver", class PerformanceObserver {
        static supportedEntryTypes = [];
        observe() {}
        disconnect() {}
        takeRecords() { return []; }
    });
    // The engine gives every animation the same time, so they'd never move.
    const nextFrame = requestAnimationFrame;
    /** Everything in one frame gets the same time. */
    let frameNumber, frameTime;
    add("requestAnimationFrame", (task) => nextFrame((number) => {
        if (number !== frameNumber) [frameNumber, frameTime] = [number, performance.now()];
        task(frameTime);
    }));

    if (missing("crypto")) add("crypto", {
        getRandomValues(list) {
            if (list.byteLength > 65536) throw new DOMException("Too much at once", "QuotaExceededError");
            tools.fillRandom(list.buffer, list.byteOffset, list.byteLength);
            return list;
        },
        randomUUID() {
            const bytes = crypto.getRandomValues(new Uint8Array(16));
            bytes[6] = (bytes[6] & 15) | 64;
            bytes[8] = (bytes[8] & 63) | 128;
            const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
            return hex.replace(/^(.{8})(.{4})(.{4})(.{4})/, "$1-$2-$3-$4-");
        },
    });

