    // --- MediaSource ---------------------------------------------------------
    // Pages hand over a video in pieces. `film` puts them together, and `media.js` plays them.
    const sourceSecret = {};
    const wrongState = (message) => { throw new DOMException(message, "InvalidStateError"); };
    let lastBuffer = 0;
    /** What only the code in here may know about sources and their buffers. */
    const insides = new WeakMap();
    const within = (object) => insides.get(object) ?? refuse();

    class SourceBufferList extends EventTarget {
        constructor(secret) {
            super();
            if (secret !== sourceSecret) refuse();
        }
        get length() { return within(this).all.length; }
        [Symbol.iterator]() { return within(this).all[Symbol.iterator](); }
    }
    const bufferList = () => {
        const list = new SourceBufferList(sourceSecret);
        insides.set(list, { all: [] });
        return list;
    };
    const relist = (list, all, event) => {
        const inside = within(list);
        for (let at = 0; at < Math.max(all.length, inside.all.length); at++) {
            if (at < all.length) Object.defineProperty(list, at, { value: all[at], configurable: true, enumerable: true });
            else delete list[at];
        }
        inside.all = all;
        later(() => fire(list, event));
    };

    // Windows tidies up its buffers when the length of a film changes. It refuses everything else
    // meanwhile. Pages can't know about that, so what they want has to wait. Tasks give null if
    // it's too early for them.
    const attempt = (inside, task) => {
        const went = inside.trimming || inside.queue.length ? null : task();
        if (went === null) inside.queue.push(task);
        return went;
    };
    /** Does what had to wait, as far as that's possible now. */
    const catchUp = (inside) => {
        if (inside.trimming) return;
        while (inside.queue.length) {
            const went = inside.queue[0]();
            if (went === null) return;
            inside.queue.shift();
            if (inside.updating && !inside.queue.length && !went) {
                inside.updating = false;
                fire(inside.buffer, "error");
                fire(inside.buffer, "updateend");
            }
        }
    };
    const isBusy = (source) => [...source.buffers].some((buffer) => film.fill(within(buffer).handle, "busy"));
    /** Changes a source as soon as all of its buffers are ready for that. */
    const change = (source, ...what) => {
        const task = () => {
            if (isBusy(source)) return null;
            if (what[0] === "lasts") source.lasts = null;
            return film.direct(source.handle, ...what);
        };
        const [first] = source.buffers;
        if (first) attempt(within(first), task);
        else task();
    };

    const pieceOf = (data) => {
        if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
        if (data instanceof ArrayBuffer) return new Uint8Array(data);
        throw new TypeError("These aren't bytes");
    };
    class SourceBuffer extends EventTarget {
        constructor(secret) {
            super();
            if (secret !== sourceSecret) refuse();
        }
        get updating() { return within(this).updating; }
        get buffered() {
            const { source, handle } = within(this);
            if (!source) wrongState("This buffer isn't in use anymore");
            return new TimeRanges(films, film.fill(handle, "buffered"));
        }
        get mode() { return within(this).mode; }
        set mode(mode) {
            if (mode !== "segments" && mode !== "sequence") return;
            const inside = readyBuffer(this);
            attempt(inside, () => film.fill(inside.handle, "mode", mode === "sequence"));
            inside.mode = mode;
        }
        get timestampOffset() { return within(this).offset; }
        set timestampOffset(offset) {
            offset = finite(offset);
            const inside = readyBuffer(this);
            attempt(inside, () => film.fill(inside.handle, "offset", offset));
            inside.offset = offset;
        }
        get appendWindowStart() { return within(this).from; }
        set appendWindowStart(from) {
            from = finite(from);
            const inside = readyBuffer(this);
            if (from < 0 || from >= inside.until) throw new TypeError("The window has to start before its end");
            attempt(inside, () => film.fill(inside.handle, "from", from));
            inside.from = from;
        }
        get appendWindowEnd() { return within(this).until; }
        set appendWindowEnd(until) {
            until = Number(until);
            const inside = readyBuffer(this);
            if (Number.isNaN(until) || until <= inside.from) throw new TypeError("The window has to end after its start");
            attempt(inside, () => film.fill(inside.handle, "until", until));
            inside.until = until;
        }
        appendBuffer(data) {
            const piece = pieceOf(data);
            const inside = readyBuffer(this);
            const source = within(inside.source);
            if (source.element.error) wrongState("The video is broken");
            if (source.state === "ended") {
                source.state = "open";
                later(() => fire(inside.source, "sourceopen"));
            }
            inside.updating = true;
            let bytes = piece;
            const went = attempt(inside, () => film.fill(inside.handle, "append", bytes));
            // The page may use its memory for something else until then.
            if (went === null) bytes = piece.slice();
            if (went === false) {
                inside.updating = false;
                throw new DOMException("There's no room for more", "QuotaExceededError");
            }
        }
        abort() {
            const inside = within(this);
            if (!inside.source || inside.source.readyState !== "open") wrongState("This buffer isn't in use");
            if (inside.updating && inside.queue.length) inside.queue.pop();
            attempt(inside, () => film.fill(inside.handle, "abort"));
            Object.assign(inside, { from: 0, until: Infinity });
            if (!inside.updating) return;
            inside.updating = false;
            inside.stopped = true;
            later(() => {
                inside.stopped = false;
                fire(this, "abort");
                fire(this, "updateend");
            });
        }
        remove(start, end) {
            const inside = readyBuffer(this);
            [start, end] = [finite(start), Number(end)];
            const { duration } = inside.source;
            if (Number.isNaN(duration) || start < 0 || start > duration || !(end > start)) throw new TypeError("There's no such part");
            inside.updating = true;
            if (attempt(inside, () => film.fill(inside.handle, "remove", start, end)) === false) inside.updating = false;
        }
    }
    const readyBuffer = (buffer) => {
        const inside = within(buffer);
        if (!inside.source) wrongState("This buffer isn't in use anymore");
        if (inside.updating) wrongState("This buffer is still busy");
        return inside;
    };

    class MediaSource extends EventTarget {
        constructor() {
            super();
            insides.set(this, { state: "closed", handle: null, element: null, buffers: bufferList(), active: bufferList(), live: null, lasts: null });
        }
        static isTypeSupported(kind) { return film.takes(String(kind)); }
        static get canConstructInDedicatedWorker() { return false; }
        get readyState() { return within(this).state; }
        get sourceBuffers() { return within(this).buffers; }
        get activeSourceBuffers() { return within(this).active; }
        get duration() {
            const { state, handle, lasts } = within(this);
            return state === "closed" ? NaN : lasts ?? film.direct(handle, "duration");
        }
        set duration(duration) {
            duration = Number(duration);
            if (!(duration >= 0)) throw new TypeError("That's no duration");
            const inside = openSource(this);
            if (this.duration === duration) return;
            inside.lasts = duration;
            change(inside, "lasts", duration);
        }
        addSourceBuffer(kind) {
            kind = String(kind);
            if (!kind) throw new TypeError("It needs a type");
            if (!film.takes(kind)) throw new DOMException(`Crust can't play ${kind}`, "NotSupportedError");
            const inside = within(this);
            if (inside.state !== "open") wrongState("The source isn't open");
            const number = ++lastBuffer;
            const handle = film.direct(inside.handle, "add", kind, number);
            if (!handle) throw new DOMException("There are too many buffers", "QuotaExceededError");
            const buffer = new SourceBuffer(sourceSecret);
            insides.set(buffer, { buffer, queue: [], source: this, handle, number, updating: false, stopped: false, mode: "segments", offset: 0, from: 0, until: Infinity });
            relist(inside.buffers, [...inside.buffers, buffer], "addsourcebuffer");
            relist(inside.active, [...inside.active, buffer], "addsourcebuffer");
            return buffer;
        }
        removeSourceBuffer(buffer) {
            const inside = within(this);
            const old = within(buffer);
            if (old.source !== this) throw new DOMException("That buffer isn't one of these", "NotFoundError");
            film.direct(inside.handle, "drop", old.handle);
            if (old.updating) later(() => { fire(buffer, "abort"); fire(buffer, "updateend"); });
            Object.assign(old, { source: null, updating: false });
            const others = (list) => [...list].filter((other) => other !== buffer);
            relist(inside.buffers, others(inside.buffers), "removesourcebuffer");
            relist(inside.active, others(inside.active), "removesourcebuffer");
        }
        endOfStream(error) {
            const inside = openSource(this);
            if (error !== undefined && error !== "network" && error !== "decode") throw new TypeError("There's no such error");
            inside.state = "ended";
            later(() => fire(this, "sourceended"));
            change(inside, "end", error === "network" ? 1 : error === "decode" ? 2 : 0);
        }
        setLiveSeekableRange(start, end) {
            const inside = within(this);
            if (inside.state !== "open") wrongState("The source isn't open");
            if (!(start >= 0 && end >= start)) throw new TypeError("That's no range");
            inside.live = [Number(start), Number(end)];
        }
        clearLiveSeekableRange() {
            const inside = within(this);
            if (inside.state !== "open") wrongState("The source isn't open");
            inside.live = null;
        }
    }
    const openSource = (source) => {
        const inside = within(source);
        if (inside.state !== "open") wrongState("The source isn't open");
        if ([...inside.buffers].some((buffer) => buffer.updating)) wrongState("A buffer is still busy");
        return inside;
    };
    for (const [kind, names] of [
        [MediaSource, ["sourceopen", "sourceended", "sourceclose"]],
        [SourceBuffer, ["updatestart", "update", "updateend", "error", "abort"]],
        [SourceBufferList, ["addsourcebuffer", "removesourcebuffer"]],
    ]) {
        for (const name of names) Object.defineProperty(kind.prototype, `on${name}`, { value: null, writable: true, configurable: true, enumerable: true });
        Object.defineProperty(kind.prototype, Symbol.toStringTag, { value: kind.name, configurable: true });
        if (!worker) add(kind.name, kind);
    }

    /** The source that an address stands for, if it's one. */
    sourceAt = (address) => {
        const found = blobs.get(address);
        return found instanceof MediaSource ? found : null;
    };
    const closeSource = (source) => {
        const inside = within(source);
        if (inside.state === "closed") return;
        inside.state = "closed";
        for (const buffer of inside.buffers) Object.assign(within(buffer), { source: null, updating: false });
        relist(inside.active, [], "removesourcebuffer");
        relist(inside.buffers, [], "removesourcebuffer");
        later(() => fire(source, "sourceclose"));
    };
    openFilm = (element, known, source) => {
        const inside = within(source);
        if (inside.state !== "closed" || !known.player) return false;
        const handle = film.source(known.player);
        if (!handle) return false;
        Object.assign(inside, { handle, element });
        known.source = source;
        return true;
    };
    leaveFilm = (known) => {
        const { source } = known;
        known.source = null;
        if (source) closeSource(source);
    };
    /** Says that more has arrived, but not for every piece. */
    const telling = new WeakSet();
    const tellProgress = (element, source) => {
        if (telling.has(source)) return;
        telling.add(source);
        setTimeout(() => {
            telling.delete(source);
            if (films.get(element)?.source === source) fire(element, "progress");
        }, 350);
    };
    // A hidden player still needs its current keyframe and audio. Only remove the
    // distant future once per visit to the background, to avoid a refill loop.
    let backgroundVisit = 0;
    const trimFilm = (element) => {
        if (!compactVideo || element?.localName !== "video") return;
        const known = films.get(element);
        if (!known?.source || known.fresh || known.loading) return;
        const source = within(known.source);
        if (source.state !== "open" || source.live || source.lasts !== null) return;
        const at = look(element, "currentTime");
        if (!Number.isFinite(at) || at < 0 || look(element, "seeking") || look(element, "readyState") < 2) return;
        const paused = !known.wants && look(element, "paused");
        const duration = look(element, "duration");
        if (!Number.isFinite(duration) || duration <= at) return;
        for (const buffer of source.buffers) {
            const mine = within(buffer);
            if (mine.updating || mine.stopped || mine.trimming || mine.queue.length) continue;
            if (mine.visit !== backgroundVisit) {
                mine.visit = backgroundVisit;
                mine.nextTrim = 0;
                mine.cutAhead = false;
            }
            if (at < mine.nextTrim && (!paused || mine.cutAhead)) continue;
            if (film.fill(mine.handle, "busy")) continue;
            const spans = film.fill(mine.handle, "buffered");
            let here = false;
            for (let i = 0; i < spans.length; i += 2) {
                if (spans[i] <= at && spans[i + 1] > at) here = true;
            }
            if (!here) continue;
            if (at >= mine.nextTrim) {
                mine.nextTrim = at + 10;
                if (spans[0] < at - 10 && film.fill(mine.handle, "remove", 0, at - 10)) {
                    mine.trimming = true;
                    continue;
                }
            }
            if (paused && !mine.cutAhead && spans[spans.length - 1] > at + 15) {
                mine.cutAhead = true;
                mine.trimming = film.fill(mine.handle, "remove", at + 15, duration) === true;
            }
        }
    };
    const compactFilms = (enabled) => {
        compactVideo = enabled;
        backgroundVisit++;
        for (const [id, ref] of filmNumbers) {
            const element = ref.deref();
            if (!element) { filmNumbers.delete(id); continue; }
            if (element.localName !== "video") continue;
            const player = films.get(element)?.player;
            if (player) film.act(player, "compact", enabled);
            if (enabled) trimFilm(element);
        }
    };
    const heardPieces = heardFilm;
    heardFilm = (message) => {
        const { media, source: state, buffer: number, event } = message;
        if (state === undefined && number === undefined) {
            heardPieces(message);
            if (compactVideo && (event === "pause" || event === "timeupdate" || event === "loadeddata" || event === "seeked")) {
                trimFilm(filmNumbers.get(media)?.deref());
            }
            return;
        }
        const element = filmNumbers.get(media)?.deref();
        const source = films.get(element)?.source;
        if (!source || (state !== undefined && message.turn !== films.get(element).turn)) return;
        const inside = within(source);
        if (state === "sourceclose") return closeSource(source);
        if (state !== undefined) {
            // The page itself says when it has ended.
            if (state !== "sourceopen" || inside.state !== "closed") return;
            inside.state = "open";
            return void fire(source, state);
        }
        const buffer = [...inside.buffers].find((buffer) => within(buffer).number === number);
        // `abort` has already said what there is to say.
        if (!buffer || within(buffer).stopped || event === "abort") return;
        const mine = within(buffer);
        if (event === "updateend") {
            mine.trimming = false;
            for (const one of inside.buffers) catchUp(within(one));
            if (compactVideo) trimFilm(element);
            return;
        }
        // Otherwise it's Windows tidying up, which is none of the page's business.
        if (mine.trimming || !mine.updating || mine.queue.length) return;
        if (event === "updatestart") return void fire(buffer, event);
        mine.updating = false;
        fire(buffer, event);
        fire(buffer, "updateend");
        if (event === "update") tellProgress(element, source);
    };

    /** What this computer plays well. Every frame passes through memory, so there's a limit. */
    const smoothest = 1920 * 1080 * 60;
    class MediaCapabilities {
        constructor(secret) { if (secret !== sourceSecret) refuse(); }
        async decodingInfo(wanted) {
            const { type, video, audio } = wanted ?? {};
            if (!video && !audio) throw new TypeError("It needs a video or a sound to look at");
            const plays = type === "media-source" ? film.takes : (kind) => film.can(kind) !== "";
            const supported = [video, audio].every((part) => !part || plays(String(part.contentType)));
            const smooth = supported && (!video || video.width * video.height * video.framerate <= smoothest);
            return { supported, smooth, powerEfficient: smooth, configuration: wanted };
        }
    }
    if (!worker) {
        add("MediaCapabilities", MediaCapabilities);
        Object.defineProperty(navigator, "mediaCapabilities", { value: new MediaCapabilities(sourceSecret), configurable: true, enumerable: true });
    }
