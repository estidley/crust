
    // --- Video and sound -----------------------------------------------------
    // `film` is the player that comes with Windows. Each element gets one when it needs it.
    const film = tools.media;
    const isMedia = (element) => element?.localName === "video" || element?.localName === "audio";
    /** What an element has: its player, and who waits for it to start. */
    const films = new WeakMap();
    const filmNumbers = new Map();
    /** Sounds go on even if the page has forgotten about them. */
    const playing = new Set();
    let lastFilm = 0;
    // `source.js` fills these in.
    let sourceAt = () => null;
    let openFilm = () => false;
    let leaveFilm = () => {};
    /** Whether the user has done something on this page. Before that, nothing may make noise. */
    let touched = false;
    if (!worker) for (const name of ["pointerdown", "keydown"]) {
        addEventListener(name, (event) => { if (event.isTrusted) touched = true; }, true);
    }

    const filmOf = (element) => {
        let known = films.get(element);
        if (!known) {
            const number = ++lastFilm;
            const player = film.make(album, number, element.localName === "audio", element);
            known = { player, number, waiting: [], address: "", error: null, broken: false, choices: [], wants: false, loading: false, hushed: new Set() };
            films.set(element, known);
            filmNumbers.set(number, new WeakRef(element));
            if (player) {
                film.set(player, "loop", element.hasAttribute("loop"));
                if (element.hasAttribute("muted")) {
                    known.hushed.add("volumechange");
                    film.set(player, "muted", true);
                }
            }
        }
        return known;
    };
    const look = (element, name, otherwise) => {
        const known = films.get(element);
        if (known?.player) return film.get(known.player, name);
        return typeof otherwise === "function" ? otherwise(element) : otherwise;
    };
    const quiet = (element) => element.muted || element.volume === 0;
    const mayPlay = (element) => touched || quiet(element);
    const giveUp = (known, name, message) => {
        for (const { failed } of known.waiting.splice(0)) failed(new DOMException(message, name));
    };

    class MediaError {
        constructor(secret, code, message) {
            if (secret !== films) refuse();
            this.code = code;
            this.message = message;
        }
    }
    const errorNames = { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 };
    for (const [name, value] of Object.entries(errorNames)) {
        for (const owner of [MediaError, MediaError.prototype]) Object.defineProperty(owner, name, { value, enumerable: true });
    }
    class TimeRanges {
        #ends;
        constructor(secret, ends) {
            if (secret !== films) refuse();
            this.#ends = ends;
        }
        get length() { return this.#ends.length / 2; }
        #at(index, which) {
            if (!(index >= 0 && index < this.length)) throw new DOMException("There's no such range", "IndexSizeError");
            return this.#ends[Math.trunc(index) * 2 + which];
        }
        start(index) { return this.#at(index, 0); }
        end(index) { return this.#at(index, 1); }
    }
    const rangesOf = (element, which) => {
        const known = films.get(element);
        return new TimeRanges(films, known?.player ? film.ranges(known.player, which) : []);
    };

    /** Takes the next of the files that the page offers. */
    const tryNext = (element, known) => {
        const choice = known.choices.shift();
        if (!choice) {
            known.error = new MediaError(films, 4, "There's nothing here that Crust can play");
            Object.assign(known, { broken: true, loading: false, wants: false });
            giveUp(known, "NotSupportedError", known.error.message);
            fire(element, "error");
            return;
        }
        const address = resolve(choice.address);
        known.address = address;
        known.loading = true;
        if (!known.player) return tryNext(element, known);
        film.act(known.player, "expect", address);
        film.set(known.player, "autoplay", element.hasAttribute("autoplay") && mayPlay(element));
        const source = sourceAt(address);
        if (source) return openFilm(element, known, source) || tryNext(element, known);
        tell("media", { room: album, player: known.number, url: address });
    };
    const loadFilm = (element) => {
        const known = filmOf(element);
        giveUp(known, "AbortError", "Something else is loading");
        leaveFilm(known);
        Object.assign(known, { error: null, broken: false, wants: false });
        const own = element.getAttribute("src");
        known.choices = own !== null
            ? (own ? [{ address: own }] : [])
            : [...element.querySelectorAll("source")].filter((source) => source.getAttribute("src"))
                .filter((source) => !source.type || element.canPlayType(source.type))
                .map((source) => ({ address: source.getAttribute("src") }));
        const poster = element.localName === "video" && element.getAttribute("poster");
        if (poster) showPoster(element, known, poster);
        if (own === null && !known.choices.length && !element.querySelector("source")) return;
        later(() => tryNext(element, known));
    };
    const showPoster = async (element, known, address) => {
        const picture = new Image();
        picture.src = address;
        try { await picture.decode(); } catch { return; }
        const found = loadCanvas().drawable(picture);
        if (!found || !known.player) return;
        film.poster(known.player, found.pixels);
        film.measure(known.player, element);
    };
    /** Loads what's there, if that hasn't happened yet. */
    const prepareFilm = (element) => {
        if (!films.get(element)?.address && !films.get(element)?.choices.length) loadFilm(element);
        return filmOf(element);
    };

    heardFilm = ({ media, event }) => {
        const element = filmNumbers.get(media)?.deref();
        if (!element) return filmNumbers.delete(media);
        const known = films.get(element);
        if (event === "broken" || (event === "error" && element.readyState === 0)) {
            // It may be the site's fault, or the file's. The next one may still work.
            if (known.broken) return;
            return tryNext(element, known);
        }
        if (event === "error") {
            const code = film.get(known.player, "error") || 3;
            known.error = new MediaError(films, code, "Crust can't play this");
            giveUp(known, "NotSupportedError", known.error.message);
        }
        if (event === "loadedmetadata") {
            known.loading = false;
            if (element.localName === "video" && film.measure(known.player, element)) fire(element, "resize");
            // Loading made the player forget this.
            if (known.wants) {
                known.hushed.add("play");
                film.act(known.player, "play");
            }
        }
        if (known.loading && (event === "pause" || event === "play")) return;
        if (event === "pause" || event === "ended") known.wants = false;
        if (known.hushed.delete(event)) return;
        if (event === "ended" && !look(element, "paused")) {
            // By the rules, a video that has ended is paused.
            known.hushed.add("pause");
            film.act(known.player, "pause");
            fire(element, "pause");
        }
        if (event === "playing") {
            for (const { done } of known.waiting.splice(0)) done();
        }
        if (event === "play" || event === "playing") playing.add(element);
        if (event === "pause" || event === "ended" || event === "error" || event === "emptied") playing.delete(element);
        if (event === "pause") giveUp(known, "AbortError", "It was paused");
        fire(element, event);
    };

    /** Things that elements know, with what they are before anything is loaded. */
    const mediaOnly = (name, property) => Object.defineProperty(elementProto, name, { configurable: true, ...property });
    const asked = (name, otherwise) => mediaOnly(name, {
        get() { return isMedia(this) ? look(this, name, otherwise) : undefined; },
    });
    const settable = (name, otherwise, check) => mediaOnly(name, {
        get() { return isMedia(this) ? look(this, name, otherwise) : this.getAttribute(name) ?? undefined; },
        set(value) {
            if (!isMedia(this)) return Object.defineProperty(this, name, { value, writable: true, configurable: true, enumerable: true });
            value = check(value);
            const { player } = filmOf(this);
            if (player && look(this, name) !== value) film.set(player, name, value);
        },
    });
    const finite = (value) => {
        value = Number(value);
        if (!Number.isFinite(value)) throw new TypeError("That isn't a number");
        return value;
    };
    asked("duration", NaN);
    asked("ended", false);
    asked("seeking", false);
    asked("readyState", 0);
    settable("currentTime", 0, finite);
    settable("playbackRate", 1, finite);
    settable("defaultPlaybackRate", 1, finite);
    settable("muted", (element) => element.hasAttribute("muted"), Boolean);
    settable("volume", 1, (value) => {
        value = finite(value);
        if (value < 0 || value > 1) throw new DOMException("The volume goes from 0 to 1", "IndexSizeError");
        return value;
    });
    asked("videoWidth", 0);
    asked("videoHeight", 0);
    const mediaGetters = {
        paused: (element) => !films.get(element)?.wants && look(element, "paused", true),
        error: (element) => films.get(element)?.error ?? null,
        networkState: (element) => (films.get(element)?.broken ? 3 : look(element, "networkState", 0)),
        buffered: (element) => rangesOf(element, "buffered"),
        seekable: (element) => rangesOf(element, "seekable"),
        played: (element) => rangesOf(element, "played"),
        defaultMuted: (element) => element.hasAttribute("muted"),
        mediaKeys: () => null,
        preservesPitch: () => true,
    };
    for (const [name, read] of Object.entries(mediaGetters)) mediaOnly(name, { get() { return isMedia(this) ? read(this) : undefined; } });
    const sourceBefore = Object.getOwnPropertyDescriptor(elementProto, "currentSrc");
    mediaOnly("currentSrc", { get() { return isMedia(this) ? films.get(this)?.address ?? "" : sourceBefore.get.call(this); } });
    extend(elementProto, {
        canPlayType(kind) { return isMedia(this) ? film.can(String(kind)) : undefined; },
        play() {
            if (!isMedia(this)) return Promise.reject(new TypeError("Only videos and sounds can play"));
            const known = prepareFilm(this);
            if (known.error) return Promise.reject(new DOMException(known.error.message, "NotSupportedError"));
            if (!known.player) return Promise.reject(new DOMException("Windows has no player", "NotSupportedError"));
            if (!mayPlay(this)) return Promise.reject(new DOMException("The page may only make noise once you've clicked on it", "NotAllowedError"));
            if (!this.paused && this.readyState >= 3) return Promise.resolve();
            const started = new Promise((done, failed) => known.waiting.push({ done, failed }));
            playing.add(this);
            const loading = known.loading || known.choices.length > 0;
            if (!known.wants && loading) later(() => fire(this, "play"));
            known.wants = true;
            if (this.ended) film.set(known.player, "currentTime", 0);
            if (!loading) film.act(known.player, "play");
            return started;
        },
        pause() {
            if (!isMedia(this)) return;
            const known = prepareFilm(this);
            known.wants = false;
            if (known.player) film.act(known.player, "pause");
            giveUp(known, "AbortError", "It was paused");
            playing.delete(this);
        },
        load() { if (isMedia(this)) loadFilm(this); },
        fastSeek(time) { this.currentTime = time; },
        getVideoPlaybackQuality() {
            return {
                creationTime: performance.now(),
                totalVideoFrames: look(this, "totalVideoFrames", 0),
                droppedVideoFrames: look(this, "droppedVideoFrames", 0),
                corruptedVideoFrames: 0,
            };
        },
    });
    for (const [name, value] of Object.entries({
        NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3,
        HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4,
    })) {
        mediaOnly(name, { value });
        Object.defineProperty(HTMLMediaElement, name, { value, enumerable: true });
    }
    add("MediaError", MediaError);
    add("TimeRanges", TimeRanges);
    if (!worker) {
        const Audio = function (address) {
            const sound = document.createElement("audio");
            sound.setAttribute("preload", "auto");
            if (address !== undefined) sound.src = address;
            return sound;
        };
        Audio.prototype = kinds.audio;
        add("Audio", Audio);
    }

    // Attributes, and elements that come with the page or are added to it.
    frameOf = (video) => {
        const known = films.get(video);
        const pixels = known?.player && film.frame(known.player, video.hasAttribute("crossorigin"));
        return pixels ? { pixels, width: video.videoWidth, height: video.videoHeight } : null;
    };
    const noticedFilm = noticed;
    noticed = (element, key) => {
        noticedFilm(element, key);
        if (!isMedia(element)) return;
        if (key === "src") loadFilm(element);
        else if (key === "loop" && films.has(element)) film.set(films.get(element).player, "loop", element.hasAttribute("loop"));
        else if (key === "poster") prepareFilm(element);
    };
    const meetFilms = (around) => {
        const all = around.localName ? [around, ...around.querySelectorAll("video,audio")] : [...(around.querySelectorAll?.("video,audio") ?? [])];
        for (const element of all) if (isMedia(element) && !films.has(element)) prepareFilm(element);
    };
    if (!worker) {
        later(() => meetFilms(document));
        // Pages also add them later, on their own or inside of something else.
        for (const name of ["appendChild", "insertBefore", "replaceChild"]) {
            const before = nodeProto[name];
            extend(nodeProto, { [name](node, other) {
                const result = before.call(this, node, other);
                if (isMedia(node) || (node?.localName === "source" && isMedia(this)) || node?.querySelector?.("video,audio")) later(() => meetFilms(node.localName === "source" ? this : node));
                return result;
            } });
        }
    }
