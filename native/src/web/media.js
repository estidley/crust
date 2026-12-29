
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
    let compactVideo = false;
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
            known = { player, number, waiting: [], address: "", error: null, broken: false, choices: [], trying: null, wants: false, loading: false, begun: false, hushed: new Set(), turn: 0, fresh: true, network: 0, from: 0 };
            films.set(element, known);
            filmNumbers.set(number, new WeakRef(element));
            if (player) {
                if (compactVideo && element.localName === "video") film.act(player, "compact", true);
                film.set(player, "loop", element.hasAttribute("loop"));
                if (element.hasAttribute("muted")) {
                    known.hushed.add("volumechange");
                    film.set(player, "muted", true);
                }
            }
        }
        return known;
    };
    /** What there is to know between asking for a film and its start. The player still has the old one. */
    const blank = {
        currentTime: 0, duration: NaN, paused: true, ended: false, seeking: false, readyState: 0,
        videoWidth: 0, videoHeight: 0, totalVideoFrames: 0, droppedVideoFrames: 0,
    };
    const look = (element, name, otherwise) => {
        const known = films.get(element);
        if (known?.fresh && name in blank) return name === "currentTime" ? known.from : blank[name];
        if (known?.player) return film.get(known.player, name);
        return typeof otherwise === "function" ? otherwise(element) : otherwise;
    };
    const quiet = (element) => element.muted || element.volume === 0;
    const mayPlay = (element) => touched || (element.localName === "video" && quiet(element));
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
        return new TimeRanges(films, known?.player && !known.fresh ? film.ranges(known.player, which) : []);
    };

    /** Fires an event of an element soon, unless it loads something else before that. */
    const say = (element, known, name, target = element) => {
        const { turn } = known;
        later(() => { if (known.turn === turn) fire(target, name); });
    };
    const begin = (element, known, turn) => {
        if (known.begun || known.turn !== turn) return;
        known.begun = true;
        fire(element, "loadstart");
    };
    /** Takes the next of the files that the page offers. */
    const tryNext = (element, known) => {
        const { trying } = known;
        if (trying?.source) say(element, known, "error", trying.source);
        const choice = known.trying = known.choices.shift();
        if (!choice) {
            const message = "There's nothing here that Crust can play";
            if (!trying?.source) {
                known.error = new MediaError(films, 4, message);
                say(element, known, "error");
            }
            Object.assign(known, { broken: true, loading: false });
            return giveUp(known, "NotSupportedError", message);
        }
        if (choice.source?.type && !element.canPlayType(choice.source.type)) return tryNext(element, known);
        const address = resolve(choice.address);
        Object.assign(known, { address, loading: true, network: 2 });
        if (!known.player) return tryNext(element, known);
        film.act(known.player, "expect", address, known.turn);
        film.set(known.player, "autoplay", element.hasAttribute("autoplay") && mayPlay(element));
        const source = sourceAt(address);
        if (source) return openFilm(element, known, source) || tryNext(element, known);
        tell("media", { room: album, player: known.number, url: address });
    };
    /** Looks for something to load, once the script that is at work has had its say. */
    const chooseFilm = (element, known) => {
        const { turn } = known;
        Object.assign(known, { fresh: true, network: 3 });
        later(() => {
            if (known.turn !== turn || known.network !== 3 || known.trying) return;
            const own = element.getAttribute("src");
            const sources = own === null ? [...element.querySelectorAll("source")] : [];
            if (own === null && !sources.length) return void (known.network = 0);
            known.network = 2;
            later(() => begin(element, known, turn));
            known.choices = own !== null
                ? (own ? [{ address: own }] : [])
                : sources.filter((source) => source.getAttribute("src")).map((source) => ({ address: source.getAttribute("src"), source }));
            tryNext(element, known);
        });
    };
    const loadFilm = (element) => {
        const known = filmOf(element);
        const before = element.networkState;
        // From here on, news of the film that it had is old.
        known.turn++;
        if (before === 1 || before === 2) say(element, known, "abort");
        leaveFilm(known);
        if (before !== 0) say(element, known, "emptied");
        giveUp(known, "AbortError", "Something else is loading");
        if (known.player) film.act(known.player, "leave");
        playing.delete(element);
        for (const name of ["play", "pause"]) known.hushed.delete(name);
        Object.assign(known, { error: null, broken: false, wants: false, loading: false, begun: false, trying: null, choices: [], from: 0 });
        const poster = element.localName === "video" && element.getAttribute("poster");
        if (poster) showPoster(element, known, poster);
        chooseFilm(element, known);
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
        const known = filmOf(element);
        if (known.fresh && known.network === 0) {
            const poster = element.localName === "video" && element.getAttribute("poster");
            if (poster) showPoster(element, known, poster);
            chooseFilm(element, known);
        }
        return known;
    };

    heardFilm = ({ media, event, turn }) => {
        const element = filmNumbers.get(media)?.deref();
        if (!element) return filmNumbers.delete(media);
        const known = films.get(element);
        const ofFilm = event !== "volumechange" && event !== "ratechange";
        if (turn !== undefined && turn !== known.turn && ofFilm) return;
        // With pieces, only the page knows what arrives. See `source.js`.
        if (known.source && (event === "progress" || event === "stalled")) return;
        if (ofFilm) begin(element, known, known.turn);
        if (event === "loadstart") {
            known.fresh = false;
            if (known.from > 0) film.set(known.player, "currentTime", known.from);
            return;
        }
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
            const known = filmOf(this);
            if (known.fresh && name === "currentTime") return void (known.from = Math.max(value, 0));
            const { player } = known;
            // A jump is one even if it leads to where the film already is.
            if (player && (name === "currentTime" || look(this, name) !== value)) film.set(player, name, value);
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
        networkState: (element) => {
            const known = films.get(element);
            if (known?.broken) return 3;
            return known?.fresh ? known.network : look(element, "networkState", 0);
        },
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
            const loading = known.fresh || known.loading;
            if (!known.wants && loading) for (const name of ["play", "waiting"]) say(this, known, name);
            known.wants = true;
            if (this.ended) film.set(known.player, "currentTime", 0);
            if (!loading) film.act(known.player, "play");
            return started;
        },
        pause() {
            if (!isMedia(this)) return;
            const known = prepareFilm(this);
            if (known.wants && (known.fresh || known.loading)) for (const name of ["timeupdate", "pause"]) say(this, known, name);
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
        if (key === "src") element.hasAttribute("src") && loadFilm(element);
        else if (key === "loop" && films.has(element)) film.set(films.get(element).player, "loop", element.hasAttribute("loop"));
        else if (key === "poster") prepareFilm(element);
    };
    const meetFilms = (around) => {
        const all = around.localName ? [around, ...around.querySelectorAll("video,audio")] : [...(around.querySelectorAll?.("video,audio") ?? [])];
        for (const element of all) if (isMedia(element)) prepareFilm(element);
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
